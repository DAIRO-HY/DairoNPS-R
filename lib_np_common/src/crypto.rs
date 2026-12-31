//! NPS与NPC之间的通信加密
//!
//! - 数据加密: AES-128-CTR,密钥流与数据异或,加密前后长度不变,读到多少加密多少,不需要分帧
//! - 身份认证/防篡改: HMAC-SHA256
//! - 密钥派生: HKDF-SHA256
//!
//! 注意事项:
//! - CTR模式与位置相关,一条连接的一个方向从头到尾只能使用同一个Cipher对象
//! - 同一组(密钥,IV)绝对不能用于两段不同的数据,所以每个方向、每条连接都单独派生密钥
//! - 客户端秘钥本身永远不在网络上传输

use aes::Aes128;
use ctr::cipher::KeyIvInit;

/// 使用加密器时需要引入这个trait(apply_keystream)
pub use ctr::cipher::StreamCipher;
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf};

type HmacSha256 = Hmac<Sha256>;

/// 数据流加密算法
pub type Cipher = ctr::Ctr128BE<Aes128>;

/// 随机数长度
pub const NONCE_LEN: usize = 16;

/// 客户端标识长度
pub const KEY_ID_LEN: usize = 16;

/// HMAC长度
pub const TAG_LEN: usize = 32;

/// 客户端实例ID长度
pub const INSTANCE_ID_LEN: usize = 16;

/// 会话主密钥长度
pub const MASTER_LEN: usize = 32;

pub type Nonce = [u8; NONCE_LEN];
pub type KeyId = [u8; KEY_ID_LEN];
pub type Tag = [u8; TAG_LEN];
pub type Master = [u8; MASTER_LEN];
pub type InstanceId = [u8; INSTANCE_ID_LEN];

/// 生成一个随机数
pub fn random_nonce() -> Nonce {
    let mut nonce = [0u8; NONCE_LEN];
    getrandom::fill(&mut nonce).expect("获取系统随机数失败");
    nonce
}

/// 客户端标识,服务端通过它找到对应的客户端,由秘钥单向计算得到,无法反推出秘钥
pub fn key_id(key: &str) -> KeyId {
    let mut hasher = Sha256::new();
    hasher.update(b"dairo-key-id");
    hasher.update(key.as_bytes());
    let hash = hasher.finalize();
    let mut id = [0u8; KEY_ID_LEN];
    id.copy_from_slice(&hash[..KEY_ID_LEN]);
    id
}

fn new_mac(key: &[u8], parts: &[&[u8]]) -> HmacSha256 {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC支持任意长度的密钥");
    for part in parts {
        mac.update(part);
    }
    mac
}

fn hmac(key: &[u8], parts: &[&[u8]]) -> Tag {
    new_mac(key, parts).finalize().into_bytes().into()
}

/// 常量时间校验HMAC,避免通过比较耗时猜出正确的值
fn verify(key: &[u8], parts: &[&[u8]], tag: &[u8]) -> bool {
    new_mac(key, parts).verify_slice(tag).is_ok()
}

// ---------------------------------------- 登录认证 ----------------------------------------

/// 登录时服务端证明自己持有秘钥
pub fn server_proof(key: &str, key_id: &KeyId, nonce_c: &Nonce, nonce_s: &Nonce) -> Tag {
    hmac(key.as_bytes(), &[b"s-auth", key_id, nonce_c, nonce_s])
}

/// 校验服务端的证明
pub fn verify_server_proof(key: &str, key_id: &KeyId, nonce_c: &Nonce, nonce_s: &Nonce, tag: &Tag) -> bool {
    verify(key.as_bytes(), &[b"s-auth", key_id, nonce_c, nonce_s], tag)
}

/// 登录时客户端证明自己持有秘钥
pub fn client_proof(key: &str, key_id: &KeyId, nonce_c: &Nonce, nonce_s: &Nonce) -> Tag {
    hmac(key.as_bytes(), &[b"c-auth", key_id, nonce_c, nonce_s])
}

/// 校验客户端的证明
pub fn verify_client_proof(key: &str, key_id: &KeyId, nonce_c: &Nonce, nonce_s: &Nonce, tag: &Tag) -> bool {
    verify(key.as_bytes(), &[b"c-auth", key_id, nonce_c, nonce_s], tag)
}

/// 派生会话主密钥,每次登录都不一样
pub fn derive_master(key: &str, nonce_c: &Nonce, nonce_s: &Nonce) -> Master {
    let mut salt = [0u8; NONCE_LEN * 2];
    salt[..NONCE_LEN].copy_from_slice(nonce_c);
    salt[NONCE_LEN..].copy_from_slice(nonce_s);
    let mut master = [0u8; MASTER_LEN];
    Hkdf::<Sha256>::new(Some(&salt), key.as_bytes())
        .expand(b"dairo-master", &mut master)
        .expect("HKDF输出长度合法");
    master
}

/// 通过HKDF派生32字节:前16字节作为AES密钥,后16字节作为IV
fn derive_cipher(master: &Master, salt: Option<&[u8]>, info: &[u8]) -> Cipher {
    let mut okm = [0u8; 32];
    Hkdf::<Sha256>::new(salt, master)
        .expand(info, &mut okm)
        .expect("HKDF输出长度合法");
    Cipher::new(okm[..16].into(), okm[16..].into())
}

/// 一条连接两个方向的加密器
pub struct DuplexCipher {
    /// 服务端 → 客户端
    pub s2c: Cipher,

    /// 客户端 → 服务端
    pub c2s: Cipher,
}

/// 主连接的加密器
pub fn main_cipher(master: &Master) -> DuplexCipher {
    DuplexCipher {
        s2c: derive_cipher(master, None, b"main-s2c"),
        c2s: derive_cipher(master, None, b"main-c2s"),
    }
}

// ---------------------------------------- 连接池 ----------------------------------------

/// 加入连接池时客户端的证明
pub fn pool_proof(master: &Master, client_id: i64, pool_nonce: &Nonce) -> Tag {
    hmac(master, &[b"pool-auth", &client_id.to_be_bytes(), pool_nonce])
}

/// 校验加入连接池时客户端的证明
pub fn verify_pool_proof(master: &Master, client_id: i64, pool_nonce: &Nonce, tag: &Tag) -> bool {
    verify(master, &[b"pool-auth", &client_id.to_be_bytes(), pool_nonce], tag)
}

/// 连接池中一条连接的密钥,每条连接都不一样
pub struct ConnKeys {
    pub cipher: DuplexCipher,

    /// 桥接头部的HMAC密钥
    pub mac_key: [u8; 32],
}

/// 派生连接池中一条连接的密钥
pub fn conn_keys(master: &Master, pool_nonce: &Nonce) -> ConnKeys {
    let mut mac_key = [0u8; 32];
    Hkdf::<Sha256>::new(Some(pool_nonce), master)
        .expand(b"conn-mac", &mut mac_key)
        .expect("HKDF输出长度合法");
    ConnKeys {
        cipher: DuplexCipher {
            s2c: derive_cipher(master, Some(pool_nonce), b"conn-s2c"),
            c2s: derive_cipher(master, Some(pool_nonce), b"conn-c2s"),
        },
        mac_key,
    }
}

/// 计算桥接头部(密文)的HMAC
pub fn header_tag(mac_key: &[u8; 32], ciphertext: &[u8]) -> Tag {
    hmac(mac_key, &[b"bridge-header", ciphertext])
}

/// 校验桥接头部(密文)的HMAC
pub fn verify_header_tag(mac_key: &[u8; 32], ciphertext: &[u8], tag: &Tag) -> bool {
    verify(mac_key, &[b"bridge-header", ciphertext], tag)
}

// ---------------------------------------- 加密读写 ----------------------------------------

/// 读到数据后立即解密,可以像普通流一样使用read_u8、read_exact等方法
pub struct CipherReader<R> {
    inner: R,
    cipher: Cipher,
}

impl<R> CipherReader<R> {
    pub fn new(inner: R, cipher: Cipher) -> Self {
        Self { inner, cipher }
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for CipherReader<R> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let start = buf.filled().len();
        ready!(Pin::new(&mut this.inner).poll_read(cx, buf))?;

        //只解密本次新读到的数据
        this.cipher.apply_keystream(&mut buf.filled_mut()[start..]);
        Poll::Ready(Ok(()))
    }
}

/// 加密后写入
/// 注意: write_all一旦开始执行就不能被取消(例如放在select!的分支条件里),否则密钥流位置会和对方错开
pub struct CipherWriter<W> {
    inner: W,
    cipher: Cipher,
    buf: Vec<u8>,
}

impl<W: AsyncWrite + Unpin> CipherWriter<W> {
    pub fn new(inner: W, cipher: Cipher) -> Self {
        Self { inner, cipher, buf: Vec::new() }
    }

    pub async fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        self.buf.clear();
        self.buf.extend_from_slice(data);
        self.cipher.apply_keystream(&mut self.buf);
        self.inner.write_all(&self.buf).await
    }

    pub async fn write_u8(&mut self, v: u8) -> io::Result<()> {
        self.write_all(&[v]).await
    }

    pub async fn shutdown(&mut self) -> io::Result<()> {
        self.inner.shutdown().await
    }
}

/// 双向加密的连接: 读到的数据立即解密,写入的数据加密后再发送
/// 可以当作普通连接使用(例如交给hyper收发HTTP请求)
pub struct CipherStream<S> {
    inner: S,

    /// 解密读到的数据
    read_cipher: Cipher,

    /// 加密要写入的数据
    write_cipher: Cipher,

    /// 已经加密、还没写完的数据
    /// CTR模式下加密就会推进密钥流,所以加密后的数据必须全部写出去,不能因为对方暂时写不进去就丢掉
    write_buf: Vec<u8>,

    /// write_buf中已经写出去的位置
    write_pos: usize,
}

/// 每次最多加密多少字节,避免一次性复制太大的数据
const CIPHER_STREAM_CHUNK: usize = 16 * 1024;

impl<S> CipherStream<S> {
    pub fn new(inner: S, read_cipher: Cipher, write_cipher: Cipher) -> Self {
        Self {
            inner,
            read_cipher,
            write_cipher,
            write_buf: Vec::new(),
            write_pos: 0,
        }
    }
}

impl<S: AsyncWrite + Unpin> CipherStream<S> {
    /// 把已经加密的数据全部写出去
    fn poll_drain(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        while self.write_pos < self.write_buf.len() {
            let n = ready!(Pin::new(&mut self.inner).poll_write(cx, &self.write_buf[self.write_pos..]))?;
            if n == 0 {
                return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
            }
            self.write_pos += n;
        }
        self.write_buf.clear();
        self.write_pos = 0;
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for CipherStream<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let start = buf.filled().len();
        ready!(Pin::new(&mut this.inner).poll_read(cx, buf))?;

        //只解密本次新读到的数据
        this.read_cipher.apply_keystream(&mut buf.filled_mut()[start..]);
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for CipherStream<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let this = &mut *self;

        //上一次加密的数据没写完之前,不能接收新数据
        ready!(this.poll_drain(cx))?;
        let n = buf.len().min(CIPHER_STREAM_CHUNK);
        this.write_buf.extend_from_slice(&buf[..n]);
        this.write_cipher.apply_keystream(&mut this.write_buf);

        //数据已经加密保存,尽量马上写出去,写不完的部分在下次写入或flush时继续写
        if let Poll::Ready(Err(e)) = this.poll_drain(cx) {
            return Poll::Ready(Err(e));
        }
        Poll::Ready(Ok(n))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        ready!(this.poll_drain(cx))?;
        Pin::new(&mut this.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        ready!(this.poll_drain(cx))?;
        Pin::new(&mut this.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    const KEY: &str = "AbCdEfGh12345678";

    #[test]
    fn handshake_proofs() {
        let id = key_id(KEY);
        let (nc, ns) = (random_nonce(), random_nonce());
        let sp = server_proof(KEY, &id, &nc, &ns);
        let cp = client_proof(KEY, &id, &nc, &ns);
        assert!(verify_server_proof(KEY, &id, &nc, &ns, &sp));
        assert!(verify_client_proof(KEY, &id, &nc, &ns, &cp));

        //服务端和客户端的证明不能互相冒用
        assert_ne!(sp, cp);
        assert!(!verify_client_proof(KEY, &id, &nc, &ns, &sp));

        //秘钥错误
        assert!(!verify_client_proof("wrong-key-1234567", &id, &nc, &ns, &cp));

        //随机数不同
        assert!(!verify_client_proof(KEY, &id, &nc, &random_nonce(), &cp));
    }

    #[test]
    fn master_is_deterministic_and_unique() {
        let (nc, ns) = (random_nonce(), random_nonce());
        assert_eq!(derive_master(KEY, &nc, &ns), derive_master(KEY, &nc, &ns));
        assert_ne!(derive_master(KEY, &nc, &ns), derive_master(KEY, &nc, &random_nonce()));
        assert_ne!(derive_master(KEY, &nc, &ns), derive_master("other-key-123456", &nc, &ns));
    }

    #[test]
    fn directions_use_different_keystream() {
        let master = derive_master(KEY, &random_nonce(), &random_nonce());
        let mut c = main_cipher(&master);
        let (mut a, mut b) = ([0u8; 64], [0u8; 64]);
        c.s2c.apply_keystream(&mut a);
        c.c2s.apply_keystream(&mut b);
        assert_ne!(a, b);

        //不同连接池连接的密钥也不同
        let mut k1 = conn_keys(&master, &random_nonce());
        let mut k2 = conn_keys(&master, &random_nonce());
        let (mut x, mut y) = ([0u8; 64], [0u8; 64]);
        k1.cipher.s2c.apply_keystream(&mut x);
        k2.cipher.s2c.apply_keystream(&mut y);
        assert_ne!(x, y);
        assert_ne!(k1.mac_key, k2.mac_key);
    }

    #[test]
    fn pool_proof_binds_client_and_nonce() {
        let master = derive_master(KEY, &random_nonce(), &random_nonce());
        let nonce = random_nonce();
        let tag = pool_proof(&master, 7, &nonce);
        assert!(verify_pool_proof(&master, 7, &nonce, &tag));
        assert!(!verify_pool_proof(&master, 8, &nonce, &tag));
        assert!(!verify_pool_proof(&master, 7, &random_nonce(), &tag));
    }

    #[test]
    fn header_tamper_detected() {
        let master = derive_master(KEY, &random_nonce(), &random_nonce());
        let keys = conn_keys(&master, &random_nonce());
        let mut ct = b"127.0.0.1:80".to_vec();
        let tag = header_tag(&keys.mac_key, &ct);
        assert!(verify_header_tag(&keys.mac_key, &ct, &tag));
        let last = ct.len() - 1;
        ct[last] ^= 0x02;
        assert!(!verify_header_tag(&keys.mac_key, &ct, &tag));
    }

    /// 按随机大小分块加密、再按另一种随机大小分块解密,结果必须一致
    #[tokio::test]
    async fn stream_roundtrip_with_random_chunks() {
        let master = derive_master(KEY, &random_nonce(), &random_nonce());
        let data: Vec<u8> = (0..200_000u32).map(|i| (i * 31 % 251) as u8).collect();

        let mut sender = main_cipher(&master).s2c;
        let mut encrypted = data.clone();
        let mut pos = 0;
        let mut seed = 12345u32;
        while pos < encrypted.len() {
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            let n = (seed as usize % 3000 + 1).min(encrypted.len() - pos);
            sender.apply_keystream(&mut encrypted[pos..pos + n]);
            pos += n;
        }
        assert_ne!(encrypted, data);

        let mut reader = CipherReader::new(&encrypted[..], main_cipher(&master).s2c);
        let mut decrypted = Vec::new();
        let mut buf = [0u8; 777];
        loop {
            let n = reader.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            decrypted.extend_from_slice(&buf[..n]);
        }
        assert_eq!(decrypted, data);
    }

    #[tokio::test]
    async fn writer_reader_roundtrip() {
        let master = derive_master(KEY, &random_nonce(), &random_nonce());
        let mut out = Vec::new();
        {
            let mut w = CipherWriter::new(&mut out, main_cipher(&master).c2s);
            w.write_u8(1).await.unwrap();
            w.write_all(&42i64.to_be_bytes()).await.unwrap();
            w.write_all(b"hello").await.unwrap();
        }
        let mut r = CipherReader::new(&out[..], main_cipher(&master).c2s);
        assert_eq!(r.read_u8().await.unwrap(), 1);
        assert_eq!(r.read_i64().await.unwrap(), 42);
        let mut s = [0u8; 5];
        r.read_exact(&mut s).await.unwrap();
        assert_eq!(&s, b"hello");
    }

    #[tokio::test]
    async fn cipher_stream_roundtrip() {
        let master = derive_master(KEY, &random_nonce(), &random_nonce());
        let keys = || conn_keys(&master, &[7u8; NONCE_LEN]);

        //模拟NPS与NPC: 一端用CipherStream,另一端用原来的读写方式,确认两边的密钥流位置一致
        let (a, b) = tokio::io::duplex(1000);
        let k = keys();
        let mut stream = CipherStream::new(a, k.cipher.c2s, k.cipher.s2c);
        let data: Vec<u8> = (0..100_000u32).map(|it| (it % 251) as u8).collect();
        let send = data.clone();
        let writer = tokio::spawn(async move {
            stream.write_all(&send).await.unwrap();
            stream.flush().await.unwrap();
            let mut reply = vec![0u8; 5];
            stream.read_exact(&mut reply).await.unwrap();
            reply
        });
        let k = keys();
        let (br, bw) = tokio::io::split(b);
        let mut reader = CipherReader::new(br, k.cipher.s2c);
        let mut received = vec![0u8; data.len()];
        reader.read_exact(&mut received).await.unwrap();
        assert_eq!(received, data);
        let mut w = CipherWriter::new(bw, k.cipher.c2s);
        w.write_all(b"world").await.unwrap();
        assert_eq!(writer.await.unwrap(), b"world");
    }
}
