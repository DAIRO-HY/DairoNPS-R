//! 自定义请求头
//!
//! - 自定义的请求头和原请求头重名时(不区分大小写),去掉原请求头里所有同名的值,使用自定义的值
//! - 值为空表示删除这个请求头;值里有变量,替换后结果为空时也不发送这个请求头(和nginx一致)
//! - 值里可以使用变量: $名称 或 ${名称},$$ 表示 $ 本身
//! - 保存时就解析好,每个请求只需要按顺序拼接,不再解析

use hyper::header::{HeaderMap, HeaderName, HeaderValue};
use hyper::{Method, Uri, Version};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

/// 页面提交和数据库保存的请求头配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeaderConfig {
    pub name: String,
    pub value: String,
}

/// 解析好的请求头规则
#[derive(Debug)]
pub struct HeaderRule {
    pub name: HeaderName,

    /// None表示删除这个请求头
    pub value: Option<Vec<Part>>,
}

/// 请求头值的组成部分
#[derive(Debug, PartialEq)]
pub enum Part {
    Text(String),
    Var(Var),
}

/// 支持的变量
#[derive(Debug, PartialEq)]
pub enum Var {
    RemoteAddr,
    RemotePort,
    ProxyAddXForwardedFor,
    Scheme,
    Host,
    HttpHost,
    ServerPort,
    RequestMethod,
    RequestUri,
    Uri,
    Args,
    ServerProtocol,
    SslServerName,
    RequestId,
    TimeIso8601,
    Msec,

    /// 任意请求头,$http_user_agent 对应 User-Agent
    Http(HeaderName),

    /// 某个Cookie的值
    Cookie(String),
}

/// 不允许修改的请求头: 这些头决定了请求数据在哪里结束、连接是否保持,修改后会导致请求错乱或WebSocket连不上
pub const FORBIDDEN_HEADERS: [&str; 8] = [
    "connection",
    "upgrade",
    "transfer-encoding",
    "content-length",
    "keep-alive",
    "te",
    "trailer",
    "proxy-connection",
];

/// 解析数据库里保存的请求头配置(JSON)
pub fn parse_json(json: Option<&str>) -> Result<Vec<HeaderRule>, String> {
    let Some(json) = json.filter(|it| !it.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    let configs: Vec<HeaderConfig> = serde_json::from_str(json).map_err(|e| format!("请求头配置格式错误:{}", e))?;
    compile(&configs).map_err(|(_, msg)| msg)
}

/// 解析请求头配置
/// 失败时返回出错的行号(从0开始)和错误信息
pub fn compile(configs: &[HeaderConfig]) -> Result<Vec<HeaderRule>, (usize, String)> {
    let mut rules: Vec<HeaderRule> = Vec::with_capacity(configs.len());
    for (index, config) in configs.iter().enumerate() {
        let name_str = config.name.trim();
        if name_str.is_empty() {
            return Err((index, "请求头名称不能为空".to_string()));
        }
        let Ok(name) = HeaderName::from_bytes(name_str.as_bytes()) else {
            return Err((index, format!("请求头名称“{}”格式不正确,只能包含字母、数字和-等字符", name_str)));
        };
        if FORBIDDEN_HEADERS.contains(&name.as_str()) {
            return Err((index, format!("请求头“{}”不允许修改", name_str)));
        }
        if rules.iter().any(|it| it.name == name) {
            return Err((index, format!("请求头“{}”重复了", name_str)));
        }
        let value = if config.value.is_empty() {
            None
        } else {
            Some(parse_template(&config.value).map_err(|e| (index, e))?)
        };
        rules.push(HeaderRule { name, value });
    }
    Ok(rules)
}

/// 解析请求头的值
pub fn parse_template(value: &str) -> Result<Vec<Part>, String> {
    if value.chars().any(|c| c.is_control() && c != '\t') {
        return Err("请求头的值不能包含换行等控制字符".to_string());
    }
    let mut parts = Vec::new();
    let mut text = String::new();
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '$' {
            text.push(c);
            continue;
        }
        match chars.peek() {
            //$$ 表示 $ 本身
            Some('$') => {
                chars.next();
                text.push('$');
                continue;
            }

            // ${名称}
            Some('{') => {
                chars.next();
                let mut name = String::new();
                loop {
                    match chars.next() {
                        Some('}') => break,
                        Some(c) => name.push(c),
                        None => return Err("变量缺少右括号“}”".to_string()),
                    }
                }
                flush_text(&mut text, &mut parts);
                parts.push(Part::Var(parse_var(&name)?));
            }

            // $名称
            _ => {
                let mut name = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_ascii_alphanumeric() || c == '_' {
                        name.push(c);
                        chars.next();
                    } else {
                        break;
                    }
                }
                if name.is_empty() {
                    return Err("“$”后面缺少变量名,如果要输入$本身,请写成$$".to_string());
                }
                flush_text(&mut text, &mut parts);
                parts.push(Part::Var(parse_var(&name)?));
            }
        }
    }
    flush_text(&mut text, &mut parts);
    Ok(parts)
}

fn flush_text(text: &mut String, parts: &mut Vec<Part>) {
    if !text.is_empty() {
        parts.push(Part::Text(std::mem::take(text)));
    }
}

/// 解析变量名
fn parse_var(name: &str) -> Result<Var, String> {
    let var = match name {
        "remote_addr" => Var::RemoteAddr,
        "remote_port" => Var::RemotePort,
        "proxy_add_x_forwarded_for" => Var::ProxyAddXForwardedFor,
        "scheme" => Var::Scheme,
        "host" => Var::Host,
        "http_host" => Var::HttpHost,
        "server_port" => Var::ServerPort,
        "request_method" => Var::RequestMethod,
        "request_uri" => Var::RequestUri,
        "uri" => Var::Uri,
        "args" => Var::Args,
        "server_protocol" => Var::ServerProtocol,
        "ssl_server_name" => Var::SslServerName,
        "request_id" => Var::RequestId,
        "time_iso8601" => Var::TimeIso8601,
        "msec" => Var::Msec,
        _ => {
            if let Some(header) = name.strip_prefix("http_").filter(|it| !it.is_empty()) {
                let header = header.to_ascii_lowercase().replace('_', "-");
                let Ok(header) = HeaderName::from_bytes(header.as_bytes()) else {
                    return Err(format!("变量“${}”里的请求头名称格式不正确", name));
                };
                Var::Http(header)
            } else if let Some(cookie) = name.strip_prefix("cookie_").filter(|it| !it.is_empty()) {
                Var::Cookie(cookie.to_string())
            } else {
                return Err(format!(
                    "不支持的变量“${}”,可用的变量请查看变量说明;变量后面紧跟字母或数字时,请写成${{名称}}的形式",
                    name
                ));
            }
        }
    };
    Ok(var)
}

/// 计算变量值时用到的请求信息
pub struct EvalContext<'a> {
    /// 客户端地址
    pub remote: SocketAddr,

    /// NPS收到请求的端口
    pub server_port: u16,
    pub is_https: bool,

    /// HTTPS握手时的域名
    pub sni: Option<&'a str>,

    /// 访问的域名(不带端口,小写)
    pub host: &'a str,
    pub method: &'a Method,
    pub uri: &'a Uri,
    pub version: Version,

    /// 原请求头(修改之前的)
    pub headers: &'a HeaderMap,

    /// 收到请求的时间
    pub now: chrono::DateTime<chrono::Local>,

    /// 这个请求的随机编号,同一个请求里多次使用时值相同
    pub request_id: std::cell::OnceCell<String>,
}

impl EvalContext<'_> {
    /// 计算请求头的值
    pub fn eval(&self, parts: &[Part]) -> String {
        let mut value = String::new();
        for part in parts {
            match part {
                Part::Text(text) => value.push_str(text),
                Part::Var(var) => self.push_var(var, &mut value),
            }
        }
        value
    }

    fn push_var(&self, var: &Var, out: &mut String) {
        use std::fmt::Write;
        match var {
            Var::RemoteAddr => {
                let _ = write!(out, "{}", self.remote.ip().to_canonical());
            }
            Var::RemotePort => {
                let _ = write!(out, "{}", self.remote.port());
            }
            Var::ProxyAddXForwardedFor => out.push_str(&proxy_add_x_forwarded_for(self.headers, self.remote)),
            Var::Scheme => out.push_str(self.scheme()),
            Var::Host => out.push_str(self.host),
            Var::HttpHost => out.push_str(header_str(self.headers, &hyper::header::HOST).as_deref().unwrap_or_default()),
            Var::ServerPort => {
                let _ = write!(out, "{}", self.server_port);
            }
            Var::RequestMethod => out.push_str(self.method.as_str()),
            Var::RequestUri => out.push_str(self.uri.path_and_query().map(|it| it.as_str()).unwrap_or("/")),
            Var::Uri => out.push_str(self.uri.path()),
            Var::Args => out.push_str(self.uri.query().unwrap_or_default()),
            Var::ServerProtocol => out.push_str(match self.version {
                Version::HTTP_10 => "HTTP/1.0",
                Version::HTTP_2 => "HTTP/2.0",
                _ => "HTTP/1.1",
            }),
            Var::SslServerName => out.push_str(self.sni.unwrap_or_default()),
            Var::RequestId => out.push_str(self.request_id.get_or_init(|| format!("{:032x}", rand::random::<u128>()))),
            Var::TimeIso8601 => {
                let _ = write!(out, "{}", self.now.format("%Y-%m-%dT%H:%M:%S%:z"));
            }
            Var::Msec => {
                let millis = self.now.timestamp_millis();
                let _ = write!(out, "{}.{:03}", millis / 1000, millis % 1000);
            }
            Var::Http(name) => out.push_str(header_str(self.headers, name).as_deref().unwrap_or_default()),
            Var::Cookie(name) => out.push_str(cookie(self.headers, name).unwrap_or_default()),
        }
    }

    pub fn scheme(&self) -> &'static str {
        if self.is_https { "https" } else { "http" }
    }
}

/// 获取请求头的值,有多个同名请求头时用", "连接
fn header_str(headers: &HeaderMap, name: &HeaderName) -> Option<String> {
    let mut values = headers.get_all(name).iter().filter_map(|it| it.to_str().ok());
    let first = values.next()?;
    let mut value = first.to_string();
    for it in values {
        value.push_str(", ");
        value.push_str(it);
    }
    Some(value)
}

/// 获取某个Cookie的值
fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(hyper::header::COOKIE)
        .iter()
        .filter_map(|it| it.to_str().ok())
        .flat_map(|it| it.split(';'))
        .filter_map(|it| it.trim().split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value)
}

/// 原来的X-Forwarded-For后面加上客户端IP
pub fn proxy_add_x_forwarded_for(headers: &HeaderMap, remote: SocketAddr) -> String {
    let ip = remote.ip().to_canonical().to_string();
    match header_str(headers, &HeaderName::from_static("x-forwarded-for")) {
        Some(it) if !it.trim().is_empty() => format!("{}, {}", it, ip),
        _ => ip,
    }
}

/// 计算自定义请求头的值
/// 必须在修改请求头之前计算,变量取的是原请求头里的值
/// 返回值为None表示删除这个请求头
pub fn eval_rules(rules: &[HeaderRule], ctx: &EvalContext) -> Vec<(HeaderName, Option<HeaderValue>)> {
    rules
        .iter()
        .map(|rule| {
            let value = rule.value.as_ref().and_then(|parts| {
                let value = ctx.eval(parts);
                if value.is_empty() {
                    //替换后结果为空时不发送这个请求头
                    None
                } else {
                    //变量的值来自请求头,一般不会出错;出错时不发送这个请求头
                    HeaderValue::from_str(&value).ok()
                }
            });
            (rule.name.clone(), value)
        })
        .collect()
}

/// 应用自定义请求头: 去掉原请求头里所有同名的值,再设置自定义的值
pub fn apply(headers: &mut HeaderMap, values: Vec<(HeaderName, Option<HeaderValue>)>) {
    for (name, value) in values {
        headers.remove(&name);
        if let Some(value) = value {
            headers.insert(name, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx<'a>(headers: &'a HeaderMap, uri: &'a Uri) -> EvalContext<'a> {
        EvalContext {
            remote: "1.2.3.4:5678".parse().unwrap(),
            server_port: 443,
            is_https: true,
            sni: Some("a.example.com"),
            host: "a.example.com",
            method: &Method::GET,
            uri,
            version: Version::HTTP_11,
            headers,
            now: chrono::Local::now(),
            request_id: Default::default(),
        }
    }

    #[test]
    fn parse_and_eval() {
        let mut headers = HeaderMap::new();
        headers.insert("host", HeaderValue::from_static("a.example.com:8443"));
        headers.insert("user-agent", HeaderValue::from_static("curl/8"));
        headers.insert("cookie", HeaderValue::from_static("a=1; token=xyz"));
        headers.insert("x-forwarded-for", HeaderValue::from_static("5.6.7.8"));
        let uri: Uri = "/a/b?x=1".parse().unwrap();
        let c = ctx(&headers, &uri);
        let eval = |s: &str| c.eval(&parse_template(s).unwrap());
        assert_eq!(eval("$remote_addr:$remote_port"), "1.2.3.4:5678");
        assert_eq!(eval("${host}abc"), "a.example.comabc");
        assert_eq!(eval("$http_host"), "a.example.com:8443");
        assert_eq!(eval("$scheme://$host$request_uri"), "https://a.example.com/a/b?x=1");
        assert_eq!(eval("$uri|$args"), "/a/b|x=1");
        assert_eq!(eval("$http_user_agent"), "curl/8");
        assert_eq!(eval("$cookie_token"), "xyz");
        assert_eq!(eval("$proxy_add_x_forwarded_for"), "5.6.7.8, 1.2.3.4");
        assert_eq!(eval("$$5"), "$5");
        assert_eq!(eval("$http_referer"), "");
        assert_eq!(eval("$request_id").len(), 32);
        assert_eq!(eval("$request_id"), eval("$request_id"));
        assert!(eval("$msec").contains('.'));

        //错误的写法
        assert!(parse_template("$hostabc").is_err());
        assert!(parse_template("${host").is_err());
        assert!(parse_template("a $").is_err());
        assert!(parse_template("a\r\nb").is_err());
    }

    #[test]
    fn compile_rules() {
        let config = |name: &str, value: &str| HeaderConfig {
            name: name.to_string(),
            value: value.to_string(),
        };
        assert!(compile(&[config("Host", "localhost"), config("Cookie", "")]).is_ok());
        assert_eq!(compile(&[config("Connection", "x")]).unwrap_err().0, 0);
        assert_eq!(compile(&[config("X-A", "1"), config("x-a", "2")]).unwrap_err().0, 1);
        assert!(compile(&[config("bad name", "1")]).is_err());
        assert!(compile(&[config("", "1")]).is_err());

        //重名时去掉原来所有的值,值为空时删除
        let rules = compile(&[config("Host", "localhost"), config("Cookie", ""), config("X-Empty", "$http_referer")]).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("host", HeaderValue::from_static("a.example.com"));
        headers.append("cookie", HeaderValue::from_static("a=1"));
        headers.append("cookie", HeaderValue::from_static("b=2"));
        let uri: Uri = "/".parse().unwrap();
        let values = eval_rules(&rules, &ctx(&headers.clone(), &uri));
        apply(&mut headers, values);
        assert_eq!(headers.get("host").unwrap(), "localhost");
        assert!(headers.get("cookie").is_none());
        assert!(headers.get("x-empty").is_none());
    }
}
