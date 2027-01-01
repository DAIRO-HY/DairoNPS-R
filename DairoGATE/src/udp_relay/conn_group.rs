//! UDP隧道的连接组
//!
//! 一条UDP隧道有会话时,从客户端的连接池取出N条(--udp-conn-count)连接组成一个连接组,
//! 隧道里所有会话的数据都在这组连接上传输,每一帧都放到发送队列最空闲的连接上
//! 第一条连接拿到之后就开始转发(之前收到的包先缓存起来),其余的连接在后台补齐;
//! 某条连接断开时从组里移除并补一条;所有会话都结束后关闭连接组,连接不再占用

use super::UdpRelay;
use crate::application;
use crate::nps::nps_pool::tcp_pool::{self, TCPPool};
use crate::nps_error::NpsError;
use lib_np_common::crypto::{self, CipherReader, StreamCipher};
use lib_np_common::head_flag;
use lib_np_common::udp_frame::{self, FrameSenders, UdpHeader};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncWriteExt, ReadHalf};
use tokio::net::TcpStream;
use tokio::select;
use tokio::sync::{mpsc, watch};
use tokio::time::Duration;

/// 组里还没有连接时最多缓存的包数
const PENDING_CAP: usize = 64;

/// 获取连接池连接失败(例如客户端暂时没有响应)时,重试的间隔时间
const RETRY_INTERVAL: Duration = Duration::from_secs(1);

/// 用来生成连接ID
static NEXT_CONN_ID: AtomicU64 = AtomicU64::new(0);

pub struct ConnGroup {
    /// 连接组ID,客户端用它把同一组的连接归到一起
    group_id: u64,

    relay: Arc<UdpRelay>,

    client_id: i64,

    /// 目标地址
    target: String,

    /// 这组连接的发送队列
    pub senders: FrameSenders,

    /// 关闭通知
    closed: watch::Sender<bool>,

    /// 是否正在补齐连接
    filling: AtomicBool,
}

impl ConnGroup {
    /// 创建连接组,并在后台获取连接
    pub fn open(relay: Arc<UdpRelay>, client_id: i64, target: String) -> Arc<Self> {
        let group = Arc::new(Self {
            group_id: rand::random(),
            relay,
            client_id,
            target,
            senders: FrameSenders::new(PENDING_CAP),
            closed: watch::Sender::new(false),
            filling: AtomicBool::new(false),
        });
        group.spawn_fill();
        group
    }

    /// 关闭连接组,组里的连接会全部断开
    pub fn close(&self) {
        self.closed.send_replace(true);
    }

    fn is_closed(&self) -> bool {
        *self.closed.borrow() || self.relay.is_closed()
    }

    /// 等待连接组关闭或者监听关闭
    async fn wait_closed(&self) {
        let mut closed = self.closed.subscribe();
        let mut relay_closed = self.relay.closed.subscribe();
        select! {
            _ = closed.wait_for(|it| *it) => {}
            _ = relay_closed.wait_for(|it| *it) => {}
        }
    }

    /// 在后台补齐连接,同一时间只有一个补齐任务
    fn spawn_fill(self: &Arc<Self>) {
        if self.filling.swap(true, Ordering::SeqCst) {
            return;
        }
        let group = self.clone();
        tokio::spawn(async move {
            loop {
                select! {
                    _ = group.wait_closed() => {}
                    _ = group.fill() => {}
                }
                group.filling.store(false, Ordering::SeqCst);

                //补齐任务结束之后,可能又有连接断开了,需要再检查一次,否则可能漏掉这次补齐
                if group.is_closed()
                    || group.senders.len() >= application::ARGS.udp_conn_count as usize
                    || group.filling.swap(true, Ordering::SeqCst)
                {
                    break;
                }
            }
        });
    }

    /// 从连接池获取连接,直到连接数达到要求
    async fn fill(self: &Arc<Self>) {
        while !self.is_closed() && self.senders.len() < application::ARGS.udp_conn_count as usize {
            let Some(pool) = tcp_pool::get_and_add_pool(self.client_id).await else {
                tokio::time::sleep(RETRY_INTERVAL).await;
                continue;
            };
            if let Err(e) = self.add_conn(pool).await {
                println!("-->UDP隧道获取连接失败:{:?}", e);
            }
        }
    }

    /// 让连接池连接加入连接组
    /// 发送的头部格式: 密文(CONNECT_TO_TARGET_UDP 长度 UdpHeader) HMAC(密文)
    async fn add_conn(self: &Arc<Self>, pool: TCPPool) -> Result<(), NpsError> {
        let TCPPool { mut tcp, keys, .. } = pool;
        let mut s2c = keys.cipher.s2c;
        let body = UdpHeader {
            group_id: self.group_id,
            session_timeout: application::ARGS.udp_session_timeout,
            target: self.target.clone(),
        }
        .encode();
        let mut header = Vec::with_capacity(2 + body.len() + crypto::TAG_LEN);
        header.push(head_flag::CONNECT_TO_TARGET_UDP);
        header.push(body.len() as u8);
        header.extend_from_slice(&body);
        s2c.apply_keystream(&mut header);
        let tag = crypto::header_tag(&keys.mac_key, &header);
        header.extend_from_slice(&tag);
        tcp.write_all(&header).await?;

        //连接卡住(丢包重传)时让发送队列尽快积压,分配器才能绕开这条连接
        udp_frame::limit_unsent(&tcp);

        let conn_id = NEXT_CONN_ID.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = mpsc::channel(udp_frame::SEND_QUEUE_LEN);
        self.senders.add(conn_id, tx);
        let group = self.clone();
        let c2s = keys.cipher.c2s;
        tokio::spawn(async move {
            let (reader, mut writer) = tokio::io::split(tcp);
            let reader = CipherReader::new(reader, c2s);

            //头部之后的数据继续使用发送头部的同一个加密器,密钥流位置与客户端保持一致
            select! {
                _ = group.wait_closed() => {}
                _ = udp_frame::write_frames(&mut writer, s2c, &mut rx) => {}
                _ = group.read_from_client(reader) => {}
            }
            group.senders.remove(conn_id);
            if !group.is_closed() {
                //连接断开了,补一条
                group.spawn_fill();
            }
        });
        Ok(())
    }

    /// 读取客户端发来的帧,发给对应的外部用户
    async fn read_from_client(&self, mut reader: CipherReader<ReadHalf<TcpStream>>) -> std::io::Result<()> {
        let mut buf = Vec::with_capacity(udp_frame::MAX_PAYLOAD_LEN);
        loop {
            let session_id = udp_frame::read_frame(&mut reader, &mut buf).await?;
            self.relay.reply_by_id(session_id, &buf).await;
        }
    }
}
