//! UDP隧道在TCP连接上传输时使用的帧格式及发送分配器
//!
//! 一条UDP隧道使用一组(N条)TCP连接,隧道里所有会话的数据都在这组连接上传输,
//! 每个UDP包封装成一帧: 会话ID(u32) + 长度(u16) + UDP数据,帧经过所属连接的流加密器加密
//!
//! 发送时每一帧都放到发送队列剩余容量最多的连接上(一样多时轮流选),
//! 某条连接因为丢包重传卡住时,它的队列会开始积压,后面的包就会自动绕开它
//! 为了让卡住的连接尽快在队列上体现出来,这些连接要调用limit_unsent()

use crate::crypto::{Cipher, StreamCipher};
use std::collections::VecDeque;
use std::sync::Mutex;
use tokio::io::{self, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;

/// 帧头长度: 会话ID(4) + 长度(2)
pub const FRAME_HEAD_LEN: usize = 6;

/// 一个UDP包的最大长度
pub const MAX_PAYLOAD_LEN: usize = u16::MAX as usize;

/// 每条连接的发送队列长度(帧数)
pub const SEND_QUEUE_LEN: usize = 256;

/// 一次写入TCP的最大字节数,队列里积压了多个帧时合并写入,减少系统调用
const MAX_BATCH_LEN: usize = 64 * 1024;

/// UDP桥接头部的内容,格式: 连接组ID(u64) + 会话超时秒数(u16) + 目标地址
/// 外层和TCP桥接头部一样: 密文(CONNECT_TO_TARGET_UDP 长度 内容) HMAC(密文)
#[derive(Debug, PartialEq)]
pub struct UdpHeader {
    /// 连接组ID,同一条UDP隧道的N条连接使用同一个ID,客户端用它把这些连接归到同一组
    pub group_id: u64,

    /// 服务端的会话空闲超时(秒)
    pub session_timeout: u16,

    /// 目标地址,格式: 53 或 192.168.1.2:53
    pub target: String,
}

impl UdpHeader {
    pub fn encode(&self) -> Vec<u8> {
        let mut body = Vec::with_capacity(8 + 2 + self.target.len());
        body.extend_from_slice(&self.group_id.to_be_bytes());
        body.extend_from_slice(&self.session_timeout.to_be_bytes());
        body.extend_from_slice(self.target.as_bytes());
        body
    }

    pub fn decode(body: &[u8]) -> Option<Self> {
        if body.len() < 10 {
            return None;
        }
        Some(Self {
            group_id: u64::from_be_bytes(body[..8].try_into().ok()?),
            session_timeout: u16::from_be_bytes([body[8], body[9]]),
            target: String::from_utf8(body[10..].to_vec()).ok()?,
        })
    }
}

/// 发送缓冲区满了时最多等待的时间,超过就丢弃这个包
const UDP_SEND_WAIT: std::time::Duration = std::time::Duration::from_millis(10);

/// 往UDP socket发送一个包,target为None时发给connect的地址
/// 发送缓冲区满了时最多等待一小段时间,还是发不出去就丢弃(和UDP本身的语义一致),不能长时间阻塞其他会话
/// 不能只用try_send: 刚创建的socket在tokio收到第一次可写事件之前,try_send总是返回WouldBlock,会导致每个会话的第一个包丢失
pub async fn udp_send(socket: &tokio::net::UdpSocket, data: &[u8], target: Option<std::net::SocketAddr>) {
    let result = match target {
        Some(addr) => socket.try_send_to(data, addr),
        None => socket.try_send(data),
    };
    if matches!(&result, Err(e) if e.kind() == io::ErrorKind::WouldBlock) {
        let _ = match target {
            Some(addr) => tokio::time::timeout(UDP_SEND_WAIT, socket.send_to(data, addr)).await,
            None => tokio::time::timeout(UDP_SEND_WAIT, socket.send(data)).await,
        };
    }
}

/// 限制连接在内核里没有发出去的数据量(TCP_NOTSENT_LOWAT)
///
/// TCP因为丢包重传卡住时,写入照样会成功,数据只是堆在内核的发送缓冲区里,应用层的发送队列一直是空的,
/// 分配器就看不出这条连接卡住了;设置之后,内核里还有没发出去的数据时这条连接就不可写,
/// 应用层的发送队列马上开始积压,分配器就会把后面的包放到其他连接上
/// 支持Linux、Android、macOS、iOS,其他系统上不做任何处理
/// 返回是否设置成功
#[allow(unused_variables)]
pub fn limit_unsent<T: UnsentFd>(tcp: &T) -> bool {
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        const TCP_NOTSENT_LOWAT: libc::c_int = libc::TCP_NOTSENT_LOWAT;

        //libc没有定义Apple平台的这个常量,值来自SDK的netinet/tcp.h
        #[cfg(target_vendor = "apple")]
        const TCP_NOTSENT_LOWAT: libc::c_int = 0x201;

        //只有内核里的数据全部发出去之后才可写
        let lowat: libc::c_int = 1;
        let result = unsafe {
            libc::setsockopt(
                tcp.as_raw_fd(),
                libc::IPPROTO_TCP,
                TCP_NOTSENT_LOWAT,
                &lowat as *const libc::c_int as *const libc::c_void,
                size_of::<libc::c_int>() as libc::socklen_t,
            )
        };
        return result == 0;
    }
    #[allow(unreachable_code)]
    false
}

/// limit_unsent()支持的socket类型
#[cfg(unix)]
pub trait UnsentFd: std::os::fd::AsRawFd {}
#[cfg(unix)]
impl<T: std::os::fd::AsRawFd> UnsentFd for T {}
#[cfg(not(unix))]
pub trait UnsentFd {}
#[cfg(not(unix))]
impl<T> UnsentFd for T {}

/// 封装一帧(未加密)
/// 超过最大长度的包会被截断,正常情况下UDP包不会超过这个长度
pub fn build_frame(session_id: u32, data: &[u8]) -> Vec<u8> {
    let data = &data[..data.len().min(MAX_PAYLOAD_LEN)];
    let mut frame = Vec::with_capacity(FRAME_HEAD_LEN + data.len());
    frame.extend_from_slice(&session_id.to_be_bytes());
    frame.extend_from_slice(&(data.len() as u16).to_be_bytes());
    frame.extend_from_slice(data);
    frame
}

/// 读取一帧,返回会话ID,数据放在buf里
/// reader必须是已经解密的读取端(CipherReader)
pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R, buf: &mut Vec<u8>) -> io::Result<u32> {
    let mut head = [0u8; FRAME_HEAD_LEN];
    reader.read_exact(&mut head).await?;
    let session_id = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
    let len = u16::from_be_bytes([head[4], head[5]]) as usize;
    buf.resize(len, 0);
    reader.read_exact(buf).await?;
    Ok(session_id)
}

/// 把发送队列里的帧加密后写入TCP,直到队列关闭或者写入失败
/// 队列里积压了多个帧时合并成一次写入
pub async fn write_frames<W: AsyncWrite + Unpin>(
    writer: &mut W,
    mut cipher: Cipher,
    rx: &mut mpsc::Receiver<Vec<u8>>,
) -> io::Result<()> {
    let mut batch = Vec::with_capacity(MAX_BATCH_LEN);
    while let Some(frame) = rx.recv().await {
        batch.clear();
        batch.extend_from_slice(&frame);
        while batch.len() < MAX_BATCH_LEN {
            match rx.try_recv() {
                Ok(frame) => batch.extend_from_slice(&frame),
                Err(_) => break,
            }
        }
        cipher.apply_keystream(&mut batch);
        writer.write_all(&batch).await?;
    }
    Ok(())
}

/// 一个连接组的发送分配器
pub struct FrameSenders {
    inner: Mutex<SendersInner>,

    /// 组里还没有连接时最多缓存的帧数,0表示不缓存
    pending_cap: usize,
}

struct SendersInner {
    /// 连接ID及其发送队列
    list: Vec<(u64, mpsc::Sender<Vec<u8>>)>,

    /// 组里还没有连接时缓存的帧,第一条连接加入后立即发出
    pending: VecDeque<Vec<u8>>,

    /// 下一次优先选择的位置,剩余容量一样多时轮流选,让包分散到各条连接上
    next: usize,
}

impl FrameSenders {
    pub fn new(pending_cap: usize) -> Self {
        Self {
            inner: Mutex::new(SendersInner {
                list: Vec::new(),
                pending: VecDeque::new(),
                next: 0,
            }),
            pending_cap,
        }
    }

    /// 添加一条连接的发送队列,并把缓存的帧发给这条连接
    pub fn add(&self, conn_id: u64, sender: mpsc::Sender<Vec<u8>>) {
        let mut inner = self.inner.lock().unwrap();
        while let Some(frame) = inner.pending.pop_front() {
            if sender.try_send(frame).is_err() {
                break;
            }
        }
        inner.pending.clear();
        inner.list.push((conn_id, sender));
    }

    /// 移除一条连接,返回剩余的连接数
    pub fn remove(&self, conn_id: u64) -> usize {
        let mut inner = self.inner.lock().unwrap();
        inner.list.retain(|(id, _)| *id != conn_id);
        inner.list.len()
    }

    /// 当前连接数
    pub fn len(&self) -> usize {
        self.inner.lock().unwrap().list.len()
    }

    /// 发送一帧,放到发送队列剩余容量最多的连接上,一样多时轮流选
    /// 所有队列都满了时直接丢弃(和UDP本身的语义一致),返回false
    pub fn send(&self, frame: Vec<u8>) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let count = inner.list.len();
        if count == 0 {
            if inner.pending.len() < self.pending_cap {
                inner.pending.push_back(frame);
                return true;
            }
            return false;
        }

        //从上次选择的下一个位置开始找,只有剩余容量更多时才替换,所以容量一样多时会轮流选
        let start = inner.next % count;
        let mut best: Option<(usize, usize)> = None;
        for i in 0..count {
            let index = (start + i) % count;
            let sender = &inner.list[index].1;
            if sender.is_closed() {
                continue;
            }
            let capacity = sender.capacity();
            if best.is_none_or(|(_, it)| capacity > it) {
                best = Some((index, capacity));
            }
        }
        let Some((index, _)) = best else {
            return false;
        };
        inner.next = index + 1;
        match inner.list[index].1.try_send(frame) {
            Ok(_) => true,
            Err(TrySendError::Full(_)) | Err(TrySendError::Closed(_)) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{conn_keys, CipherReader};

    #[tokio::test]
    async fn frame_round_trip() {
        let keys = conn_keys(&[7u8; 32], &[9u8; 16]);
        let (client, server) = tokio::io::duplex(1024 * 1024);
        let (tx, mut rx) = mpsc::channel(SEND_QUEUE_LEN);
        let big = vec![0xABu8; MAX_PAYLOAD_LEN];
        tx.send(build_frame(1, b"")).await.unwrap();
        tx.send(build_frame(2, b"hello")).await.unwrap();
        tx.send(build_frame(u32::MAX, &big)).await.unwrap();
        drop(tx);
        let mut writer = client;
        write_frames(&mut writer, keys.cipher.s2c, &mut rx).await.unwrap();

        let keys = conn_keys(&[7u8; 32], &[9u8; 16]);
        let mut reader = CipherReader::new(server, keys.cipher.s2c);
        let mut buf = Vec::new();
        assert_eq!(read_frame(&mut reader, &mut buf).await.unwrap(), 1);
        assert!(buf.is_empty());
        assert_eq!(read_frame(&mut reader, &mut buf).await.unwrap(), 2);
        assert_eq!(buf, b"hello");
        assert_eq!(read_frame(&mut reader, &mut buf).await.unwrap(), u32::MAX);
        assert_eq!(buf, big);
    }

    #[test]
    fn udp_header() {
        let header = UdpHeader { group_id: 0x0102030405060708, session_timeout: 60, target: "192.168.1.2:53".to_string() };
        assert_eq!(UdpHeader::decode(&header.encode()), Some(header));
        assert_eq!(UdpHeader::decode(&[0u8; 9]), None);
    }

    #[test]
    fn oversize_payload_is_truncated() {
        let frame = build_frame(1, &vec![0u8; MAX_PAYLOAD_LEN + 10]);
        assert_eq!(frame.len(), FRAME_HEAD_LEN + MAX_PAYLOAD_LEN);
        assert_eq!(&frame[4..6], &u16::MAX.to_be_bytes());
    }

    #[test]
    fn pick_queue_with_most_capacity() {
        let senders = FrameSenders::new(0);
        let (tx1, mut rx1) = mpsc::channel(4);
        let (tx2, mut rx2) = mpsc::channel(4);
        senders.add(1, tx1);
        senders.add(2, tx2);

        //两条队列都没有被读取,包应该平均分到两条连接上
        assert!(senders.send(vec![1]));
        assert!(senders.send(vec![2]));
        assert!(senders.send(vec![3]));
        assert!(senders.send(vec![4]));
        let mut n1 = 0;
        while rx1.try_recv().is_ok() {
            n1 += 1;
        }
        let mut n2 = 0;
        while rx2.try_recv().is_ok() {
            n2 += 1;
        }
        assert_eq!((n1, n2), (2, 2));

        //连接1一直不读(卡住),连接2正常读取: 连接1的队列满了之后,所有的包都走连接2,一个都不会丢
        let senders = FrameSenders::new(0);
        let (tx1, _rx1) = mpsc::channel(4);
        let (tx2, mut rx2) = mpsc::channel(4);
        senders.add(1, tx1);
        senders.add(2, tx2);
        let mut n2 = 0;
        for _ in 0..20 {
            for _ in 0..4 {
                assert!(senders.send(vec![0]), "有空闲的连接时不应该丢包");
            }
            while rx2.try_recv().is_ok() {
                n2 += 1;
            }
        }
        assert!(n2 >= 20 * 4 - 4, "最多只有4个包(队列长度)进了卡住的连接: {}", n2);
    }

    #[test]
    fn round_robin_when_all_idle() {
        //流量小的时候队列总是空的,包要轮流走每条连接,而不是一直走同一条
        let senders = FrameSenders::new(0);
        let mut receivers = Vec::new();
        for id in 0..4 {
            let (tx, rx) = mpsc::channel(4);
            senders.add(id, tx);
            receivers.push(rx);
        }
        let mut counts = [0; 4];
        for _ in 0..100 {
            assert!(senders.send(vec![0]));
            for (i, rx) in receivers.iter_mut().enumerate() {
                while rx.try_recv().is_ok() {
                    counts[i] += 1;
                }
            }
        }
        assert_eq!(counts, [25; 4]);
    }

    #[tokio::test]
    async fn limit_unsent_does_not_break_socket() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let client = tokio::spawn(async move { tokio::net::TcpStream::connect(addr).await.unwrap() });
        let (mut server, _) = listener.accept().await.unwrap();
        let mut client = client.await.unwrap();
        let ok = limit_unsent(&server) && limit_unsent(&client);
        #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
        assert!(ok, "设置TCP_NOTSENT_LOWAT失败");
        let _ = ok;
        let data = vec![1u8; 1024 * 1024];
        let writer = tokio::spawn(async move {
            server.write_all(&data).await.unwrap();
        });
        let mut got = vec![0u8; 1024 * 1024];
        client.read_exact(&mut got).await.unwrap();
        writer.await.unwrap();
        assert!(got.iter().all(|it| *it == 1));
    }

    #[test]
    fn drop_when_all_full_or_closed() {
        let senders = FrameSenders::new(0);
        assert!(!senders.send(vec![0]), "没有连接时不缓存");

        let (tx, rx) = mpsc::channel(1);
        senders.add(1, tx);
        assert!(senders.send(vec![0]));
        assert!(!senders.send(vec![0]), "队列满了直接丢弃");
        drop(rx);
        assert!(!senders.send(vec![0]), "连接已关闭");
        assert_eq!(senders.remove(1), 0);
    }

    #[test]
    fn pending_until_first_connection() {
        let senders = FrameSenders::new(2);
        assert!(senders.send(vec![1]));
        assert!(senders.send(vec![2]));
        assert!(!senders.send(vec![3]), "超过缓存数量直接丢弃");
        let (tx, mut rx) = mpsc::channel(8);
        senders.add(1, tx);
        assert_eq!(rx.try_recv().unwrap(), vec![1]);
        assert_eq!(rx.try_recv().unwrap(), vec![2]);
        assert!(rx.try_recv().is_err());
    }
}
