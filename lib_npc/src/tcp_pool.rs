use crate::application;
use crate::application::Argument;
use crate::npc_error::NpcError;
use crate::session::Session;
use crate::{tcp_bridge, udp_bridge};
use lib_np_common::crypto::{self, ConnKeys, DuplexCipher, StreamCipher};
use lib_np_common::head_flag;
use lib_np_common::udp_frame::UdpHeader;
use std::io::ErrorKind;
use std::sync::atomic::Ordering;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::select;

// Create 创建TCP连接池
pub(crate) fn create(args: Argument, session: Session, count: u8) {
    for _ in 0..count {
        let args = args.clone();

        //连接池数+1,必须在spawn之前计数,否则关闭服务时可能漏掉还没开始执行的任务
        application::POOL_COUNT.fetch_add(1, Ordering::Relaxed);
        tokio::spawn(async move {
            spawn_start(args, session).await;

            //连接池数-1
            application::POOL_COUNT.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

async fn spawn_start(args: Argument, session: Session) {
    //npc服务端关闭通知
    let closer = &application::NPC_CLOSER;
    select! {
        _ = closer.notified() => {
            // println!("收到关闭通知，准备关闭连接池...");
            return;
        }
        result = start(args, session) => {
            match result {
                Err(NpcError::UnknowFlagError(flag)) => {
                    println!("-->未知的标记:{}", flag);
                }
                Err(NpcError::AuthError) => {
                    println!("-->连接池认证失败");
                }
                Err(NpcError::PoolIsFull) => {
                    // println!("-->服务端连接池已满");
                }
                Err(NpcError::IoError(e)) if e.kind() == ErrorKind::UnexpectedEof => {

                    //正常关闭,不做任何处理
                    // println!("正常关闭,不做任何处理");
                }
                Err(e) => {
                    println!("连接池发生了错误:{:?}", e);
                }
                _ => {}
            }
        }
    }
}

/// 加入连接池握手:
///   C → S  REQUEST_TCP_POOL client_id(8)
///   S → C  POOL_IS_FULL | CONNECT_SUCCESS pool_nonce(16)
///   C → S  pool_proof(32)
///   之后这条连接上的数据全部加密
async fn start(args: Argument, session: Session) -> Result<(), NpcError> {
    //与目标端口建立连接
    let mut nps_tcp = TcpStream::connect(format!("{}:{}", args.host, args.tcp_port)).await?;

    //关闭Nagle算法,小数据包立即发送,否则交互频繁的应用(SSH、数据库等)可能被延迟确认卡住几十毫秒
    let _ = nps_tcp.set_nodelay(true);

    //发送头部标记及客户端id
    let mut hello = Vec::with_capacity(1 + 8);
    hello.push(head_flag::REQUEST_TCP_POOL);
    hello.extend_from_slice(&session.client_id.to_be_bytes());
    nps_tcp.write_all(&hello).await?;

    let flag = nps_tcp.read_u8().await?;
    match flag {
        head_flag::POOL_IS_FULL => return Err(NpcError::PoolIsFull),
        head_flag::CONNECT_SUCCESS => {}
        _ => return Err(NpcError::UnknowFlagError(flag)),
    }

    //证明这条连接属于当前会话
    let mut pool_nonce: crypto::Nonce = [0u8; crypto::NONCE_LEN];
    nps_tcp.read_exact(&mut pool_nonce).await?;
    let proof = crypto::pool_proof(&session.master, session.client_id, &pool_nonce);
    nps_tcp.write_all(&proof).await?;
    let keys = crypto::conn_keys(&session.master, &pool_nonce);

    //等待分配工作
    wait_work(nps_tcp, keys).await
}

/**
 * 等待分配工作
 * 服务端发来的指令格式: 密文(标记 长度 内容) HMAC(密文)
 *   CONNECT_TO_TARGET_SERVER: 内容是目标地址,这条连接用来桥接一个TCP连接
 *   CONNECT_TO_TARGET_UDP:    内容是UdpHeader,这条连接加入某个UDP隧道的连接组
 */
async fn wait_work(mut nps_tcp: TcpStream, keys: ConnKeys) -> Result<(), NpcError> {
    let ConnKeys { cipher, mac_key } = keys;
    let DuplexCipher { mut s2c, c2s } = cipher;

    //先读取标记和长度(保留密文,用来校验HMAC)
    let mut ciphertext = vec![0u8; 2];
    nps_tcp.read_exact(&mut ciphertext).await?;
    let mut prefix = [ciphertext[0], ciphertext[1]];
    s2c.apply_keystream(&mut prefix);
    let [flag, body_len] = prefix;
    if flag != head_flag::CONNECT_TO_TARGET_SERVER && flag != head_flag::CONNECT_TO_TARGET_UDP {
        return Err(NpcError::UnknowFlagError(flag));
    }

    //读取内容密文及HMAC
    ciphertext.resize(2 + body_len as usize, 0);
    nps_tcp.read_exact(&mut ciphertext[2..]).await?;
    let mut tag: crypto::Tag = [0u8; crypto::TAG_LEN];
    nps_tcp.read_exact(&mut tag).await?;

    //先校验,通过之后才解密并连接目标,防止目标地址被篡改
    if !crypto::verify_header_tag(&mac_key, &ciphertext, &tag) {
        return Err(NpcError::AuthError);
    }
    let mut body = ciphertext[2..].to_vec();
    s2c.apply_keystream(&mut body);

    //桥接数据继续使用读取头部的同一个解密器,密钥流位置与服务端保持一致
    let cipher = DuplexCipher { s2c, c2s };
    if flag == head_flag::CONNECT_TO_TARGET_UDP {
        let header = UdpHeader::decode(&body)
            .ok_or_else(|| NpcError::InvalidHeader(String::from_utf8_lossy(&body).into_owned()))?;
        udp_bridge::ready(nps_tcp, cipher, header.group_id, header.session_timeout, full_target_addr(header.target));
        return Ok(());
    }
    let target_addr = String::from_utf8(body)
        .map_err(|it| NpcError::InvalidHeader(String::from_utf8_lossy(it.as_bytes()).into_owned()))?;
    tcp_bridge::ready(tcp_bridge::TCPBridgeParam {
        nps_tcp,
        target_addr: full_target_addr(target_addr),
        cipher,
    });
    Ok(())
}

/// 目标端口格式: 80 或 127.0.0.1:80,没有包含ip地址时默认是本地地址
fn full_target_addr(mut target_addr: String) -> String {
    if !target_addr.contains(":") {
        target_addr.insert_str(0, "127.0.0.1:");
    }
    target_addr
}
