//! UDP桥接
//!
//! 服务端给每条UDP隧道分配一组(默认4条)连接池连接,这一组连接使用同一个连接组ID,
//! 隧道里所有会话的数据都在这组连接上传输,每一帧带有会话ID(见udp_frame)
//! 客户端按会话ID给每个会话创建一个UDP socket,连接到内网目标,目标返回的数据挑发送队列最空闲的连接发回服务端

use crate::application;
use lib_np_common::crypto::{CipherReader, DuplexCipher};
use lib_np_common::time_util;
use lib_np_common::udp_frame::{self, FrameSenders};
use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use tokio::net::{TcpStream, UdpSocket};
use tokio::select;
use tokio::sync::{mpsc, watch, OnceCell};
use tokio::time::Duration;

/// 每个连接组最多的会话数,防止占用过多的socket
const MAX_SESSION_COUNT: usize = 4096;

/// 会话空闲超时比服务端多出的时间(秒),保证总是服务端先关闭会话
/// 服务端关闭的会话ID不会再使用,所以客户端晚一点关闭不会有问题
const EXTRA_TIMEOUT_SECS: u64 = 10;

/// 正在运行的连接组: 连接组ID -> 连接组
static GROUPS: LazyLock<Mutex<HashMap<u64, Arc<Group>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// 用来生成连接ID
static NEXT_CONN_ID: AtomicU64 = AtomicU64::new(0);

/// 一条UDP隧道的连接组
struct Group {
    /// 目标地址
    target_addr: String,

    /// 解析后的目标地址,解析成功之后缓存起来
    resolved_addr: OnceCell<SocketAddr>,

    /// 会话空闲超时
    timeout: Duration,

    /// 这组连接的发送队列
    senders: FrameSenders,

    /// 会话ID -> 会话
    sessions: Mutex<HashMap<u32, Arc<Session>>>,

    /// 连接组关闭通知(最后一条连接断开时关闭)
    closed: watch::Sender<bool>,
}

/// 一个UDP会话
struct Session {
    /// 连接到目标的socket
    socket: UdpSocket,

    /// 最后一次通信时间(毫秒)
    last_active: AtomicU64,
}

/// 一条连接池连接加入UDP隧道的连接组
pub fn ready(nps_tcp: TcpStream, cipher: DuplexCipher, group_id: u64, session_timeout: u16, target_addr: String) {
    //UDP连接数+1,必须在spawn之前计数,否则关闭服务时可能漏掉还没开始执行的任务
    application::UDP_CONN_COUNT.fetch_add(1, Ordering::Relaxed);
    tokio::spawn(async move {
        let conn_id = NEXT_CONN_ID.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel(udp_frame::SEND_QUEUE_LEN);
        let timeout = Duration::from_secs(session_timeout as u64 + EXTRA_TIMEOUT_SECS);
        let group = join_group(group_id, conn_id, tx, timeout, target_addr);
        select! {
            _ = application::NPC_CLOSER.notified() => {}
            result = run_conn(&group, nps_tcp, cipher, rx) => {
                if let Err(e) = result {
                    if e.kind() != io::ErrorKind::UnexpectedEof {
                        // println!("-->UDP桥接连接发生了错误:{:?}", e);
                    }
                }
            }
        }
        leave_group(group_id, &group, conn_id);

        //UDP连接数-1
        application::UDP_CONN_COUNT.fetch_sub(1, Ordering::Relaxed);
    });
}

/// 加入连接组,连接组不存在时创建
fn join_group(group_id: u64, conn_id: u64, tx: mpsc::Sender<Vec<u8>>, timeout: Duration, target_addr: String) -> Arc<Group> {
    let mut groups = GROUPS.lock().unwrap();
    let group = groups
        .entry(group_id)
        .or_insert_with(|| {
            Arc::new(Group {
                target_addr,
                resolved_addr: OnceCell::new(),
                timeout,
                senders: FrameSenders::new(0),
                sessions: Mutex::new(HashMap::new()),
                closed: watch::Sender::new(false),
            })
        })
        .clone();
    group.senders.add(conn_id, tx);
    group
}

/// 离开连接组,最后一条连接离开时关闭连接组及其所有会话
fn leave_group(group_id: u64, group: &Arc<Group>, conn_id: u64) {
    let mut groups = GROUPS.lock().unwrap();
    if group.senders.remove(conn_id) > 0 {
        return;
    }
    if groups.get(&group_id).is_some_and(|it| Arc::ptr_eq(it, group)) {
        groups.remove(&group_id);
    }
    group.closed.send_replace(true);
}

/// 收发这条连接上的数据,任意一个方向结束时结束
async fn run_conn(
    group: &Arc<Group>,
    nps_tcp: TcpStream,
    cipher: DuplexCipher,
    mut rx: mpsc::Receiver<Vec<u8>>,
) -> io::Result<()> {
    let DuplexCipher { s2c, c2s } = cipher;

    //连接卡住(丢包重传)时让发送队列尽快积压,分配器才能绕开这条连接
    udp_frame::limit_unsent(&nps_tcp);
    let (reader, mut writer) = tokio::io::split(nps_tcp);
    let reader = CipherReader::new(reader, s2c);
    select! {
        result = udp_frame::write_frames(&mut writer, c2s, &mut rx) => result,
        result = read_from_nps(group, reader) => result,
    }
}

/// 读取服务端发来的帧,发给对应会话的目标
async fn read_from_nps(group: &Arc<Group>, mut reader: CipherReader<tokio::io::ReadHalf<TcpStream>>) -> io::Result<()> {
    let mut buf = Vec::with_capacity(udp_frame::MAX_PAYLOAD_LEN);
    loop {
        let session_id = udp_frame::read_frame(&mut reader, &mut buf).await?;

        //统计流量
        application::OUT_LEN.fetch_add(buf.len() as u64, Ordering::Relaxed);
        let Some(session) = get_or_create_session(group, session_id).await else {
            continue;
        };
        session.last_active.store(time_util::current_millis(), Ordering::Relaxed);

        udp_frame::udp_send(&session.socket, &buf, None).await;
    }
}

/// 获取会话,不存在时创建
async fn get_or_create_session(group: &Arc<Group>, session_id: u32) -> Option<Arc<Session>> {
    if let Some(session) = group.sessions.lock().unwrap().get(&session_id) {
        return Some(session.clone());
    }
    if group.sessions.lock().unwrap().len() >= MAX_SESSION_COUNT {
        return None;
    }
    let socket = match connect_target(group).await {
        Ok(it) => it,
        Err(e) => {
            println!("-->连接UDP目标失败:{} error:{:?}", group.target_addr, e);
            return None;
        }
    };
    let session = Arc::new(Session {
        socket,
        last_active: AtomicU64::new(time_util::current_millis()),
    });
    {
        let mut sessions = group.sessions.lock().unwrap();

        //创建socket期间,其他连接可能已经创建了这个会话
        if let Some(it) = sessions.get(&session_id) {
            return Some(it.clone());
        }
        if sessions.len() >= MAX_SESSION_COUNT {
            return None;
        }
        sessions.insert(session_id, session.clone());
    }
    spawn_session(group.clone(), session_id, session.clone());
    Some(session)
}

/// 创建一个连接到目标的UDP socket
async fn connect_target(group: &Group) -> io::Result<UdpSocket> {
    let addr = *group
        .resolved_addr
        .get_or_try_init(|| async {
            tokio::net::lookup_host(&group.target_addr)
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

/// 接收目标返回的数据,直到会话空闲超时或者连接组关闭
fn spawn_session(group: Arc<Group>, session_id: u32, session: Arc<Session>) {
    //桥接数+1,必须在spawn之前计数,否则关闭服务时可能漏掉还没开始执行的任务
    application::BRIDGE_COUNT.fetch_add(1, Ordering::Relaxed);
    tokio::spawn(async move {
        let mut closed = group.closed.subscribe();
        select! {
            _ = application::NPC_CLOSER.notified() => {}
            _ = closed.wait_for(|it| *it) => {}
            _ = receive_from_target(&group, session_id, &session) => {}
        }

        //移除会话,会话可能已经被新的同ID会话替换(连接组重建时),这时不能移除
        let mut sessions = group.sessions.lock().unwrap();
        if sessions.get(&session_id).is_some_and(|it| Arc::ptr_eq(it, &session)) {
            sessions.remove(&session_id);
        }
        drop(sessions);

        //桥接数-1
        application::BRIDGE_COUNT.fetch_sub(1, Ordering::Relaxed);
    });
}

/// 接收目标返回的数据,挑最空闲的连接发回服务端
async fn receive_from_target(group: &Group, session_id: u32, session: &Session) {
    let timeout_ms = group.timeout.as_millis() as u64;
    let mut buf = vec![0u8; udp_frame::MAX_PAYLOAD_LEN];
    loop {
        let idle = time_util::current_millis().saturating_sub(session.last_active.load(Ordering::Relaxed));
        if idle >= timeout_ms {
            //空闲超时
            return;
        }
        let n = match tokio::time::timeout(Duration::from_millis(timeout_ms - idle), session.socket.recv(&mut buf)).await {
            //超时时间到了,重新检查最后通信时间(期间可能有服务端发来的数据)
            Err(_) => continue,

            //目标端口不可达时(收到ICMP),recv会返回错误,忽略即可
            Ok(Err(_)) => continue,
            Ok(Ok(n)) => n,
        };
        session.last_active.store(time_util::current_millis(), Ordering::Relaxed);

        //统计流量
        application::IN_LEN.fetch_add(n as u64, Ordering::Relaxed);
        group.senders.send(udp_frame::build_frame(session_id, &buf[..n]));
    }
}
