use crate::dao::channel_dao;
use crate::dao::channel_dao::Channel;
use crate::udp_relay::{RelayTarget, UdpRelay};
use crate::{application, nps};
use lib_np_common::data_io_len::{AtomicDataIOLen, DataIOLen};
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use tokio::net::UdpSocket;
use tokio::{select, sync::Notify};

/// 开始监听某个UDP隧道
/// 关闭时和TCP隧道一样,使用tcp_proxy::shutdown_by_channel
pub fn ready_channel(channel: Channel) {
    tokio::spawn(async move {
        let channel_id = channel.id;
        spawn_start(channel).await;

        //监听结束后,移除隧道监听信息
        nps::CHANNEL_LIVE_MAP.lock().await.remove(&channel_id);
    });
}

async fn spawn_start(channel: Channel) {
    //关闭隧道正在通信的连接
    super::tcp_proxy::shutdown_by_channel(channel.id).await;
    let data_len = AtomicDataIOLen::from(channel.in_len, channel.out_len);
    let channel_closer = Arc::new(Notify::new());
    let bridge_count = Arc::new(AtomicUsize::new(0));

    //保存关闭通知器
    nps::CHANNEL_LIVE_MAP.lock().await.insert(
        channel.id,
        nps::ChannelLive {
            client_id: channel.client_id,
            mode: channel.mode,
            target_port: channel.target_port.clone(),
            data_len: data_len.clone(),
            start_len: DataIOLen::from(channel.in_len, channel.out_len),
            closer: channel_closer.clone(),
            bridge_count: bridge_count.clone(),
        },
    );

    //UDP协议里没有域名,UDP隧道必须监听端口
    let Some(server_port) = channel.server_port else {
        let _ = channel_dao::set_error(&mut lib_db::get_context(), channel.id, "UDP隧道必须填写服务端端口".to_string()).await;
        return;
    };
    let socket = match UdpSocket::bind(format!("0.0.0.0:{}", server_port)).await {
        Ok(it) => it,
        Err(e) => {
            let _ = channel_dao::set_error(&mut lib_db::get_context(), channel.id, format!("监听端口失败:{:?}", e)).await;
            return;
        }
    };

    //清除错误消息
    let _ = channel_dao::clear_error(&mut lib_db::get_context(), channel.id).await;
    let relay = UdpRelay::new(
        socket,
        RelayTarget::Channel {
            channel_id: channel.id,
            client_id: channel.client_id,
            target: channel.target_port.clone(),
        },
        data_len,
        bridge_count,
    );
    select! {
        // 接收到关闭通知
        _ = channel_closer.notified() => {}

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
