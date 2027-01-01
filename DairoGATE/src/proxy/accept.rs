use crate::dao::proxy_dao;
use crate::dao::proxy_dao::Proxy;
use crate::nps_error::NpsError;
use crate::proxy::handler::{self, ConnShared};
use crate::proxy::{ProxyConfig, ProxyLive, PROXY_LIVE_MAP};
use crate::application;
use lib_np_common::data_io_len::{AtomicDataIOLen, DataIOLen};
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::select;
use tokio::sync::Notify;

/// 开启所有启用的正向代理
pub async fn ready() -> Result<(), NpsError> {
    let list = proxy_dao::select_enabled(&mut lib_db::get_context()).await?;
    for it in list {
        accept_proxy(it);
    }
    Ok(())
}

/// 开始监听一个正向代理
pub fn accept_proxy(proxy: Proxy) {
    tokio::spawn(async move {
        let proxy_id = proxy.id;
        spawn_start(proxy).await;

        //监听已经停止,移除监听信息
        PROXY_LIVE_MAP.lock().await.remove(&proxy_id);
    });
}

async fn spawn_start(proxy: Proxy) {
    //关闭正在运行的监听和连接
    shutdown(proxy.id).await;

    let data_len = AtomicDataIOLen::from(proxy.in_len, proxy.out_len);
    let closer = Arc::new(Notify::new());
    let bridge_count = Arc::new(AtomicUsize::new(0));
    PROXY_LIVE_MAP.lock().await.insert(
        proxy.id,
        ProxyLive {
            data_len: data_len.clone(),
            start_len: DataIOLen::from(proxy.in_len, proxy.out_len),
            closer: closer.clone(),
            bridge_count: bridge_count.clone(),
        },
    );
    let _closer = closer.clone();
    select! {
        _ = _closer.notified() => {}
        _ = application::SHUTDOWN_NOTIFY.notified() => {}
        result = start(proxy, closer, data_len, bridge_count) => {
            if let Err(e) = result {
                println!("正向代理监听发生了错误:{:?}", e);
            }
        }
    }
}

/// 等待使用者连接
async fn start(
    proxy: Proxy,
    closer: Arc<Notify>,
    data_len: AtomicDataIOLen,
    bridge_count: Arc<AtomicUsize>,
) -> Result<(), NpsError> {
    let config = match ProxyConfig::from(&proxy) {
        Ok(it) => Arc::new(it),
        Err(msg) => {
            proxy_dao::set_error(&mut lib_db::get_context(), proxy.id, msg).await?;
            return Ok(());
        }
    };
    let listener = match TcpListener::bind(format!("0.0.0.0:{}", proxy.server_port)).await {
        Ok(it) => it,
        Err(e) => {
            proxy_dao::set_error(&mut lib_db::get_context(), proxy.id, format!("监听端口失败:{:?}", e)).await?;
            return Ok(());
        }
    };
    proxy_dao::clear_error(&mut lib_db::get_context(), proxy.id).await?;
    let shared = Arc::new(ConnShared {
        config,
        data_len,
        bridge_count,
        closer,
    });
    loop {
        let (tcp, peer) = listener.accept().await?;
        let _ = tcp.set_nodelay(true);
        let shared = shared.clone();
        tokio::spawn(async move {
            handler::serve(tcp, peer, shared).await;
        });
    }
}

/// 关闭正向代理的监听,并等待监听停止(否则马上重新监听同一个端口可能失败)
pub async fn shutdown(proxy_id: i64) {
    loop {
        if let Some(live) = PROXY_LIVE_MAP.lock().await.get(&proxy_id) {
            live.closer.notify_waiters();
        } else {
            return;
        }
        tokio::time::sleep(tokio::time::Duration::from_millis(1)).await;
    }
}
