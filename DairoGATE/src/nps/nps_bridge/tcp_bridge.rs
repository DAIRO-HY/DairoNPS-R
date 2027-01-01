use crate::nps::nps_pool::tcp_pool::TCPPool;
use crate::nps::TCPBridging;
use crate::nps_error::NpsError;
use lib_np_common::crypto::{self, Cipher, StreamCipher};
use crate::{application, nps};
use lib_np_common::{head_flag, time_util};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::net::TcpStream;
use tokio::sync::Notify;
use tokio::{io, select, try_join};
use lib_np_common::data_io_len::AtomicDataIOLen;

/// 桥接参数
pub struct TcpBridgeParam {
    pub ip: String,             // 代理客户端ip地址
    pub npc_tunnel_id: i64,        // 隧道ID
    pub target_port: String,    //目标端口
    pub proxy_tcp: TcpStream,   //代码tcp
    pub client_pool: TCPPool,   //从连接池取出的客户端连接(包含这条连接的密钥)
    pub data_len: AtomicDataIOLen, //流量统计
                                // pub closer: Arc<Notify>,                          //关闭监听器
                                // pub bridge_count: Arc<AtomicUsize>,               //统计桥接数
}

/// 准备开始桥接
pub async fn ready(param: TcpBridgeParam, bridge_count: Arc<AtomicUsize>, npc_tunnel_closer: Arc<Notify>) {
    tokio::spawn(async move {
        let bridge_tag = application::BRIDGE_NEXT_TAG.fetch_add(1, Ordering::Relaxed);

        //桥接数+1
        bridge_count.fetch_add(1, Ordering::Relaxed);
        spawn_start(param, npc_tunnel_closer, bridge_tag).await;

        //桥接数-1
        bridge_count.fetch_sub(1, Ordering::Relaxed);

        //桥接结束后,移除桥接信息,这里不能放到start函数中,因为start函数中可能会发生错误导致提前返回，这样就无法移除桥接信息了
        nps::NPC_TUNNEL_BRIDGING_MAP.remove(&bridge_tag);
    });
}

async fn spawn_start(param: TcpBridgeParam, npc_tunnel_closer: Arc<Notify>, bridge_tag: u64) {
    select! {
        _ = npc_tunnel_closer.notified() => {

            //这里无需显示关闭,生命周期结束之后会自动关闭并通知对方我方已经关闭
            // let _ = bridge_half.proxy_writer.shutdown().await;
            // let _ = bridge_half.client_writer.shutdown().await;
            // println!("收到关闭通知，准备关闭桥接通信...");
            return;
        }
        result = start(param, bridge_tag) => {
            if let Err(e) = result {
                println!("桥接通信接发生了错误:{:?}", e);
            }
        }
    }
}

/// 生成让客户端连接目标服务器的指令,格式: 密文(CONNECT_TO_TARGET_SERVER 长度 目标地址) HMAC(密文)
/// - s2c 这条连接的发送加密器,之后的数据继续使用同一个加密器
/// - target 目标端口,格式: 80 或 127.0.0.1:80
pub fn connect_header(s2c: &mut Cipher, mac_key: &[u8; 32], target: &str) -> Vec<u8> {
    let target = target.as_bytes();
    let mut header = Vec::with_capacity(2 + target.len() + crypto::TAG_LEN);
    header.push(head_flag::CONNECT_TO_TARGET_SERVER);
    header.push(target.len() as u8);
    header.extend_from_slice(target);
    s2c.apply_keystream(&mut header);
    let tag = crypto::header_tag(mac_key, &header);
    header.extend_from_slice(&tag);
    header
}

/**
 * 开始桥接传输数据
 */
async fn start(param: TcpBridgeParam, bridge_tag: u64) -> Result<(), NpsError> {
    let TCPPool { tcp: mut client_tcp, keys, .. } = param.client_pool;
    let mut s2c = keys.cipher.s2c;

    let header = connect_header(&mut s2c, &keys.mac_key, &param.target_port);
    client_tcp.write_all(&header).await?;

    //统计当前桥接流量
    let data_len = AtomicDataIOLen::new();
    let bridge_closer = Arc::new(Notify::new());
    let last_rw_time = Arc::new(AtomicU64::new(time_util::current_millis()));

    //保存当前桥接信息，供监控使用
    nps::NPC_TUNNEL_BRIDGING_MAP.insert(
        bridge_tag,
        TCPBridging {
            ip: param.ip.clone(),
            npc_tunnel_id: param.npc_tunnel_id,
            mode: 1,
            data_len: data_len.clone(),
            create_time: time_util::current_millis(),
            last_rw_time: last_rw_time.clone(),
            closer: bridge_closer.clone(),
        },
    );
    let (proxy_reader, proxy_writer) = tokio::io::split(param.proxy_tcp);
    let (client_reader, client_writer) = tokio::io::split(client_tcp);

    //桥接数据继续使用发送头部的同一个加密器,密钥流位置与客户端保持一致
    let p2c = proxy_to_client(
        s2c,
        data_len.clone(),
        param.data_len.clone(),
        proxy_reader,
        client_writer,
        last_rw_time.clone(),
    );
    let c2p = client_to_proxy(
        keys.cipher.c2s,
        data_len,
        param.data_len.clone(),
        client_reader,
        proxy_writer,
        last_rw_time,
    );

    select! {
        _ = bridge_closer.notified() => {
            //这里无需显示关闭,生命周期结束之后会自动关闭并通知对方我方已经关闭
            // let _ = param.proxy_writer.shutdown().await;
            // let _ = param.client_writer.shutdown().await;
            // println!("收到关闭桥接通知，准备关闭桥接通信...");
            Ok(())
        }
        result = async{try_join!(p2c, c2p)} => {
            result?;
            Ok(())
        }
    }
}

async fn proxy_to_client(
    mut cipher: Cipher,
    bridge_data_len: AtomicDataIOLen,
    npc_tunnel_data_len: AtomicDataIOLen,
    mut proxy_reader: ReadHalf<TcpStream>,
    mut client_writer: WriteHalf<TcpStream>,
    last_rw_time: Arc<AtomicU64>,
) -> io::Result<()> {
    let mut buf = [0u8; 1024 * 8];

    loop {
        let n = proxy_reader.read(&mut buf).await?;
        if n == 0 {
            break;
        }

        //记录最后一次读写时间
        last_rw_time.store(time_util::current_millis(), Ordering::Relaxed);
        bridge_data_len.add_in(n);
        npc_tunnel_data_len.add_in(n);

        //加密
        cipher.apply_keystream(&mut buf[..n]);
        client_writer.write_all(&buf[..n]).await?;
    }

    //这里必须关闭客户端的输出流，否则对方无法感知到已经关闭连接了（写失败或者读失败没有必要调用shutdown()，即使调用大概率也是失败的，所以没有意义）
    client_writer.shutdown().await?;
    // println!("-->客户端连接已关闭");
    Ok(())
}

async fn client_to_proxy(
    mut cipher: Cipher,
    bridge_data_len: AtomicDataIOLen,
    npc_tunnel_data_len: AtomicDataIOLen,
    mut client_reader: ReadHalf<TcpStream>,
    mut proxy_writer: WriteHalf<TcpStream>,
    last_rw_time: Arc<AtomicU64>,
) -> io::Result<()> {
    let mut buf = [0u8; 1024 * 8];
    loop {
        let n = client_reader.read(&mut buf).await?;
        if n == 0 {
            break;
        }

        //记录最后一次读写时间
        last_rw_time.store(time_util::current_millis(), Ordering::Relaxed);
        bridge_data_len.add_out(n);
        npc_tunnel_data_len.add_out(n);

        //解密
        cipher.apply_keystream(&mut buf[..n]);
        proxy_writer.write_all(&buf[..n]).await?;
    }
    //这里必须关闭客户端的输出流，否则对方无法感知到已经关闭连接了（写失败或者读失败没有必要调用shutdown()，即使调用大概率也是失败的，所以没有意义）
    proxy_writer.shutdown().await?;
    // println!("-->代理连接已关闭");
    Ok(())
}
