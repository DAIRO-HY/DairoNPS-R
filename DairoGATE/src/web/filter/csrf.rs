use crate::web::biz_error::BizError;
use hyper::header::{HeaderMap, HOST, ORIGIN, REFERER};
use hyper::Method;
use hyperoute_core::{Next, Request, Response};
use hyperoute_macro::FILTER;

/// 防止跨站请求伪造(CSRF)
/// 其他网站可以用隐藏表单让已经登录的浏览器调用后台接口,所以修改数据的请求必须来自后台页面本身
/// - 浏览器发起的跨站请求一定会带上Origin(或Referer),对比它的主机名和请求的Host
/// - 都没有时(curl等非浏览器工具)不拦截,这类请求本来就带不上浏览器里的登录Cookie
/// - 通过nginx等反向代理访问时Host可能被改写,这时和X-Forwarded-Host对比(跨站表单无法设置这个请求头)
#[FILTER(order = 5, include = ["/api/**"])]
pub async fn check_origin(req: Request, next: Next) -> Result<Response, BizError> {
    if matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        return Ok(next.run(req).await);
    }
    if !is_same_origin(req.headers()) {
        return Err(BizError::forbidden("请求来源不合法，请从后台页面操作。"));
    }
    Ok(next.run(req).await)
}

/// 请求是否来自同一个站点
fn is_same_origin(headers: &HeaderMap) -> bool {
    let source = headers
        .get(ORIGIN)
        .or_else(|| headers.get(REFERER))
        .and_then(|it| it.to_str().ok());
    let Some(source) = source else {
        //不是浏览器发起的请求
        return true;
    };

    //Origin为null(例如沙箱iframe、本地文件发起的请求)时,无法判断来源,直接拒绝
    let Some(source_host) = url_host(source) else {
        return false;
    };
    [HOST.as_str(), "x-forwarded-host"]
        .iter()
        .filter_map(|name| headers.get(*name)?.to_str().ok())
        .flat_map(|it| it.split(','))
        .any(|host| host.trim().eq_ignore_ascii_case(source_host))
}

/// 取出URL里的主机名和端口,例如 https://a.com:8443/path → a.com:8443
fn url_host(url: &str) -> Option<&str> {
    let (_, rest) = url.split_once("://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit_once('@').map_or(host, |(_, it)| it);
    (!host.is_empty()).then_some(host)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper::header::HeaderValue;

    fn headers(list: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (k, v) in list {
            map.insert(*k, HeaderValue::from_static(v));
        }
        map
    }

    #[test]
    fn same_origin() {
        //后台页面自己发起的请求
        assert!(is_same_origin(&headers(&[("host", "1.2.3.4:1880"), ("origin", "http://1.2.3.4:1880")])));
        assert!(is_same_origin(&headers(&[("host", "NPS.example.com"), ("origin", "https://nps.example.com")])));
        assert!(is_same_origin(&headers(&[("host", "a.com:1880"), ("referer", "http://a.com:1880/npc_tunnel_list.html?x=1")])));

        //非浏览器工具
        assert!(is_same_origin(&headers(&[("host", "a.com:1880")])));

        //nginx反向代理改写了Host
        assert!(is_same_origin(&headers(&[
            ("host", "127.0.0.1:1880"),
            ("x-forwarded-host", "nps.example.com"),
            ("origin", "https://nps.example.com")
        ])));

        //其他网站发起的请求
        assert!(!is_same_origin(&headers(&[("host", "a.com:1880"), ("origin", "https://evil.com")])));
        assert!(!is_same_origin(&headers(&[("host", "a.com:1880"), ("origin", "http://a.com:1881")])));
        assert!(!is_same_origin(&headers(&[("host", "a.com:1880"), ("origin", "null")])));
        assert!(!is_same_origin(&headers(&[("host", "a.com:1880"), ("referer", "https://evil.com/a.com:1880")])));
        assert!(!is_same_origin(&headers(&[("host", "a.com"), ("origin", "http://a.com.evil.com")])));
    }
}
