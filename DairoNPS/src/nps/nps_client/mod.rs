pub mod nps_session;
// pub mod header_util;

use crate::application;
use crate::dao::client_dao;
use crate::nps::nps_pool::tcp_pool;
use crate::nps::nps_timer;
use crate::nps_error::NpsError;
use lib_np_common::crypto::{self, CipherReader, CipherWriter};
use lib_np_common::head_flag;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::select;
use tokio::time::{timeout, Duration};

/// 握手阶段读取数据的超时时间,避免恶意连接只连不发,一直占用资源
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(3);

// NPS模块开启
pub fn ready() {
    // 启动定时任务
    nps_timer::init();
    tokio::spawn(async {
        spawn_start().await;
        println!("NPS服务端监听已关闭。");
    });
}

async fn spawn_start() {
    select! {
        _ = application::SHUTDOWN_NOTIFY.notified() => {
            application::IS_NPS_SERVER_DROP.store(true, Ordering::Relaxed);
            return;
        }
        result = start() => {//等待客户端连接
            if let Err(e) = result {
                eprintln!("监听客户端发生了错误:{:?}", e);
            }
        }
    }
}

/// 监听客户端连接
async fn start() -> Result<(), NpsError> {
    let listener = TcpListener::bind(format!("0.0.0.0:{}",application::ARGS.tcp_port)).await?;
    loop {
        let (tcp_stream, addr) = listener.accept().await?;

        //关闭Nagle算法,小数据包立即发送,否则交互频繁的应用(SSH、数据库等)可能被延迟确认卡住几十毫秒
        let _ = tcp_stream.set_nodelay(true);
        
        // println!("接收到客户端连接请求,端口:{}监听成功。", 1781);
        tokio::spawn(async move {
            match handle_accept(tcp_stream, addr).await {
                Err(NpsError::PoolIsFull) => {
                    //Tcp连接池被填充满了，不做任何处理
                    //println!("-->{}",NpsError::PoolIsFull)
                }
                Err(NpsError::IoError(e)) => {
                    //@TODO: 应该写入日志
                    println!("处理客户端连接发生错误:{:?}", e);
                }
                Ok(()) | _ => {}
            };
            // println!("客户端连接处理结束。");
        });
    }
}

/**
 * 分配连接
 * @param socketClient 与客户端的连接
 */
async fn handle_accept(mut tcp_stream: TcpStream, addr: SocketAddr) -> Result<(), NpsError> {
    //读取第一个标记字节,通过该自己判断该连接类型(设置超时,避免恶意连接)
    let flag = timeout(HANDSHAKE_TIMEOUT, tcp_stream.read_u8()).await??;
    // println!("接收到客户端连接请求,标记:{}", flag);
    match flag {
        //标记该连接为:服务器端往客户端发送指令的连接
        head_flag::CLIENT_TO_SERVER_MAIN_CONNECTION => validate_session(tcp_stream, addr).await?,

        //创建客户端Socket连接池
        head_flag::REQUEST_TCP_POOL => tcp_pool::add(tcp_stream).await?,

        _ => {
            println!("未知标记:{}", flag);
        }
    }
    Ok(())
}

// 验证客户端会话
// 登录握手(双方都要证明自己持有秘钥,秘钥本身不在网络上传输):
//   C → S  key_id(16) nonce_c(16)
//   S → C  UNKNOW_KEY | DISABLED_KEY | CONNECT_SUCCESS nonce_s(16) server_proof(32)
//   C → S  client_proof(32)
//   之后主连接两个方向全部加密
async fn validate_session(mut tcp_stream: TcpStream, addr: SocketAddr) -> Result<(), NpsError> {
    //读取客户端标识及随机数(设置超时,避免恶意连接)
    let mut key_id: crypto::KeyId = [0u8; crypto::KEY_ID_LEN];
    let mut nonce_c: crypto::Nonce = [0u8; crypto::NONCE_LEN];
    timeout(HANDSHAKE_TIMEOUT, async {
        tcp_stream.read_exact(&mut key_id).await?;
        tcp_stream.read_exact(&mut nonce_c).await?;
        Ok::<_, std::io::Error>(())
    })
    .await??;

    //通过客户端标识找到客户端(客户端数量不多,并且登录不频繁,直接全部读出来比对)
    let client = client_dao::select_all(&mut lib_db::get_context())
        .await?
        .into_iter()
        .find(|it| crypto::key_id(&it.key) == key_id);
    let Some(client) = client else {
        tcp_stream.write_u8(head_flag::UNKNOW_KEY).await?;
        tcp_stream.shutdown().await?;
        return Ok(());
    };
    if !client.is_enabled {
        tcp_stream.write_u8(head_flag::DISABLED_KEY).await?;
        tcp_stream.shutdown().await?;
        return Ok(());
    }

    //向客户端证明服务端持有秘钥
    let nonce_s = crypto::random_nonce();
    let server_proof = crypto::server_proof(&client.key, &key_id, &nonce_c, &nonce_s);
    let mut reply = Vec::with_capacity(1 + crypto::NONCE_LEN + crypto::TAG_LEN);
    reply.push(head_flag::CONNECT_SUCCESS);
    reply.extend_from_slice(&nonce_s);
    reply.extend_from_slice(&server_proof);
    tcp_stream.write_all(&reply).await?;

    //校验客户端的证明
    let mut client_proof: crypto::Tag = [0u8; crypto::TAG_LEN];
    timeout(HANDSHAKE_TIMEOUT, tcp_stream.read_exact(&mut client_proof)).await??;
    if !crypto::verify_client_proof(&client.key, &key_id, &nonce_c, &nonce_s, &client_proof) {
        tcp_stream.shutdown().await?;
        return Err(NpsError::AuthError);
    }

    //从这里开始,主连接全部加密
    let master = crypto::derive_master(&client.key, &nonce_c, &nonce_s);
    let cipher = crypto::main_cipher(&master);
    let (reader, writer) = tokio::io::split(tcp_stream);
    let mut reader = CipherReader::new(reader, cipher.c2s);
    let writer = CipherWriter::new(writer, cipher.s2c);

    //得到客户端版本号、实例ID及设备信息
    let (client_version, instance_id, device) = timeout(HANDSHAKE_TIMEOUT, async {
        let len = reader.read_u8().await?;
        let mut version = vec![0u8; len as usize];
        reader.read_exact(&mut version).await?;
        let mut instance_id = [0u8; crypto::INSTANCE_ID_LEN];
        reader.read_exact(&mut instance_id).await?;
        let len = reader.read_u8().await?;
        let mut device = vec![0u8; len as usize];
        reader.read_exact(&mut device).await?;
        Ok::<_, std::io::Error>((version, instance_id, device))
    })
    .await??;
    let login = nps_session::LoginInfo {
        ip: addr.ip().to_string(),
        version: sanitize(&client_version, 10),
        device: sanitize(&device, 64),
        instance_id,
    };
    nps_session::hold_on(client, master, login, reader, writer).await
}

/// 过滤客户端上报的文字信息(版本号、设备信息)
/// 这些信息会直接显示在后台页面上,必须去掉HTML特殊字符及控制字符,防止注入脚本
/// - max_chars 最多保留的字符数
fn sanitize(data: &[u8], max_chars: usize) -> String {
    String::from_utf8_lossy(data)
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | '&' | '"' | '\'' | '`'))
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::sanitize;

    #[test]
    fn sanitize_client_text() {
        assert_eq!(sanitize("iPhone16,1 / iOS 18.2".as_bytes(), 64), "iPhone16,1 / iOS 18.2");
        assert_eq!(sanitize("<img src=x onerror=alert(1)>".as_bytes(), 64), "img src=x onerror=alert(1)");
        assert_eq!(sanitize("a\nb\u{0}c'\"`&".as_bytes(), 64), "abc");
        assert_eq!(sanitize("家里的NAS".as_bytes(), 3), "家里的");
        assert_eq!(sanitize(&[0xff, b'a'], 64), "\u{fffd}a");
    }
}
