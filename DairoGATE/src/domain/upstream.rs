//! 域名访问的转发目标: 隧道(经过NPC)或端口转发(NPS直接连接)
//! 浏览器的请求直接在这里连接目标,不在NPS内部再连一次隧道或端口转发的端口

use crate::domain::{TargetRef, TARGET_NPC_TUNNEL, TARGET_FORWARD};
use crate::nps::nps_bridge::tcp_bridge;
use crate::nps::nps_pool::tcp_pool;
use crate::nps::nps_pool::tcp_pool::TCPPool;
use crate::{forward, nps};
use lib_np_common::crypto::CipherStream;
use lib_np_common::data_io_len::AtomicDataIOLen;
use lib_np_common::time_util;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::Notify;

/// 连接端口转发目标的超时时间
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// 转发目标当前的运行信息(来自隧道或端口转发的监听信息)
pub struct TargetLive {
    /// 转发目标
    pub target: TargetRef,

    /// 隧道所属的客户端ID(端口转发时为0)
    pub npc_id: i64,

    /// 目标端口(ip:端口)
    pub target_port: String,

    /// 隧道或端口转发的流量统计
    pub data_len: AtomicDataIOLen,

    /// 隧道或端口转发的桥接数统计
    pub bridge_count: Arc<AtomicUsize>,

    /// 隧道或端口转发被关闭时的通知
    pub closer: Arc<Notify>,
}

/// 查找转发目标的运行信息,结果和targets一一对应
/// 目标被停用、删除,或者客户端不在线时,隧道/端口转发的监听信息不存在,返回错误信息
pub async fn find_targets(targets: &[TargetRef]) -> Vec<Result<TargetLive, &'static str>> {
    let npc_tunnel_map = nps::NPC_TUNNEL_LIVE_MAP.lock().await;
    let mut list: Vec<Result<TargetLive, &'static str>> = targets
        .iter()
        .map(|target| {
            if target.target_type != TARGET_NPC_TUNNEL {
                return Err("");
            }
            let Some(live) = npc_tunnel_map.get(&target.id) else {
                return Err("隧道未启用、已被删除，或者穿透客户端不在线。");
            };
            if live.mode != 1 {
                return Err("隧道不是TCP模式。");
            }
            Ok(TargetLive {
                target: *target,
                npc_id: live.npc_id,
                target_port: live.target_port.clone(),
                data_len: live.data_len.clone(),
                bridge_count: live.bridge_count.clone(),
                closer: live.closer.clone(),
            })
        })
        .collect();
    drop(npc_tunnel_map);
    let forward_map = forward::FORWARD_LIVE_MAP.lock().await;
    for (i, target) in targets.iter().enumerate() {
        if target.target_type == TARGET_NPC_TUNNEL {
            continue;
        }
        list[i] = if target.target_type != TARGET_FORWARD {
            Err("不支持的转发目标。")
        } else {
            match forward_map.get(&target.id) {
                None => Err("端口转发未启用或已被删除。"),
                Some(live) if live.mode != 1 => Err("端口转发不是TCP模式。"),
                Some(live) => Ok(TargetLive {
                    target: *target,
                    npc_id: 0,
                    target_port: live.target_port.clone(),
                    data_len: live.data_len.clone(),
                    bridge_count: live.bridge_count.clone(),
                    closer: live.closer.clone(),
                }),
            }
        };
    }
    list
}

/// 连接目标失败的原因
pub enum ConnectError {
    /// 客户端不在线或者获取连接池超时(返回503)
    Unavailable(&'static str),

    /// 连接目标失败(返回502)
    Failed(String),
}

/// 连接转发目标
/// - counter 流量统计,数据经过这条连接时记到桥接和隧道(端口转发)的流量里
pub async fn connect(target: &TargetLive, counter: Counter) -> Result<CountingStream<UpstreamStream>, ConnectError> {
    let stream = if target.target.target_type == TARGET_NPC_TUNNEL {
        //从连接池里取出一条连接,通知客户端连接内网服务
        let Some(TCPPool { tcp: mut client_tcp, keys, .. }) = tcp_pool::get_and_add_pool(target.npc_id).await else {
            return Err(ConnectError::Unavailable("穿透客户端不在线，或者等待穿透客户端连接超时。"));
        };
        let mut s2c = keys.cipher.s2c;
        let header = tcp_bridge::connect_header(&mut s2c, &keys.mac_key, &target.target_port);
        if let Err(e) = client_tcp.write_all(&header).await {
            return Err(ConnectError::Failed(format!("和穿透客户端通信失败:{}", e)));
        }

        //之后的数据继续使用发送头部的同一个加密器,密钥流位置与客户端保持一致
        UpstreamStream::Tunnel(CipherStream::new(client_tcp, keys.cipher.c2s, s2c))
    } else {
        let tcp = match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(&target.target_port)).await {
            Ok(Ok(it)) => it,
            Ok(Err(e)) => return Err(ConnectError::Failed(format!("连接目标服务{}失败:{}", target.target_port, e))),
            Err(_) => return Err(ConnectError::Failed(format!("连接目标服务{}超时", target.target_port))),
        };
        let _ = tcp.set_nodelay(true);
        UpstreamStream::Direct(tcp)
    };
    Ok(CountingStream { inner: stream, counter })
}

/// 到目标的连接: 隧道是加密连接,端口转发是普通TCP连接
pub enum UpstreamStream {
    Tunnel(CipherStream<TcpStream>),
    Direct(TcpStream),
}

impl AsyncRead for UpstreamStream {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            UpstreamStream::Tunnel(it) => Pin::new(it).poll_read(cx, buf),
            UpstreamStream::Direct(it) => Pin::new(it).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for UpstreamStream {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            UpstreamStream::Tunnel(it) => Pin::new(it).poll_write(cx, buf),
            UpstreamStream::Direct(it) => Pin::new(it).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            UpstreamStream::Tunnel(it) => Pin::new(it).poll_flush(cx),
            UpstreamStream::Direct(it) => Pin::new(it).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            UpstreamStream::Tunnel(it) => Pin::new(it).poll_shutdown(cx),
            UpstreamStream::Direct(it) => Pin::new(it).poll_shutdown(cx),
        }
    }
}

/// 流量统计
#[derive(Clone)]
pub struct Counter {
    /// 这次桥接的流量
    pub bridge: AtomicDataIOLen,

    /// 隧道或端口转发的流量
    pub target: AtomicDataIOLen,

    /// 最后一次读写时间
    pub last_rw_time: Arc<AtomicU64>,
}

/// 统计流量的连接
/// 发给目标的数据记为入网流量,从目标收到的数据记为出网流量(和隧道、端口转发的统计方式一致)
pub struct CountingStream<S> {
    inner: S,
    counter: Counter,
}

impl<S> CountingStream<S> {
    pub fn new(inner: S, counter: Counter) -> Self {
        Self { inner, counter }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for CountingStream<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let start = buf.filled().len();
        let result = Pin::new(&mut self.inner).poll_read(cx, buf);
        let n = buf.filled().len() - start;
        if n > 0 {
            self.counter.bridge.add_out(n);
            self.counter.target.add_out(n);
            self.counter.last_rw_time.store(time_util::current_millis(), Ordering::Relaxed);
        }
        result
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for CountingStream<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.inner).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = result {
            if n > 0 {
                self.counter.bridge.add_in(n);
                self.counter.target.add_in(n);
                self.counter.last_rw_time.store(time_util::current_millis(), Ordering::Relaxed);
            }
        }
        result
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}
