use hyper::HeaderMap;
use hyperoute_core::{Next, Request, Response};
use hyperoute_macro::FILTER;

/// 当前请求的请求头,自定义请求头预览时用来计算变量的示例值
#[derive(Clone)]
pub struct RequestHeaders(pub HeaderMap);

/// 把请求头保存到请求扩展里,供处理函数读取
#[FILTER(order = 20, include = ["/api/domain/preview_header"])]
pub async fn save_request_headers(mut req: Request, next: Next) -> Response {
    let headers = req.headers().clone();
    req.extensions_mut().insert(RequestHeaders(headers));
    next.run(req).await
}
