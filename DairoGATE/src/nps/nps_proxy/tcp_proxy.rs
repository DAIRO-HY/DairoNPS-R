use crate::dao::npc_tunnel_dao;
use crate::dao::npc_tunnel_dao::NpcTunnel;
use crate::nps::nps_bridge::tcp_bridge;
use crate::nps::nps_pool::tcp_pool;
use crate::nps::nps_proxy::udp_proxy;
use crate::nps_error::NpsError;
use crate::{application, nps};
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use tokio::{net::TcpListener, select, sync::Notify};
use lib_np_common::data_io_len::{AtomicDataIOLen, DataIOLen};

// 开始客户端的所有监听
pub async fn ready_npc(npc_id: i64) -> Result<(), NpsError> {
    //开启NPS客户端ID下所有的隧道
    let active_list = npc_tunnel_dao::select_active_by_npc_id(&mut lib_db::get_context(), npc_id).await?;
    for it in active_list {
        match it.mode {
            //TCP隧道
            1 => ready_npc_tunnel(it),

            //UDP隧道
            2 => udp_proxy::ready_npc_tunnel(it),
            _ => {}
        }
    }
    Ok(())
}

// 开始监听某个隧道
pub fn ready_npc_tunnel(npc_tunnel: NpcTunnel){
    tokio::spawn(async move {
        let npc_tunnel_id = npc_tunnel.id;
        spawn_start(npc_tunnel).await;
        
        //监听结束后,移除隧道监听信息
        nps::NPC_TUNNEL_LIVE_MAP.lock().await.remove(&npc_tunnel_id);
    });
}

async fn spawn_start(npc_tunnel: NpcTunnel) {
    
    //关闭隧道正在通信的连接
    shutdown_by_npc_tunnel(npc_tunnel.id).await;
    let npc_id = npc_tunnel.npc_id;
    let npc_tunnel_id = npc_tunnel.id;
    let data_len = AtomicDataIOLen::from(npc_tunnel.in_len, npc_tunnel.out_len);
    let npc_tunnel_closer = Arc::new(Notify::new());
    let bridge_count = Arc::new(AtomicUsize::new(0));

    //保存关闭通知器
    nps::NPC_TUNNEL_LIVE_MAP.lock().await.insert(
        npc_tunnel_id,
        nps::NpcTunnelLive {
            npc_id,
            mode: npc_tunnel.mode,
            target_port: npc_tunnel.target_port.clone(),
            data_len: data_len.clone(),
            start_len: DataIOLen::from(npc_tunnel.in_len, npc_tunnel.out_len),
            closer: npc_tunnel_closer.clone(),
            bridge_count: bridge_count.clone(),
        },
    );

    let _npc_tunnel_closer = npc_tunnel_closer.clone();
    select! {
        // 接收到关闭通知：退出 accept 循环
        _ = _npc_tunnel_closer.notified() => {
            return;
        }
        // 接收到全局关闭通知：退出 accept 循环
        _ = application::SHUTDOWN_NOTIFY.notified() => {
            return;
        }
        result = start(npc_tunnel,npc_tunnel_closer,data_len,bridge_count) => {
            if let Err(e) = result {
                println!("监听隧道发生了错误:{:?}", e);
            }
        }
    }
}

/**
 * 等待代理客户端连接
 */
async fn start(
    npc_tunnel: NpcTunnel,
    npc_tunnel_closer: Arc<Notify>,
    data_len: AtomicDataIOLen,
    bridge_count: Arc<AtomicUsize>,
) -> Result<(), NpsError> {
    let Some(server_port) = npc_tunnel.server_port else {
        //没有填写服务端端口,这条隧道只通过域名访问,不监听端口
        //这里一直等待,直到隧道被关闭(域名访问时需要用到隧道监听信息里的流量统计和关闭通知)
        npc_tunnel_dao::clear_error(&mut lib_db::get_context(), npc_tunnel.id).await?;
        std::future::pending::<()>().await;
        return Ok(());
    };
    let tcp_listener = match TcpListener::bind(format!("0.0.0.0:{}", server_port)).await {
        Ok(v) => v,
        Err(e) => {
            npc_tunnel_dao::set_error(&mut lib_db::get_context(), npc_tunnel.id, format!("监听端口失败:{:?}", e)).await?;
            // return Err(NpsError::IoError(e));
            return Ok(());
        }
    };

    //清除错误消息
    npc_tunnel_dao::clear_error(&mut lib_db::get_context(), npc_tunnel.id).await?;
    loop {
        let (mut proxy_tcp, addr) = tcp_listener.accept().await?;

        //关闭Nagle算法,小数据包立即发送,否则交互频繁的应用(SSH、数据库等)可能被延迟确认卡住几十毫秒
        let _ = proxy_tcp.set_nodelay(true);

        //从连接池里取出一个连接
        let Some(client_pool) = tcp_pool::get_and_add_pool(npc_tunnel.npc_id).await else {
            continue;
        };
        tcp_bridge::ready(
            tcp_bridge::TcpBridgeParam {
                ip: addr.ip().to_string(),
                npc_tunnel_id: npc_tunnel.id,
                target_port: npc_tunnel.target_port.clone(),
                proxy_tcp,
                client_pool,
                data_len: data_len.clone(),
            },
            bridge_count.clone(),
            npc_tunnel_closer.clone(),
        )
        .await;
    }
}

// 关闭监听
// - npcTunnelId 隧道id
pub async fn shutdown_by_npc_tunnel(npc_tunnel_id: i64) {
    loop {
        //等待隧道代理监听停止,否则可能导致下次监听同一端口失败
        if let Some(npc_tunnel_live) = nps::NPC_TUNNEL_LIVE_MAP.lock().await.get(&npc_tunnel_id) {
            let _ = npc_tunnel_live.closer.notify_waiters();
            tokio::time::sleep(tokio::time::Duration::from_millis(1)).await;
        } else {
            return;
        }
    }
}
