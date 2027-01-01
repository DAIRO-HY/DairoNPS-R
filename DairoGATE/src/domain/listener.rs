//! 域名解析的端口监听
//! 按端口号管理: 只要还有启用的域名在用这个端口就一直监听,最后一个域名不再使用时自动关闭

use crate::application;
use crate::domain::{proxy, DomainTable, DOMAIN_TABLE};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::select;
use tokio::sync::{Mutex, Notify};
use tokio_rustls::TlsAcceptor;

/// TLS握手超时时间
const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// 端口的协议
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proto {
    Http,
    Https,
}

/// 正在监听的端口
struct PortListener {
    proto: Proto,

    /// 关闭监听的通知
    closer: Arc<Notify>,
}

/// 正在监听的端口
static LISTENERS: LazyLock<Mutex<HashMap<u16, PortListener>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// 监听失败的端口 -> 错误信息(域名列表里显示)
pub static PORT_ERRORS: LazyLock<std::sync::Mutex<HashMap<u16, String>>> =
    LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

/// 获取端口的监听错误
pub fn port_error(port: u16) -> Option<String> {
    PORT_ERRORS.lock().unwrap().get(&port).cloned()
}

/// 是否所有端口监听都已经关闭(重启时等待端口释放)
pub async fn is_all_closed() -> bool {
    LISTENERS.lock().await.is_empty()
}

/// 按域名配置开启/关闭端口监听
pub async fn sync(table: &DomainTable) {
    //需要监听的端口(保存时已经检查过同一个端口只能用于一种协议,这里以先出现的为准)
    let mut desired: HashMap<u16, Proto> = HashMap::new();
    for entry in table.by_domain.values() {
        if let Some(port) = entry.http_port {
            desired.entry(port).or_insert(Proto::Http);
        }
        if let Some(port) = entry.https_port {
            desired.entry(port).or_insert(Proto::Https);
        }
    }

    //关闭不再需要的端口(或者协议变了的端口)
    let to_close: Vec<u16> = {
        let listeners = LISTENERS.lock().await;
        listeners
            .iter()
            .filter(|(port, it)| desired.get(port) != Some(&it.proto))
            .map(|(port, _)| *port)
            .collect()
    };
    for port in to_close {
        close_and_wait(port).await;
    }

    //不再使用的端口,清除错误信息
    PORT_ERRORS.lock().unwrap().retain(|port, _| desired.contains_key(port));

    //开启还没有监听的端口
    let mut listeners = LISTENERS.lock().await;
    for (port, proto) in desired {
        if listeners.contains_key(&port) {
            continue;
        }
        let closer = Arc::new(Notify::new());
        listeners.insert(port, PortListener { proto, closer: closer.clone() });
        tokio::spawn(async move {
            run(port, proto, closer).await;

            //监听结束后移除监听信息
            LISTENERS.lock().await.remove(&port);
        });
    }
}

/// 关闭端口监听,并等待端口释放,否则马上重新监听同一个端口可能失败
async fn close_and_wait(port: u16) {
    loop {
        if let Some(it) = LISTENERS.lock().await.get(&port) {
            it.closer.notify_waiters();
        } else {
            return;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

/// 监听端口
async fn run(port: u16, proto: Proto, closer: Arc<Notify>) {
    let listener = match TcpListener::bind(format!("0.0.0.0:{}", port)).await {
        Ok(it) => it,
        Err(e) => {
            let msg = if e.kind() == std::io::ErrorKind::AddrInUse {
                format!("监听{}端口失败:端口已被其他程序(例如nginx)占用", port)
            } else if e.kind() == std::io::ErrorKind::PermissionDenied {
                format!("监听{}端口失败:没有权限,Linux下非root用户不能监听1024以下的端口", port)
            } else {
                format!("监听{}端口失败:{}", port, e)
            };
            println!("{}", msg);
            PORT_ERRORS.lock().unwrap().insert(port, msg);
            return;
        }
    };
    PORT_ERRORS.lock().unwrap().remove(&port);
    let tls_acceptor = (proto == Proto::Https).then(|| tls_acceptor(port));
    loop {
        select! {
            _ = closer.notified() => break,
            _ = application::SHUTDOWN_NOTIFY.notified() => break,
            accepted = listener.accept() => {
                let (tcp, peer) = match accepted {
                    Ok(it) => it,
                    Err(e) => {
                        //文件句柄用完等情况,稍等一下再继续,避免空转
                        println!("域名解析端口{}接收连接失败:{:?}", port, e);
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                };
                let _ = tcp.set_nodelay(true);
                match &tls_acceptor {
                    None => {
                        tokio::spawn(proxy::serve(tcp, proxy::ConnInfo { peer, port, is_https: false, sni: None }, None));
                    }
                    Some(acceptor) => {
                        let acceptor = acceptor.clone();
                        tokio::spawn(async move {
                            let Ok(Ok(tls)) = tokio::time::timeout(TLS_HANDSHAKE_TIMEOUT, acceptor.accept(tcp)).await else {
                                return;
                            };
                            let Some(sni) = tls.get_ref().1.server_name().map(str::to_ascii_lowercase) else {
                                return;
                            };

                            //握手时已经按SNI选好了证书,这里取同一条配置
                            let entry = DOMAIN_TABLE.load().by_domain.get(&sni).cloned();
                            let Some(entry) = entry.filter(|it| it.https_port == Some(port)) else {
                                return;
                            };
                            proxy::serve(tls, proxy::ConnInfo { peer, port, is_https: true, sni: Some(sni) }, Some(entry)).await;
                        });
                    }
                }
            }
        }
    }
}

/// 生成HTTPS端口的TLS配置
fn tls_acceptor(port: u16) -> TlsAcceptor {
    //rustls建议改用aws-lc(支持抗量子密钥交换),但aws-lc交叉编译musl/windows时需要cmake等工具,这里继续使用ring
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("TLS协议版本配置错误")
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(SniResolver { port }));

    //只支持HTTP/1.1
    config.alpn_protocols = vec![b"http/1.1".to_vec()];

    //会话复用: 浏览器断开后再连时可以跳过完整握手
    config.session_storage = rustls::server::ServerSessionMemoryCache::new(4096);
    if let Ok(ticketer) = rustls::crypto::ring::Ticketer::new() {
        config.ticketer = ticketer;
    }
    TlsAcceptor::from(Arc::new(config))
}

/// 按握手时的域名(SNI)选择证书,证书从内存里的配置表读取,不访问数据库
#[derive(Debug)]
struct SniResolver {
    port: u16,
}

impl ResolvesServerCert for SniResolver {
    fn resolve(&self, client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        //没有SNI(例如直接用IP访问)或者域名没有配置时,拒绝握手
        let sni = client_hello.server_name()?.to_ascii_lowercase();
        let table = DOMAIN_TABLE.load();
        let entry = table.by_domain.get(&sni)?;
        if entry.https_port != Some(self.port) {
            return None;
        }
        entry.cert.clone()
    }
}
