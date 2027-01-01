//! 处理正向代理的一条连接
//!
//! - 认证: Proxy-Authorization: Basic,没有带认证信息时返回407让浏览器弹出输入框
//! - CONNECT(HTTPS、WSS等): 连接目标后回复200,之后两边直接转发数据
//! - 完整网址的请求(HTTP): 去掉Proxy-*请求头,网址改成路径后转发给目标;同一条连接后面的请求访问同一个目标时复用到目标的连接
//! - 日志: 一条到目标的连接记一条,连接结束时记录流量和持续时间;被拒绝的请求立即记录

use crate::application;
use crate::domain::upstream::{Counter, CountingStream, UpstreamStream};
use crate::nps::nps_bridge::tcp_bridge;
use crate::nps::nps_pool::tcp_pool::{self, TCPPool};
use crate::proxy::acl::normalize_host;
use crate::proxy::log::{self, LogEntry, LogFinish};
use crate::proxy::{ProxyBridging, ProxyConfig, PROXY_BRIDGING_MAP};
use base64::Engine;
use bytes::Bytes;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Empty, Full};
use hyper::body::Incoming;
use hyper::client::conn::http1::SendRequest;
use hyper::header::{HeaderValue, HOST};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode, Uri};
use hyper_util::rt::{TokioIo, TokioTimer};
use lib_np_common::crypto::CipherStream;
use lib_np_common::data_io_len::AtomicDataIOLen;
use lib_np_common::time_util;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio::select;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

type Body = BoxBody<Bytes, hyper::Error>;

/// 请求头必须在这个时间内发送完,防止慢速攻击占用连接
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// 解析域名和连接目标的超时时间
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// 发给客户端的连接指令里用一个字节表示目标地址的长度
const MAX_TARGET_LEN: usize = 255;

/// 认证失败时浏览器弹框里显示的名称
const REALM: &str = "DairoGATE";

/// 同一个正向代理的所有连接共用的信息
pub struct ConnShared {
    pub config: Arc<ProxyConfig>,

    /// 正向代理的流量统计
    pub data_len: AtomicDataIOLen,

    /// 正向代理当前到目标的连接数
    pub bridge_count: Arc<AtomicUsize>,

    /// 正向代理被关闭时的通知
    pub closer: Arc<Notify>,
}

/// 一条使用者的连接
struct Conn {
    peer: SocketAddr,
    shared: Arc<ConnShared>,

    /// HTTP请求时到目标的连接,同一个目标的请求复用
    http_upstream: tokio::sync::Mutex<Option<HttpUpstream>>,

    /// CONNECT之后的数据转发任务
    tunnel_task: std::sync::Mutex<Option<JoinHandle<()>>>,
}

/// HTTP请求时到目标的连接
struct HttpUpstream {
    /// 目标(域名:端口)
    key: String,
    sender: SendRequest<Body>,
}

/// 请求要访问的目标
struct Target {
    /// 规范化后的域名或IP(小写,IPv6没有中括号)
    host: String,
    port: u16,
}

impl Target {
    /// 连接用的地址,IPv6要加中括号
    fn addr(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

/// 这条请求的基本信息,写日志用
struct ReqInfo {
    start_at: u64,
    username: Option<String>,
    method: String,
    target: Target,
}

/// 处理一条使用者的连接
pub async fn serve(tcp: TcpStream, peer: SocketAddr, shared: Arc<ConnShared>) {
    let conn = Arc::new(Conn {
        peer,
        shared,
        http_upstream: tokio::sync::Mutex::new(None),
        tunnel_task: std::sync::Mutex::new(None),
    });
    let service_conn = conn.clone();
    let service = service_fn(move |req| {
        let conn = service_conn.clone();
        async move { Ok::<_, Infallible>(handle(&conn, req).await) }
    });
    let http = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_READ_TIMEOUT)
        .serve_connection(TokioIo::new(tcp), service)
        .with_upgrades();
    let closer = conn.shared.closer.clone();
    let closed = select! {
        _ = http => false,
        _ = closer.notified() => true,
        _ = application::SHUTDOWN_NOTIFY.notified() => true,
    };

    //CONNECT之后HTTP连接已经结束,继续等待数据转发结束
    let task = conn.tunnel_task.lock().unwrap().take();
    if let Some(mut task) = task {
        if closed {
            task.abort();
        } else {
            select! {
                _ = &mut task => {}
                _ = closer.notified() => task.abort(),
                _ = application::SHUTDOWN_NOTIFY.notified() => task.abort(),
            }
        }
    }
    conn.http_upstream.lock().await.take();
}

/// 处理一个请求
async fn handle(conn: &Arc<Conn>, req: Request<Incoming>) -> Response<Body> {
    let start_at = time_util::current_millis();
    let config = &conn.shared.config;

    //解析目标,不是代理请求时(例如直接在浏览器里打开代理端口)给出提示
    let Some(target) = parse_target(&req) else {
        return page(
            StatusCode::BAD_REQUEST,
            "这是一个HTTP代理端口，不能直接访问。请在浏览器或系统的代理设置里填写这个地址和端口。",
        );
    };
    let mut info = ReqInfo {
        start_at,
        username: None,
        method: req.method().as_str().to_string(),
        target,
    };

    //认证
    if let Some((username, password)) = &config.auth {
        match parse_basic_auth(&req) {
            None => return auth_required(),
            Some((user, pass)) => {
                if !secure_eq(user.as_bytes(), username.as_bytes()) || !secure_eq(pass.as_bytes(), password.as_bytes()) {
                    info.username = Some(user);
                    write_log(conn, &info, log::RESULT_AUTH_FAILED, Some("用户名或密码错误".to_string()));
                    return auth_required();
                }
                info.username = Some(user);
            }
        }
    }

    //黑白名单
    if !config.acl.allow(&info.target.host) {
        write_log(conn, &info, log::RESULT_ACL_DENIED, None);
        return page(StatusCode::FORBIDDEN, &format!("代理不允许访问 {}。", info.target.host));
    }
    if req.method() == Method::CONNECT {
        handle_connect(conn, req, info).await
    } else {
        handle_http(conn, req, info).await
    }
}

/// CONNECT: 连接目标后回复200,之后两边直接转发数据
async fn handle_connect(conn: &Arc<Conn>, mut req: Request<Incoming>, info: ReqInfo) -> Response<Body> {
    let stream = match connect(conn, &info.target).await {
        Ok(it) => it,
        Err((result, msg)) => {
            write_log(conn, &info, result, Some(msg.clone()));
            return error_page(result, &msg);
        }
    };
    let session = Session::new(conn, info);
    let mut upstream = CountingStream::new(stream, session.counter.clone());
    let on_upgrade = hyper::upgrade::on(&mut req);
    let closer = session.closer.clone();
    let task = tokio::spawn(async move {
        //连接结束时(session被释放)写日志、移除桥接信息
        let _session = session;
        let Ok(upgraded) = on_upgrade.await else {
            return;
        };
        let mut client = TokioIo::new(upgraded);
        select! {
            _ = tokio::io::copy_bidirectional(&mut client, &mut upstream) => {}
            _ = closer.notified() => {}
        }
    });
    *conn.tunnel_task.lock().unwrap() = Some(task);
    Response::new(empty())
}

/// 完整网址的请求: 改写后转发给目标
async fn handle_http(conn: &Arc<Conn>, req: Request<Incoming>, info: ReqInfo) -> Response<Body> {
    let (mut parts, body) = req.into_parts();

    //网址改成路径,去掉代理专用的请求头
    let path = parts.uri.path_and_query().map(|it| it.as_str()).unwrap_or("/");
    parts.uri = path.parse::<Uri>().unwrap_or_else(|_| Uri::from_static("/"));
    parts.headers.remove("proxy-authorization");
    parts.headers.remove("proxy-connection");
    if !parts.headers.contains_key(HOST) {
        let host = if info.target.port == 80 { info.target.host.clone() } else { info.target.addr() };
        if let Ok(value) = HeaderValue::from_str(&host) {
            parts.headers.insert(HOST, value);
        }
    }
    parts.version = hyper::Version::HTTP_11;
    let req = Request::from_parts(parts, body.boxed());

    let key = info.target.addr();
    let mut lock = conn.http_upstream.lock().await;

    //访问同一个目标时复用连接
    let reuse = match lock.as_mut() {
        Some(up) if up.key == key && !up.sender.is_closed() => up.sender.ready().await.is_ok(),
        _ => false,
    };
    if !reuse {
        lock.take();
        let stream = match connect(conn, &info.target).await {
            Ok(it) => it,
            Err((result, msg)) => {
                write_log(conn, &info, result, Some(msg.clone()));
                return error_page(result, &msg);
            }
        };
        let mut session = Session::new(conn, info);
        let upstream = CountingStream::new(stream, session.counter.clone());
        let (sender, connection) = match hyper::client::conn::http1::Builder::new()
            .handshake(TokioIo::new(upstream))
            .await
        {
            Ok(it) => it,
            Err(e) => {
                let msg = format!("连接目标失败:{}", e);
                session.fail(log::RESULT_CONNECT_FAILED, msg.clone());
                return page(StatusCode::BAD_GATEWAY, &msg);
            }
        };
        let closer = session.closer.clone();
        tokio::spawn(async move {
            //到目标的连接结束时(session被释放)写日志、移除桥接信息
            let _session = session;
            select! {
                _ = connection => {}
                _ = closer.notified() => {}
            }
        });
        *lock = Some(HttpUpstream { key, sender });
    }
    let up = lock.as_mut().unwrap();
    match up.sender.send_request(req).await {
        Ok(resp) => resp.map(|it| it.boxed()),
        Err(e) => {
            lock.take();
            page(StatusCode::BAD_GATEWAY, &format!("目标没有正常响应:{}", e))
        }
    }
}

/// 从请求里解析目标,不是代理请求时返回None
fn parse_target(req: &Request<Incoming>) -> Option<Target> {
    let uri = req.uri();
    if req.method() == Method::CONNECT {
        let authority = uri.authority()?;
        let host = normalize_host(authority.host());
        if host.is_empty() {
            return None;
        }
        return Some(Target { host, port: authority.port_u16().unwrap_or(443) });
    }

    //普通代理请求的网址是完整的(http://域名/路径),不支持其他协议
    if uri.scheme_str() != Some("http") {
        return None;
    }
    let host = normalize_host(uri.host()?);
    if host.is_empty() {
        return None;
    }
    Some(Target { host, port: uri.port_u16().unwrap_or(80) })
}

/// 解析 Proxy-Authorization: Basic base64(用户名:密码)
fn parse_basic_auth(req: &Request<Incoming>) -> Option<(String, String)> {
    let value = req.headers().get("proxy-authorization")?.to_str().ok()?.trim();
    let (scheme, encoded) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let decoded = base64::engine::general_purpose::STANDARD.decode(encoded.trim()).ok()?;
    let decoded = String::from_utf8(decoded).ok()?;
    let (user, pass) = decoded.split_once(':')?;
    Some((user.to_string(), pass.to_string()))
}

/// 比较时间和内容无关,防止通过响应时间猜出密码
fn secure_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// 连接目标,失败时返回(日志结果,错误信息)
async fn connect(conn: &Conn, target: &Target) -> Result<UpstreamStream, (i64, String)> {
    let config = &conn.shared.config;
    if config.exit_client_id > 0 {
        connect_by_client(config, target).await
    } else {
        connect_direct(config, target).await
    }
}

/// NPS服务器直接连接目标
async fn connect_direct(config: &ProxyConfig, target: &Target) -> Result<UpstreamStream, (i64, String)> {
    let addrs: Vec<SocketAddr> = match tokio::time::timeout(
        CONNECT_TIMEOUT,
        tokio::net::lookup_host((target.host.as_str(), target.port)),
    )
    .await
    {
        Ok(Ok(it)) => it.collect(),
        Ok(Err(e)) => return Err((log::RESULT_CONNECT_FAILED, format!("解析域名失败:{}", e))),
        Err(_) => return Err((log::RESULT_CONNECT_FAILED, "解析域名超时".to_string())),
    };
    if addrs.is_empty() {
        return Err((log::RESULT_CONNECT_FAILED, "解析域名失败:没有找到IP地址".to_string()));
    }

    //检查解析后的IP,防止通过域名绕过(例如把域名解析到127.0.0.1)
    //连接时使用这里检查过的IP,不再重新解析
    if config.deny_private {
        if let Some(ip) = addrs.iter().map(|it| it.ip()).find(is_private_ip) {
            return Err((log::RESULT_PRIVATE_DENIED, format!("禁止访问内网地址{}", ip)));
        }
    }
    let mut last_err = String::new();
    for addr in addrs {
        match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(tcp)) => {
                let _ = tcp.set_nodelay(true);
                return Ok(UpstreamStream::Direct(tcp));
            }
            Ok(Err(e)) => last_err = format!("连接{}失败:{}", addr, e),
            Err(_) => last_err = format!("连接{}超时", addr),
        }
    }
    Err((log::RESULT_CONNECT_FAILED, last_err))
}

/// 经过客户端连接目标(域名由客户端解析)
async fn connect_by_client(config: &ProxyConfig, target: &Target) -> Result<UpstreamStream, (i64, String)> {
    //客户端解析域名,这里只能检查直接填写IP的情况
    if config.deny_private {
        if let Ok(ip) = target.host.parse::<IpAddr>() {
            if is_private_ip(&ip) {
                return Err((log::RESULT_PRIVATE_DENIED, format!("禁止访问内网地址{}", ip)));
            }
        }
    }
    let addr = target.addr();
    if addr.len() > MAX_TARGET_LEN {
        return Err((log::RESULT_CONNECT_FAILED, "目标地址太长".to_string()));
    }
    let Some(TCPPool { tcp: mut client_tcp, keys, .. }) = tcp_pool::get_and_add_pool(config.exit_client_id).await else {
        return Err((log::RESULT_CONNECT_FAILED, "出口客户端不在线，或者等待客户端连接超时".to_string()));
    };
    let mut s2c = keys.cipher.s2c;
    let header = tcp_bridge::connect_header(&mut s2c, &keys.mac_key, &addr);
    if let Err(e) = client_tcp.write_all(&header).await {
        return Err((log::RESULT_CONNECT_FAILED, format!("和客户端通信失败:{}", e)));
    }

    //之后的数据继续使用发送头部的同一个加密器,密钥流位置与客户端保持一致
    Ok(UpstreamStream::Tunnel(CipherStream::new(client_tcp, keys.cipher.c2s, s2c)))
}

/// 是否是内网地址: 本机、局域网、链路本地、运营商NAT、未指定地址等
pub fn is_private_ip(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0xC0) == 64)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_private_ip(&IpAddr::V4(v4));
            }
            let seg = v6.segments();
            v6.is_loopback() || v6.is_unspecified() || (seg[0] & 0xfe00) == 0xfc00 || (seg[0] & 0xffc0) == 0xfe80
        }
    }
}

/// 一条到目标的连接: 登记桥接信息并写入「进行中」的日志,结束时(Drop)更新日志并移除桥接信息
struct Session {
    tag: u64,

    /// 访问日志的id,没有开启日志时为None
    log_id: Option<i64>,

    /// 开始时间(毫秒)
    start_at: u64,
    counter: Counter,
    closer: Arc<Notify>,
    bridge_count: Arc<AtomicUsize>,

    /// 日志里记录的结果
    result: i64,
    error: Option<String>,
}

impl Session {
    fn new(conn: &Conn, info: ReqInfo) -> Self {
        let tag = application::BRIDGE_NEXT_TAG.fetch_add(1, Ordering::Relaxed);
        let ip = conn.peer.ip().to_canonical().to_string();
        let counter = Counter {
            bridge: AtomicDataIOLen::new(),
            target: conn.shared.data_len.clone(),
            last_rw_time: Arc::new(AtomicU64::new(time_util::current_millis())),
        };
        let closer = Arc::new(Notify::new());

        //连接建立时就写入日志,结果为进行中,结束时再更新
        let log_id = if conn.shared.config.log_enabled {
            let id = log::next_id();
            log::push(LogEntry {
                id,
                proxy_id: conn.shared.config.id,
                start_at: info.start_at as i64,
                duration: 0,
                ip: ip.clone(),
                username: info.username.clone(),
                method: info.method.clone(),
                host: info.target.host.clone(),
                port: info.target.port as i64,
                result: log::RESULT_ACTIVE,
                error: None,
                in_len: 0,
                out_len: 0,
            });
            Some(id)
        } else {
            None
        };
        PROXY_BRIDGING_MAP.insert(
            tag,
            ProxyBridging {
                ip,
                proxy_id: conn.shared.config.id,
                target: info.target.addr(),
                data_len: counter.bridge.clone(),
                log_id,
                create_time: time_util::current_millis(),
                last_rw_time: counter.last_rw_time.clone(),
                closer: closer.clone(),
            },
        );
        conn.shared.bridge_count.fetch_add(1, Ordering::Relaxed);
        Self {
            tag,
            log_id,
            start_at: info.start_at,
            counter,
            closer,
            bridge_count: conn.shared.bridge_count.clone(),
            result: log::RESULT_OK,
            error: None,
        }
    }

    /// 标记为失败,日志里记录失败原因
    fn fail(&mut self, result: i64, error: String) {
        self.result = result;
        self.error = Some(error);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        PROXY_BRIDGING_MAP.remove(&self.tag);
        self.bridge_count.fetch_sub(1, Ordering::Relaxed);
        let Some(id) = self.log_id else {
            return;
        };
        let len = self.counter.bridge.load();
        log::finish(LogFinish {
            id,
            duration: time_util::current_millis().saturating_sub(self.start_at) as i64,
            result: self.result,
            error: self.error.take(),
            in_len: len.in_len as i64,
            out_len: len.out_len as i64,
        });
    }
}

/// 记录一条失败或被拒绝的请求
fn write_log(conn: &Conn, info: &ReqInfo, result: i64, error: Option<String>) {
    if !conn.shared.config.log_enabled {
        return;
    }
    log::push(LogEntry {
        id: log::next_id(),
        proxy_id: conn.shared.config.id,
        start_at: info.start_at as i64,
        duration: time_util::current_millis().saturating_sub(info.start_at) as i64,
        ip: conn.peer.ip().to_canonical().to_string(),
        username: info.username.clone(),
        method: info.method.clone(),
        host: info.target.host.clone(),
        port: info.target.port as i64,
        result,
        error,
        in_len: 0,
        out_len: 0,
    });
}

/// 需要认证: 浏览器收到407后会弹出输入用户名密码的对话框
fn auth_required() -> Response<Body> {
    let mut resp = page(StatusCode::PROXY_AUTHENTICATION_REQUIRED, "需要代理认证，请填写用户名和密码。");
    resp.headers_mut().insert(
        "proxy-authenticate",
        HeaderValue::from_str(&format!("Basic realm=\"{}\", charset=\"UTF-8\"", REALM)).unwrap(),
    );
    resp
}

/// 连接目标失败的提示页
fn error_page(result: i64, msg: &str) -> Response<Body> {
    let status = if result == log::RESULT_PRIVATE_DENIED { StatusCode::FORBIDDEN } else { StatusCode::BAD_GATEWAY };
    page(status, msg)
}

fn empty() -> Body {
    Empty::new().map_err(|never: Infallible| match never {}).boxed()
}

fn full(bytes: Bytes) -> Body {
    Full::new(bytes).map_err(|never: Infallible| match never {}).boxed()
}

/// 提示页
fn page(status: StatusCode, msg: &str) -> Response<Body> {
    let title = format!("{} {}", status.as_u16(), status.canonical_reason().unwrap_or_default());
    let html = format!(
        r#"<!DOCTYPE html><html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{title}</title></head><body style="font-family:sans-serif;text-align:center;padding-top:80px;color:#333"><h1>{title}</h1><p>{msg}</p><hr style="max-width:480px"><p style="color:#999">DairoGATE</p></body></html>"#,
        title = title,
        msg = html_escape(msg)
    );
    let mut resp = Response::new(full(Bytes::from(html)));
    *resp.status_mut() = status;
    resp.headers_mut().insert("content-type", HeaderValue::from_static("text/html; charset=utf-8"));
    resp
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_ip() {
        for ip in ["127.0.0.1", "10.1.2.3", "172.16.0.1", "192.168.1.1", "169.254.1.1", "0.0.0.0", "100.64.0.1", "::1", "fd00::1", "fe80::1", "::ffff:127.0.0.1"] {
            assert!(is_private_ip(&ip.parse().unwrap()), "{}", ip);
        }
        for ip in ["8.8.8.8", "1.1.1.1", "100.128.0.1", "2001:4860:4860::8888"] {
            assert!(!is_private_ip(&ip.parse().unwrap()), "{}", ip);
        }
    }

    #[test]
    fn target_addr() {
        assert_eq!(Target { host: "::1".into(), port: 443 }.addr(), "[::1]:443");
        assert_eq!(Target { host: "a.com".into(), port: 80 }.addr(), "a.com:80");
    }

    #[test]
    fn compare() {
        assert!(secure_eq(b"abc", b"abc"));
        assert!(!secure_eq(b"abc", b"abd"));
        assert!(!secure_eq(b"abc", b"ab"));
    }
}
