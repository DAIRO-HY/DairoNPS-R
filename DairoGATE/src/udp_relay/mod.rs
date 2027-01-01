//! UDP中转: UDP隧道和UDP端口转发共用
//!
//! 监听一个UDP端口,按外部用户的"IP:端口"建立会话,会话空闲超时后关闭
//! - UDP隧道: 隧道里的所有会话共用一个连接组(N条连接池连接),见conn_group
//! - UDP端口转发: 每个会话一个连接到目标的UDP socket
//!
//! 防滥用: 每个监听最多的会话数、同一来源IP每秒最多新建的会话数

mod conn_group;

use crate::application;
use crate::{forward, nps};
use conn_group::ConnGroup;
use lib_np_common::data_io_len::AtomicDataIOLen;
use lib_np_common::time_util;
use lib_np_common::udp_frame;
use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::net::UdpSocket;
use tokio::select;
use tokio::sync::{watch, Notify, OnceCell};
use tokio::time::Duration;

/// 隧道/端口转发模式:UDP
pub const MODE_UDP: i64 = 2;

/// UDP中转的上游
pub enum RelayTarget {
    /// UDP隧道,数据通过客户端的连接组转发到内网目标
    NpcTunnel {
        npc_tunnel_id: i64,
        npc_id: i64,
        target: String,
    },

    /// UDP端口转发,数据由服务端直接转发到目标
    Forward { forward_id: i64, target: String },
}

/// 一个UDP端口的中转
pub struct UdpRelay {
    /// 监听的socket
    socket: UdpSocket,

    target: RelayTarget,

    /// 隧道/端口转发的流量
    data_len: AtomicDataIOLen,

    /// 隧道/端口转发的会话数
    bridge_count: Arc<AtomicUsize>,

    /// 会话空闲超时
    session_timeout: Duration,

    state: Mutex<RelayState>,

    /// 关闭通知
    closed: watch::Sender<bool>,

    /// 用来生成会话ID
    next_session_id: AtomicU32,

    /// 端口转发解析后的目标地址
    forward_addr: OnceCell<SocketAddr>,
}

#[derive(Default)]
struct RelayState {
    /// 外部用户地址 -> 会话
    by_addr: HashMap<SocketAddr, Arc<Session>>,

    /// 会话ID -> 会话
    by_id: HashMap<u32, Arc<Session>>,

    /// UDP隧道的连接组,有会话时才创建,所有会话结束后关闭
    group: Option<Arc<ConnGroup>>,

    /// 来源IP -> (秒, 这一秒内新建的会话数)
    rate: HashMap<IpAddr, (u64, u32)>,
}

/// 一个UDP会话
pub struct Session {
    pub id: u32,

    /// 外部用户地址
    pub peer: SocketAddr,

    /// 桥接监控的标记
    tag: u64,

    /// 会话的流量
    data_len: AtomicDataIOLen,

    /// 最后一次通信时间(毫秒)
    last_rw_time: Arc<AtomicU64>,

    /// 后台强制中断的通知
    closer: Arc<Notify>,

    /// 端口转发时连接到目标的socket
    target_socket: Option<UdpSocket>,
}

impl Session {
    fn touch(&self) {
        self.last_rw_time.store(time_util::current_millis(), Ordering::Relaxed);
    }
}

impl UdpRelay {
    pub fn new(socket: UdpSocket, target: RelayTarget, data_len: AtomicDataIOLen, bridge_count: Arc<AtomicUsize>) -> Arc<Self> {
        Arc::new(Self {
            socket,
            target,
            data_len,
            bridge_count,
            session_timeout: Duration::from_secs(application::ARGS.udp_session_timeout as u64),
            state: Mutex::new(RelayState::default()),
            closed: watch::Sender::new(false),
            next_session_id: AtomicU32::new(0),
            forward_addr: OnceCell::new(),
        })
    }

    /// 接收外部用户发来的数据,直到发生错误
    /// 被取消(上层收到关闭通知)之后,必须调用close_and_wait()
    pub async fn run(self: &Arc<Self>) -> io::Result<()> {
        let mut buf = vec![0u8; udp_frame::MAX_PAYLOAD_LEN];
        loop {
            let (n, peer) = match self.socket.recv_from(&mut buf).await {
                Ok(it) => it,

                //部分系统上,之前发出去的包收到ICMP端口不可达时,recv_from会返回这个错误,忽略即可
                Err(e) if matches!(e.kind(), io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionRefused) => continue,
                Err(e) => return Err(e),
            };
            let Some(session) = self.get_or_create_session(peer).await else {
                continue;
            };
            session.touch();
            session.data_len.add_in(n);
            self.data_len.add_in(n);
            let data = &buf[..n];
            match &session.target_socket {
                //端口转发: 直接发给目标
                Some(socket) => udp_frame::udp_send(socket, data, None).await,

                //UDP隧道: 放到连接组里最空闲的连接上
                None => {
                    let group = self.state.lock().unwrap().group.clone();
                    if let Some(group) = group {
                        group.senders.send(udp_frame::build_frame(session.id, data));
                    }
                }
            }
        }
    }

    /// 关闭所有会话及连接组,并等待它们结束,结束之后监听端口才会被释放
    pub async fn close_and_wait(self: Arc<Self>) {
        self.closed.send_replace(true);
        for _ in 0..1000 {
            if Arc::strong_count(&self) == 1 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    /// 获取外部用户的会话,不存在时创建
    async fn get_or_create_session(self: &Arc<Self>, peer: SocketAddr) -> Option<Arc<Session>> {
        {
            let mut state = self.state.lock().unwrap();
            if let Some(session) = state.by_addr.get(&peer) {
                return Some(session.clone());
            }
            if state.by_addr.len() >= application::ARGS.max_udp_session {
                return None;
            }
            if !state.allow_new_session(peer.ip(), application::ARGS.udp_session_rate) {
                return None;
            }
        }

        //端口转发: 每个会话一个连接到目标的socket
        let target_socket = match &self.target {
            RelayTarget::Forward { target, .. } => match self.connect_forward_target(target).await {
                Ok(it) => Some(it),
                Err(e) => {
                    println!("-->连接UDP目标失败:{} error:{:?}", target, e);
                    return None;
                }
            },
            RelayTarget::NpcTunnel { .. } => None,
        };
        let session = Arc::new(Session {
            id: self.next_session_id.fetch_add(1, Ordering::Relaxed),
            peer,
            tag: application::BRIDGE_NEXT_TAG.fetch_add(1, Ordering::Relaxed),
            data_len: AtomicDataIOLen::new(),
            last_rw_time: Arc::new(AtomicU64::new(time_util::current_millis())),
            closer: Arc::new(Notify::new()),
            target_socket,
        });
        {
            let mut state = self.state.lock().unwrap();
            if self.is_closed() {
                return None;
            }
            state.by_addr.insert(peer, session.clone());
            state.by_id.insert(session.id, session.clone());
            if let RelayTarget::NpcTunnel { npc_id, target, .. } = &self.target
                && state.group.is_none()
            {
                state.group = Some(ConnGroup::open(self.clone(), *npc_id, target.clone()));
            }
        }
        self.add_bridging(&session);
        self.bridge_count.fetch_add(1, Ordering::Relaxed);
        self.clone().spawn_session(session.clone());
        Some(session)
    }

    /// 端口转发: 创建一个连接到目标的UDP socket
    async fn connect_forward_target(&self, target: &str) -> io::Result<UdpSocket> {
        let addr = *self
            .forward_addr
            .get_or_try_init(|| async {
                tokio::net::lookup_host(target)
                    .await?
                    .next()
                    .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "无法解析目标地址"))
            })
            .await?;
        let bind_addr = if addr.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
        let socket = UdpSocket::bind(bind_addr).await?;
        socket.connect(addr).await?;
        Ok(socket)
    }

    /// 会话任务: 等待会话空闲超时、后台强制中断或者监听关闭,端口转发时同时接收目标返回的数据
    fn spawn_session(self: Arc<Self>, session: Arc<Session>) {
        tokio::spawn(async move {
            let mut closed = self.closed.subscribe();
            let broken = session.closer.notified();
            select! {
                _ = broken => {}
                _ = closed.wait_for(|it| *it) => {}
                _ = self.session_loop(&session) => {}
            }
            self.remove_session(&session);
        });
    }

    async fn session_loop(&self, session: &Session) {
        let timeout_ms = self.session_timeout.as_millis() as u64;
        let mut buf = match session.target_socket {
            Some(_) => vec![0u8; udp_frame::MAX_PAYLOAD_LEN],
            None => Vec::new(),
        };
        loop {
            let idle = time_util::current_millis().saturating_sub(session.last_rw_time.load(Ordering::Relaxed));
            if idle >= timeout_ms {
                //空闲超时
                return;
            }
            let wait = Duration::from_millis(timeout_ms - idle);
            let Some(target_socket) = &session.target_socket else {
                //UDP隧道: 目标返回的数据由连接组转发,这里只需要检查空闲超时
                tokio::time::sleep(wait).await;
                continue;
            };
            let n = match tokio::time::timeout(wait, target_socket.recv(&mut buf)).await {
                //超时时间到了,重新检查最后通信时间(期间可能有外部用户发来的数据)
                Err(_) => continue,

                //目标端口不可达时(收到ICMP),recv会返回错误,忽略即可
                Ok(Err(_)) => continue,
                Ok(Ok(n)) => n,
            };
            self.reply(session, &buf[..n]).await;
        }
    }

    /// 把目标返回的数据发给外部用户
    async fn reply(&self, session: &Session, data: &[u8]) {
        session.touch();
        session.data_len.add_out(data.len());
        self.data_len.add_out(data.len());
        udp_frame::udp_send(&self.socket, data, Some(session.peer)).await;
    }

    /// UDP隧道: 连接组收到客户端发来的数据,发给对应的外部用户
    async fn reply_by_id(&self, session_id: u32, data: &[u8]) {
        let session = self.state.lock().unwrap().by_id.get(&session_id).cloned();
        if let Some(session) = session {
            self.reply(&session, data).await;
        }
    }

    /// 移除会话,所有会话都结束后关闭连接组
    fn remove_session(&self, session: &Arc<Session>) {
        let group = {
            let mut state = self.state.lock().unwrap();
            if state.by_addr.get(&session.peer).is_some_and(|it| Arc::ptr_eq(it, session)) {
                state.by_addr.remove(&session.peer);
            }
            state.by_id.remove(&session.id);
            if state.by_addr.is_empty() { state.group.take() } else { None }
        };
        if let Some(group) = group {
            group.close();
        }
        self.remove_bridging(session);
        self.bridge_count.fetch_sub(1, Ordering::Relaxed);
    }

    /// 保存桥接信息,供后台监控使用
    fn add_bridging(&self, session: &Session) {
        let now = time_util::current_millis();
        match &self.target {
            RelayTarget::NpcTunnel { npc_tunnel_id, .. } => {
                nps::NPC_TUNNEL_BRIDGING_MAP.insert(
                    session.tag,
                    nps::TCPBridging {
                        ip: session.peer.to_string(),
                        npc_tunnel_id: *npc_tunnel_id,
                        mode: MODE_UDP,
                        data_len: session.data_len.clone(),
                        create_time: now,
                        last_rw_time: session.last_rw_time.clone(),
                        closer: session.closer.clone(),
                    },
                );
            }
            RelayTarget::Forward { forward_id, .. } => {
                forward::FORWARD_BRIDGING_MAP.insert(
                    session.tag,
                    forward::TCPBridging {
                        ip: session.peer.to_string(),
                        forward_id: *forward_id,
                        mode: MODE_UDP,
                        data_len: session.data_len.clone(),
                        create_time: now,
                        last_rw_time: session.last_rw_time.clone(),
                        closer: session.closer.clone(),
                    },
                );
            }
        }
    }

    fn remove_bridging(&self, session: &Session) {
        match &self.target {
            RelayTarget::NpcTunnel { .. } => {
                nps::NPC_TUNNEL_BRIDGING_MAP.remove(&session.tag);
            }
            RelayTarget::Forward { .. } => {
                forward::FORWARD_BRIDGING_MAP.remove(&session.tag);
            }
        }
    }
}

impl RelayState {
    /// 同一来源IP每秒新建的会话数是否还没超过限制,防止用伪造来源IP的方式刷会话
    fn allow_new_session(&mut self, ip: IpAddr, limit: u32) -> bool {
        let now = time_util::current_secs();
        if self.rate.len() > 10000 {
            //清理过期的记录,防止伪造大量来源IP时占用过多内存
            self.rate.retain(|_, (sec, _)| *sec == now);
        }
        let (sec, count) = self.rate.entry(ip).or_insert((now, 0));
        if *sec != now {
            *sec = now;
            *count = 0;
        }
        if *count >= limit {
            return false;
        }
        *count += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limit_per_ip() {
        let mut state = RelayState::default();
        let a: IpAddr = "1.1.1.1".parse().unwrap();
        let b: IpAddr = "2.2.2.2".parse().unwrap();
        let limit = 20;
        let allowed = (0..limit + 5).filter(|_| state.allow_new_session(a, limit)).count() as u32;

        //测试可能刚好跨过一秒,所以允许最多两秒的额度
        assert!(allowed >= limit && allowed <= limit * 2, "{}", allowed);
        assert!(state.allow_new_session(b, limit), "其他IP不受影响");
    }
}
