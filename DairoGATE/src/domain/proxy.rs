//! 按HTTP协议转发浏览器的请求
//!
//! - 每个请求都解析一次: 按Host找到域名配置,加上X-Forwarded-*请求头,再应用自定义请求头
//! - 一条浏览器连接对应一条目标连接(第一个请求时连接目标),浏览器连接断开时目标连接也断开
//! - 支持WebSocket: 目标返回101后,两边直接互相转发数据

use crate::domain::header_rule::{self, EvalContext};
use crate::domain::upstream::{self, ConnectError, Counter, TargetLive};
use crate::domain::{health, DomainEntry, TargetRef, DOMAIN_TABLE, TARGET_NPC_TUNNEL};
use crate::{application, forward, nps};
use bytes::Bytes;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Empty, Full};
use hyper::body::{Body as _, Incoming};
use hyper::client::conn::http1::SendRequest;
use hyper::header::{HeaderMap, HeaderName, HeaderValue, CONNECTION, HOST, LOCATION, UPGRADE};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode, Version};
use hyper_util::rt::{TokioIo, TokioTimer};
use lib_np_common::data_io_len::AtomicDataIOLen;
use lib_np_common::time_util;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::select;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

/// 请求头必须在这个时间内发送完,防止慢速攻击占用连接
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// 桥接列表里的模式:域名HTTP访问
pub const BRIDGE_MODE_HTTP: i64 = 3;

/// 桥接列表里的模式:域名HTTPS访问
pub const BRIDGE_MODE_HTTPS: i64 = 4;

type Body = BoxBody<Bytes, hyper::Error>;

/// 浏览器连接的信息
pub struct ConnInfo {
    /// 浏览器地址
    pub peer: SocketAddr,

    /// NPS收到连接的端口
    pub port: u16,
    pub is_https: bool,

    /// HTTPS握手时的域名
    pub sni: Option<String>,
}

/// 一条浏览器连接
struct Conn {
    info: ConnInfo,

    /// HTTPS连接握手时就确定了域名配置
    fixed_entry: Option<Arc<DomainEntry>>,

    /// 已经确定的转发目标(第一个请求时按负载均衡模式选择)
    bound: tokio::sync::Mutex<Option<Bound>>,

    /// 需要关闭这条连接时的通知(域名配置变化、目标被关闭、后台中断桥接)
    kill: Arc<Notify>,

    /// WebSocket等升级后的数据转发任务
    upgrade_task: std::sync::Mutex<Option<JoinHandle<()>>>,
}

/// 已经确定的转发目标,换目标或者连接结束时(Drop)移除桥接信息
struct Bound {
    entry: Arc<DomainEntry>,
    target: TargetLive,
    counter: Counter,

    /// 到目标的HTTP连接,目标断开后在下一个请求时重新连接
    sender: Option<SendRequest<Body>>,

    /// 到目标的连接是不是这次请求才建立的
    /// 复用的连接可能刚好被目标关闭(空闲超时),请求失败时不能当作目标故障
    sender_fresh: bool,

    /// 桥接信息
    _guard: BridgeGuard,

    /// 监听关闭通知的任务
    watcher: JoinHandle<()>,
}

impl Drop for Bound {
    fn drop(&mut self) {
        self.watcher.abort();
    }
}

/// 处理一条浏览器连接
/// - fixed_entry HTTPS连接握手时按SNI确定的域名配置,HTTP连接为None(按每个请求的Host查找)
pub async fn serve<IO>(io: IO, info: ConnInfo, fixed_entry: Option<Arc<DomainEntry>>)
where
    IO: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let conn = Arc::new(Conn {
        info,
        fixed_entry,
        bound: tokio::sync::Mutex::new(None),
        kill: Arc::new(Notify::new()),
        upgrade_task: std::sync::Mutex::new(None),
    });
    let service_conn = conn.clone();
    let service = service_fn(move |req| {
        let conn = service_conn.clone();
        async move { Ok::<_, Infallible>(handle(&conn, req).await) }
    });
    let http = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_READ_TIMEOUT)
        .serve_connection(TokioIo::new(io), service)
        .with_upgrades();
    let kill = conn.kill.clone();
    let killed = select! {
        _ = http => false,
        _ = kill.notified() => true,
    };

    //升级成WebSocket等协议后,HTTP连接已经结束,继续等待数据转发结束
    let upgrade_task = conn.upgrade_task.lock().unwrap().take();
    if let Some(mut task) = upgrade_task {
        if killed {
            task.abort();
        } else {
            select! {
                _ = &mut task => {}
                _ = kill.notified() => task.abort(),
            }
        }
    }

    //关闭到目标的连接,移除桥接信息
    conn.bound.lock().await.take();
}

/// 处理一个请求
async fn handle(conn: &Conn, mut req: Request<Incoming>) -> Response<Body> {
    let info = &conn.info;
    let Some(host) = request_host(&req) else {
        return page(StatusCode::BAD_REQUEST, "请求里缺少Host。");
    };

    //查找域名配置
    let entry = if let Some(entry) = &conn.fixed_entry {
        if host != entry.domain {
            return page(StatusCode::MISDIRECTED_REQUEST, "访问的域名和HTTPS握手时的域名不一致。");
        }
        if entry.closed.load(Ordering::Acquire) {
            return page(StatusCode::SERVICE_UNAVAILABLE, "域名配置已被修改，请刷新页面重试。");
        }
        entry.clone()
    } else {
        let table = DOMAIN_TABLE.load();
        match table.by_domain.get(&host) {
            Some(entry) if entry.http_port == Some(info.port) => entry.clone(),
            _ => return page(StatusCode::NOT_FOUND, "该域名没有配置，或者没有启用。"),
        }
    };

    //HTTP访问时跳转到HTTPS
    if !info.is_https && entry.force_https {
        if let Some(https_port) = entry.https_port {
            return redirect_https(&host, https_port, &req);
        }
    }

    //WebSocket等协议升级
    let is_upgrade = is_upgrade_request(req.headers());
    let client_upgrade = is_upgrade.then(|| hyper::upgrade::on(&mut req));
    let (mut parts, body) = req.into_parts();

    //自定义请求头的值必须在修改请求头之前计算,变量取的是原请求头里的值
    let custom_values = if entry.headers.is_empty() {
        Vec::new()
    } else {
        let ctx = EvalContext {
            remote: info.peer,
            server_port: info.port,
            is_https: info.is_https,
            sni: info.sni.as_deref(),
            host: &host,
            method: &parts.method,
            uri: &parts.uri,
            version: parts.version,
            headers: &parts.headers,
            now: chrono::Local::now(),
            request_id: Default::default(),
        };
        header_rule::eval_rules(&entry.headers, &ctx)
    };
    let x_forwarded_for = header_rule::proxy_add_x_forwarded_for(&parts.headers, info.peer);
    let original_host = parts.headers.get(HOST).cloned();
    remove_hop_headers(&mut parts.headers, is_upgrade);
    set_header(&mut parts.headers, "x-forwarded-for", &x_forwarded_for);
    set_header(&mut parts.headers, "x-real-ip", &info.peer.ip().to_canonical().to_string());
    set_header(&mut parts.headers, "x-forwarded-proto", if info.is_https { "https" } else { "http" });
    if let Some(host) = original_host {
        parts.headers.insert(HeaderName::from_static("x-forwarded-host"), host);
    }

    //自定义请求头优先
    header_rule::apply(&mut parts.headers, custom_values);

    //发给目标时只保留路径和参数
    if let Some(path) = parts.uri.path_and_query().cloned() {
        parts.uri = hyper::Uri::from(path);
    }

    //请求已经发给目标后失败了,目标可能已经处理过这个请求,只有幂等(重复执行没有副作用)且没有请求体的请求才能重新发送
    //POST、DELETE等请求重发可能导致重复执行(例如重复下单),有请求体的请求已经发出去的数据也无法重发
    let retryable = matches!(parts.method, Method::GET | Method::HEAD | Method::OPTIONS) && body.is_end_stream();
    let mut body = Some(body);

    //还没有发出去就失败了的请求(例如复用的连接刚好被目标关闭),任何请求都可以原样重新发送
    let mut unsent: Option<Request<Body>> = None;

    let mut bound_lock = conn.bound.lock().await;
    if let Some(bound) = bound_lock.as_ref() {
        if !Arc::ptr_eq(&bound.entry, &entry) {
            return page(StatusCode::MISDIRECTED_REQUEST, "同一个连接不能访问不同的域名，请刷新页面重试。");
        }
    }

    //已经试过的目标和失败原因
    let mut attempts = Attempts::default();
    loop {
        if let Err(resp) = ensure_upstream(conn, &mut bound_lock, &entry, &mut attempts).await {
            return resp;
        }
        let bound = bound_lock.as_mut().unwrap();
        let request = match unsent.take() {
            Some(it) => it,
            None => {
                let request_body = if retryable {
                    empty()
                } else {
                    body.take().map(|it| it.boxed()).unwrap_or_else(empty)
                };
                let mut request = Request::new(request_body);
                *request.method_mut() = parts.method.clone();
                *request.uri_mut() = parts.uri.clone();
                *request.version_mut() = Version::HTTP_11;
                *request.headers_mut() = if retryable { parts.headers.clone() } else { std::mem::take(&mut parts.headers) };
                request
            }
        };
        let result = bound.sender.as_mut().unwrap().try_send_request(request).await;
        let mut resp = match result {
            Ok(it) => it,
            Err(mut e) => {
                let msg = format!("目标服务没有正确响应:{}", e.error());

                //请求还没有发出去,可以原样重新发送
                unsent = e.take_message();
                let can_resend = retryable || unsent.is_some();
                bound.sender = None;
                if !bound.sender_fresh {
                    //复用的连接可能刚好被目标关闭了,重新连接同一个目标再试一次
                    if can_resend {
                        continue;
                    }
                    return page(StatusCode::BAD_GATEWAY, &msg);
                }

                //刚建立的连接就失败了(例如隧道的内网服务没有启动),标记为故障,换一个目标
                let target = bound.target.target;
                let msg = if target.target_type == TARGET_NPC_TUNNEL {
                    format!("隧道的内网服务{}没有响应，可能没有启动({})", bound.target.target_port, e.error())
                } else {
                    msg
                };
                health::mark_down(&target, msg.clone());
                attempts.failed(target, msg.clone());
                *bound_lock = None;
                if can_resend {
                    continue;
                }
                return page(StatusCode::BAD_GATEWAY, &msg);
            }
        };
        bound.sender_fresh = false;
        if resp.status() == StatusCode::SWITCHING_PROTOCOLS {
            if let Some(client_upgrade) = client_upgrade {
                //这条目标连接已经升级,不能再用来发送HTTP请求
                bound.sender = None;
                let upstream_upgrade = hyper::upgrade::on(&mut resp);
                let task = tokio::spawn(async move {
                    let (Ok(client), Ok(upstream)) = tokio::join!(client_upgrade, upstream_upgrade) else {
                        return;
                    };
                    let mut client = TokioIo::new(client);
                    let mut upstream = TokioIo::new(upstream);
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                });
                *conn.upgrade_task.lock().unwrap() = Some(task);
            }
        } else {
            //连接是否保持由NPS和浏览器之间决定,不受目标服务影响
            remove_hop_headers(resp.headers_mut(), false);
        }
        return resp.map(|it| it.boxed());
    }
}

/// 一个请求已经试过的目标和失败原因
#[derive(Default)]
struct Attempts {
    tried: Vec<TargetRef>,
    errors: Vec<String>,

    /// 是否有目标连接失败(否则只是没有启用或客户端不在线)
    has_failed: bool,
}

impl Attempts {
    /// 连接目标失败
    fn failed(&mut self, target: TargetRef, msg: String) {
        self.unavailable(target, msg);
        self.has_failed = true;
    }

    /// 目标没有启用、已被删除或者客户端不在线
    fn unavailable(&mut self, target: TargetRef, msg: String) {
        if !self.tried.contains(&target) {
            self.tried.push(target);
        }
        self.errors.push(msg);
    }

    /// 所有目标都不可用时的错误页面
    /// 有目标连接失败时返回502,所有目标都没有启用(或客户端不在线)时返回503
    fn error_page(&self) -> Response<Body> {
        let status = if self.has_failed { StatusCode::BAD_GATEWAY } else { StatusCode::SERVICE_UNAVAILABLE };
        let msg = match self.errors.len() {
            0 => "没有可用的转发目标。".to_string(),
            1 => self.errors[0].clone(),
            _ => format!("所有转发目标都不可用：{}", self.errors.join("；")),
        };
        page(status, &msg)
    }
}

/// 确保有可用的目标连接
/// - 已经确定了目标: 复用连接,连接断开时重新连接同一个目标(保持会话),连不上时换一个目标
/// - 还没有确定目标: 按负载均衡模式选择,跳过不可用和故障的目标;所有目标都处于故障暂停期时,仍然逐个试一次
/// - attempts 已经试过的目标不再选择
async fn ensure_upstream(
    conn: &Conn,
    bound_lock: &mut Option<Bound>,
    entry: &Arc<DomainEntry>,
    attempts: &mut Attempts,
) -> Result<(), Response<Body>> {
    if let Some(bound) = bound_lock.as_mut() {
        if let Some(sender) = bound.sender.as_mut() {
            if !sender.is_closed() && sender.ready().await.is_ok() {
                return Ok(());
            }
        }

        //目标关闭了连接(例如空闲超时),重新连接同一个目标
        bound.sender = None;
        match open(&bound.target, bound.counter.clone()).await {
            Ok(sender) => {
                health::clear(&bound.target.target);
                bound.sender = Some(sender);
                bound.sender_fresh = true;
                return Ok(());
            }
            Err(msg) => {
                health::mark_down(&bound.target.target, msg.clone());
                attempts.failed(bound.target.target, msg);
                *bound_lock = None;
            }
        }
    }

    //查找所有目标的运行信息,按负载均衡模式排序
    let mut lives: Vec<Option<Result<TargetLive, &'static str>>> =
        upstream::find_targets(&entry.targets).await.into_iter().map(Some).collect();
    let conn_counts: Vec<usize> = lives
        .iter()
        .map(|it| match it {
            Some(Ok(live)) => live.bridge_count.load(Ordering::Relaxed),
            _ => 0,
        })
        .collect();
    let order = entry.candidate_order(&conn.info.peer.ip(), &conn_counts);

    //先试正常的目标,再试处于故障暂停期的目标
    let (healthy, down): (Vec<usize>, Vec<usize>) = order.into_iter().partition(|&i| !health::is_down(&entry.targets[i]));
    for i in healthy.into_iter().chain(down) {
        let target = entry.targets[i];
        if attempts.tried.contains(&target) {
            continue;
        }
        let live = match lives[i].take().unwrap() {
            Ok(it) => it,
            Err(msg) => {
                attempts.unavailable(target, msg.to_string());
                continue;
            }
        };
        let counter = Counter {
            bridge: AtomicDataIOLen::new(),
            target: live.data_len.clone(),
            last_rw_time: Arc::new(AtomicU64::new(time_util::current_millis())),
        };
        match open(&live, counter.clone()).await {
            Ok(sender) => {
                health::clear(&target);
                attempts.tried.push(target);
                *bound_lock = Some(bind(conn, entry.clone(), live, counter, sender));
                return Ok(());
            }
            Err(msg) => {
                health::mark_down(&target, msg.clone());
                attempts.failed(target, msg);
            }
        }
    }
    Err(attempts.error_page())
}

/// 连接目标,并在这条连接上建立HTTP连接
async fn open(target: &TargetLive, counter: Counter) -> Result<SendRequest<Body>, String> {
    let stream = match upstream::connect(target, counter).await {
        Ok(it) => it,
        Err(ConnectError::Unavailable(msg)) => return Err(msg.to_string()),
        Err(ConnectError::Failed(msg)) => return Err(msg),
    };
    let (sender, connection) = hyper::client::conn::http1::Builder::new()
        .handshake(TokioIo::new(stream))
        .await
        .map_err(|e| format!("连接目标服务失败:{}", e))?;
    tokio::spawn(async move {
        let _ = connection.with_upgrades().await;
    });
    Ok(sender)
}

/// 确定转发目标: 登记桥接信息,并监听关闭通知
fn bind(conn: &Conn, entry: Arc<DomainEntry>, target: TargetLive, counter: Counter, sender: SendRequest<Body>) -> Bound {
    let bridge_closer = Arc::new(Notify::new());
    let guard = BridgeGuard::new(&conn.info, &target, &counter, bridge_closer.clone());

    //域名配置变化、目标被关闭、后台中断桥接时关闭连接
    let kill = conn.kill.clone();
    let watch_entry = entry.clone();
    let target_closer = target.closer.clone();
    let watcher = tokio::spawn(async move {
        select! {
            _ = watch_entry.wait_closed() => {}
            _ = target_closer.notified() => {}
            _ = bridge_closer.notified() => {}
            _ = application::SHUTDOWN_NOTIFY.notified() => {}
        }

        //notify_one会保存通知,即使连接还没开始等待也不会错过
        kill.notify_one();
    });
    Bound {
        entry,
        target,
        counter,
        sender: Some(sender),
        sender_fresh: true,
        _guard: guard,
        watcher,
    }
}

/// 桥接信息,在桥接列表里显示,连接结束时(Drop)自动移除
struct BridgeGuard {
    tag: u64,
    target_type: i64,
    bridge_count: Arc<std::sync::atomic::AtomicUsize>,
}

impl BridgeGuard {
    fn new(info: &ConnInfo, target: &TargetLive, counter: &Counter, closer: Arc<Notify>) -> Self {
        let tag = application::BRIDGE_NEXT_TAG.fetch_add(1, Ordering::Relaxed);
        let mode = if info.is_https { BRIDGE_MODE_HTTPS } else { BRIDGE_MODE_HTTP };
        let ip = info.peer.ip().to_canonical().to_string();
        let now = time_util::current_millis();
        if target.target.target_type == TARGET_NPC_TUNNEL {
            nps::NPC_TUNNEL_BRIDGING_MAP.insert(
                tag,
                nps::TCPBridging {
                    ip,
                    npc_tunnel_id: target.target.id,
                    mode,
                    data_len: counter.bridge.clone(),
                    create_time: now,
                    last_rw_time: counter.last_rw_time.clone(),
                    closer,
                },
            );
        } else {
            forward::FORWARD_BRIDGING_MAP.insert(
                tag,
                forward::TCPBridging {
                    ip,
                    forward_id: target.target.id,
                    mode,
                    data_len: counter.bridge.clone(),
                    create_time: now,
                    last_rw_time: counter.last_rw_time.clone(),
                    closer,
                },
            );
        }
        target.bridge_count.fetch_add(1, Ordering::Relaxed);
        Self {
            tag,
            target_type: target.target.target_type,
            bridge_count: target.bridge_count.clone(),
        }
    }
}

impl Drop for BridgeGuard {
    fn drop(&mut self) {
        if self.target_type == TARGET_NPC_TUNNEL {
            nps::NPC_TUNNEL_BRIDGING_MAP.remove(&self.tag);
        } else {
            forward::FORWARD_BRIDGING_MAP.remove(&self.tag);
        }
        self.bridge_count.fetch_sub(1, Ordering::Relaxed);
    }
}

/// 获取请求访问的域名(不带端口,小写)
fn request_host(req: &Request<Incoming>) -> Option<String> {
    let host = req
        .headers()
        .get(HOST)
        .and_then(|it| it.to_str().ok())
        .or_else(|| req.uri().host())?;
    Some(normalize_host(host))
}

/// 去掉Host里的端口,转成小写
pub fn normalize_host(host: &str) -> String {
    let host = host.trim();
    let host = if host.starts_with('[') {
        //IPv6地址: [::1]:8080
        match host.find(']') {
            Some(end) => &host[..=end],
            None => host,
        }
    } else {
        match host.rsplit_once(':') {
            Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => name,
            _ => host,
        }
    };
    host.trim_end_matches('.').to_ascii_lowercase()
}

/// 是否是WebSocket等协议升级请求
fn is_upgrade_request(headers: &HeaderMap) -> bool {
    headers.contains_key(UPGRADE)
        && headers
            .get_all(CONNECTION)
            .iter()
            .filter_map(|it| it.to_str().ok())
            .flat_map(|it| it.split(','))
            .any(|it| it.trim().eq_ignore_ascii_case("upgrade"))
}

/// 去掉只对当前这一段连接有效的请求头(逐跳头部),这些头不能转发给下一段连接
/// - keep_upgrade 协议升级请求需要保留Upgrade,并设置Connection: upgrade
fn remove_hop_headers(headers: &mut HeaderMap, keep_upgrade: bool) {
    //Connection里列出的请求头也是逐跳头部
    let listed: Vec<HeaderName> = headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|it| it.to_str().ok())
        .flat_map(|it| it.split(','))
        .filter_map(|it| HeaderName::from_bytes(it.trim().as_bytes()).ok())
        .collect();
    let upgrade = headers.get(UPGRADE).cloned();
    for name in listed {
        headers.remove(name);
    }
    for name in header_rule::FORBIDDEN_HEADERS {
        //Content-Length决定了请求体的长度,必须保留
        if name != "content-length" {
            headers.remove(name);
        }
    }
    if keep_upgrade {
        if let Some(upgrade) = upgrade {
            headers.insert(UPGRADE, upgrade);
            headers.insert(CONNECTION, HeaderValue::from_static("upgrade"));
        }
    }
}

fn set_header(headers: &mut HeaderMap, name: &'static str, value: &str) {
    if let Ok(value) = HeaderValue::from_str(value) {
        headers.insert(HeaderName::from_static(name), value);
    }
}

/// 跳转到HTTPS
fn redirect_https(host: &str, https_port: u16, req: &Request<Incoming>) -> Response<Body> {
    let path = req.uri().path_and_query().map(|it| it.as_str()).unwrap_or("/");
    let location = if https_port == 443 {
        format!("https://{}{}", host, path)
    } else {
        format!("https://{}:{}{}", host, https_port, path)
    };
    let mut resp = Response::new(full(Bytes::new()));
    *resp.status_mut() = StatusCode::MOVED_PERMANENTLY;
    if let Ok(location) = HeaderValue::from_str(&location) {
        resp.headers_mut().insert(LOCATION, location);
    }
    resp
}

fn empty() -> Body {
    Empty::new().map_err(|never: Infallible| match never {}).boxed()
}

fn full(bytes: Bytes) -> Body {
    Full::new(bytes).map_err(|never: Infallible| match never {}).boxed()
}

/// 错误提示页
fn page(status: StatusCode, msg: &str) -> Response<Body> {
    let title = format!("{} {}", status.as_u16(), status.canonical_reason().unwrap_or_default());
    let html = format!(
        r#"<!DOCTYPE html><html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{title}</title></head><body style="font-family:sans-serif;text-align:center;padding-top:80px;color:#333"><h1>{title}</h1><p>{msg}</p><hr style="max-width:480px"><p style="color:#999">DairoGATE</p></body></html>"#,
        title = title,
        msg = html_escape(msg)
    );
    let mut resp = Response::new(full(Bytes::from(html)));
    *resp.status_mut() = status;
    resp.headers_mut()
        .insert(hyper::header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    resp.headers_mut()
        .insert(hyper::header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_normalize() {
        assert_eq!(normalize_host("A.Example.com:8080"), "a.example.com");
        assert_eq!(normalize_host("a.example.com."), "a.example.com");
        assert_eq!(normalize_host("[::1]:80"), "[::1]");
        assert_eq!(normalize_host("a.example.com"), "a.example.com");
    }

    #[test]
    fn hop_headers() {
        let mut headers = HeaderMap::new();
        headers.insert(CONNECTION, HeaderValue::from_static("keep-alive, X-Secret"));
        headers.insert("x-secret", HeaderValue::from_static("1"));
        headers.insert("keep-alive", HeaderValue::from_static("timeout=5"));
        headers.insert("content-length", HeaderValue::from_static("3"));
        headers.insert("x-keep", HeaderValue::from_static("1"));
        remove_hop_headers(&mut headers, false);
        assert!(headers.get("x-secret").is_none());
        assert!(headers.get("keep-alive").is_none());
        assert!(headers.get(CONNECTION).is_none());
        assert_eq!(headers.get("content-length").unwrap(), "3");
        assert_eq!(headers.get("x-keep").unwrap(), "1");

        let mut headers = HeaderMap::new();
        headers.insert(CONNECTION, HeaderValue::from_static("Upgrade"));
        headers.insert(UPGRADE, HeaderValue::from_static("websocket"));
        assert!(is_upgrade_request(&headers));
        remove_hop_headers(&mut headers, true);
        assert_eq!(headers.get(UPGRADE).unwrap(), "websocket");
        assert_eq!(headers.get(CONNECTION).unwrap(), "upgrade");
    }
}
