use crate::dao::npc_tunnel_dao;
use crate::dao::npc_tunnel_dao::NpcTunnel;
use crate::udp_relay::{RelayTarget, UdpRelay};
use crate::{application, nps};
use lib_np_common::data_io_len::{AtomicDataIOLen, DataIOLen};
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use tokio::net::UdpSocket;
use tokio::{select, sync::Notify};

/// 开始监听某个UDP隧道
/// 关闭时和TCP隧道一样,使用tcp_proxy::shutdown_by_npc_tunnel
pub fn ready_npc_tunnel(npc_tunnel: NpcTunnel) {
    tokio::spawn(async move {
        let npc_tunnel_id = npc_tunnel.id;
        spawn_start(npc_tunnel).await;

        //监听结束后,移除隧道监听信息
        nps::NPC_TUNNEL_LIVE_MAP.lock().await.remove(&npc_tunnel_id);
    });
}

async fn spawn_start(npc_tunnel: NpcTunnel) {
    //关闭隧道正在通信的连接
    super::tcp_proxy::shutdown_by_npc_tunnel(npc_tunnel.id).await;
    let data_len = AtomicDataIOLen::from(npc_tunnel.in_len, npc_tunnel.out_len);
    let npc_tunnel_closer = Arc::new(Notify::new());
    let bridge_count = Arc::new(AtomicUsize::new(0));

    //保存关闭通知器
    nps::NPC_TUNNEL_LIVE_MAP.lock().await.insert(
        npc_tunnel.id,
        nps::NpcTunnelLive {
            npc_id: npc_tunnel.npc_id,
            mode: npc_tunnel.mode,
            target_port: npc_tunnel.target_port.clone(),
            data_len: data_len.clone(),
            start_len: DataIOLen::from(npc_tunnel.in_len, npc_tunnel.out_len),
            closer: npc_tunnel_closer.clone(),
            bridge_count: bridge_count.clone(),
        },
    );

    //UDP协议里没有域名,UDP隧道必须监听端口
    let Some(server_port) = npc_tunnel.server_port else {
        let _ = npc_tunnel_dao::set_error(&mut lib_db::get_context(), npc_tunnel.id, "UDP隧道必须填写服务端端口".to_string()).await;
        return;
    };
    let socket = match UdpSocket::bind(format!("0.0.0.0:{}", server_port)).await {
        Ok(it) => it,
        Err(e) => {
            let _ = npc_tunnel_dao::set_error(&mut lib_db::get_context(), npc_tunnel.id, format!("监听端口失败:{:?}", e)).await;
            return;
        }
    };

    //清除错误消息
    let _ = npc_tunnel_dao::clear_error(&mut lib_db::get_context(), npc_tunnel.id).await;
    let relay = UdpRelay::new(
        socket,
        RelayTarget::NpcTunnel {
            npc_tunnel_id: npc_tunnel.id,
            npc_id: npc_tunnel.npc_id,
            target: npc_tunnel.target_port.clone(),
        },
        data_len,
        bridge_count,
    );
    select! {
        // 接收到关闭通知
        _ = npc_tunnel_closer.notified() => {}

        // 接收到全局关闭通知
        _ = application::SHUTDOWN_NOTIFY.notified() => {}
        result = relay.run() => {
            if let Err(e) = result {
                println!("监听UDP隧道发生了错误:{:?}", e);
            }
        }
    }

    //关闭所有会话,等待监听端口释放,否则下次监听同一端口可能失败
    relay.close_and_wait().await;
}
