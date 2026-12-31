use crate::dao::forward_dao;
use crate::dao::forward_dao::Forward;
use crate::udp_relay::{RelayTarget, UdpRelay};
use crate::{application, forward};
use lib_np_common::data_io_len::{AtomicDataIOLen, DataIOLen};
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use tokio::net::UdpSocket;
use tokio::{select, sync::Notify};

/// 开始监听某个UDP端口转发
/// 关闭时和TCP端口转发一样,使用tcp_accept::shutdown
pub fn accept_forward(forward: Forward) {
    tokio::spawn(async move {
        let forward_id = forward.id;
        spawn_start(forward).await;

        //监听结束后,移除端口转发监听信息
        forward::FORWARD_LIVE_MAP.lock().await.remove(&forward_id);
    });
}

async fn spawn_start(forward: Forward) {
    //关闭端口转发正在通信的连接
    super::tcp_accept::shutdown(forward.id).await;
    let data_len = AtomicDataIOLen::from(forward.in_len, forward.out_len);
    let closer = Arc::new(Notify::new());
    let bridge_count = Arc::new(AtomicUsize::new(0));

    //保存关闭通知器
    forward::FORWARD_LIVE_MAP.lock().await.insert(
        forward.id,
        forward::ForwardLive {
            mode: forward.mode,
            target_port: full_target_addr(&forward.target_port),
            closer: closer.clone(),
            data_len: data_len.clone(),
            start_len: DataIOLen::from(forward.in_len, forward.out_len),
            bridge_count: bridge_count.clone(),
        },
    );

    //UDP协议里没有域名,UDP端口转发必须监听端口
    let Some(server_port) = forward.server_port else {
        let _ = forward_dao::set_error(&mut lib_db::get_context(), forward.id, "UDP端口转发必须填写服务端端口".to_string()).await;
        return;
    };
    let socket = match UdpSocket::bind(format!("0.0.0.0:{}", server_port)).await {
        Ok(it) => it,
        Err(e) => {
            let _ = forward_dao::set_error(&mut lib_db::get_context(), forward.id, format!("监听端口失败:{:?}", e)).await;
            return;
        }
    };

    //清除错误消息
    let _ = forward_dao::clear_error(&mut lib_db::get_context(), forward.id).await;
    let relay = UdpRelay::new(
        socket,
        RelayTarget::Forward {
            forward_id: forward.id,
            target: full_target_addr(&forward.target_port),
        },
        data_len,
        bridge_count,
    );
    select! {
        // 接收到关闭通知
        _ = closer.notified() => {}

        // 接收到全局关闭通知
        _ = application::SHUTDOWN_NOTIFY.notified() => {}
        result = relay.run() => {
            if let Err(e) = result {
                println!("监听UDP端口转发发生了错误:{:?}", e);
            }
        }
    }

    //关闭所有会话,等待监听端口释放,否则下次监听同一端口可能失败
    relay.close_and_wait().await;
}

/// 目标端口格式: 80 或 127.0.0.1:80,没有包含ip地址时默认是本地地址
pub fn full_target_addr(target: &str) -> String {
    if target.contains(':') {
        target.to_string()
    } else {
        format!("127.0.0.1:{}", target)
    }
}
