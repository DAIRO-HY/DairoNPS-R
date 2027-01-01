use serde::{Deserialize, Serialize};
use validator::Validate;

// 表单结构体放在controller之外：hyperoute会为同文件内的请求体结构体生成multipart解析，
// 而multipart暂不支持Option字段，前端只提交urlencoded，所以这里只走serde解析

// 客户端编辑信息
#[derive(Deserialize, Debug, Validate)]
#[serde(rename_all = "camelCase")]
pub struct ClientEdit {
    // id
    pub id: i64,

    // 名称
    #[validate(length(min = 1, max = 32, message = "名称不能为空;长度不能超过32位"))]
    pub name: String,

    // 乐观排他用的版本号
    pub version: i64,

    // 连接认证秘钥
    // 抓到登录握手的数据后可以离线暴力猜测秘钥,所以秘钥必须足够长
    #[validate(length(min = 32, max = 32, message = "认证秘钥长度必须为32位"))]
    pub key: String,

    // 一些备注信息,错误信息等
    pub remark: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize, Validate)]
#[serde(rename_all = "camelCase")]
pub struct ChannelEdit {
    pub id: i64,
    pub client_id: i64,

    #[validate(length(min = 1, max = 32, message = "名称不能为空;长度不能超过32位"))]
    pub name: String,
    pub mode: i64,

    /// 服务端端口,TCP隧道可以不填(只通过域名访问)
    pub server_port: Option<String>,

    // 目标端口,格式: 80 或 127.0.0.1:80
    // 发给客户端的桥接头部里用一个字节表示长度,所以不能太长
    #[validate(length(min = 1, max = 200, message = "目标端口不能为空;长度不能超过200位"))]
    pub target_port: String,

    pub remark: Option<String>,

    // 乐观排他用的版本号
    pub version: i64,
}

#[derive(Debug, Default, Serialize, Deserialize, Validate)]
#[serde(rename_all = "camelCase")]
pub struct ForwardEdit {
    pub id: i64,

    #[validate(length(min = 1, max = 32, message = "名称不能为空;长度不能超过32位"))]
    pub name: String,

    /// 转发模式 1:TCP 2:UDP
    pub mode: i64,

    /// 服务端端口,TCP端口转发可以不填(只通过域名访问)
    pub server_port: Option<String>,

    // 目标端口,格式: 80 或 127.0.0.1:80
    // 发给客户端的桥接头部里用一个字节表示长度,所以不能太长
    #[validate(length(min = 1, max = 200, message = "目标端口不能为空;长度不能超过200位"))]
    pub target_port: String,

    pub remark: Option<String>,
}

/// 解析端口输入框的值,没有填写时返回None
/// - field 端口输入框的字段名,解析失败时用来显示错误信息
pub fn parse_port(value: &Option<String>, field: &str) -> Result<Option<i64>, crate::web::biz_error::BizError> {
    let value = value.as_deref().map(str::trim).unwrap_or_default();
    if value.is_empty() {
        return Ok(None);
    }
    match value.parse::<i64>() {
        Ok(port) if (1..=65535).contains(&port) => Ok(Some(port)),
        _ => Err(crate::web::biz_error::BizError::field(field, "端口必须是1~65535之间的数字。")),
    }
}

/// 域名解析编辑信息
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomainEdit {
    pub id: i64,

    /// 域名
    pub domain: String,

    /// 转发目标(JSON数组),例如 [{"type":1,"id":5}] 表示ID为5的隧道,按页面上的顺序
    pub targets: String,

    /// 负载均衡模式 1:随机 2:轮询 3:主备 4:IP哈希 5:最少连接
    pub lb_mode: i64,

    /// HTTP端口,不填表示不支持HTTP访问
    pub http_port: Option<String>,

    /// HTTPS端口,不填表示不支持HTTPS访问
    pub https_port: Option<String>,

    /// HTTP访问时是否跳转到HTTPS(勾选时为1)
    pub force_https: Option<String>,

    /// 证书(PEM格式),不填表示继续使用已上传的证书
    pub cert_pem: Option<String>,

    /// 私钥(PEM格式),不填表示继续使用已上传的私钥
    pub key_pem: Option<String>,

    /// 自定义请求头(JSON数组)
    pub request_headers: Option<String>,

    pub remark: Option<String>,
}

/// 正向代理编辑信息
#[derive(Debug, Default, Serialize, Deserialize, Validate)]
#[serde(rename_all = "camelCase")]
pub struct ProxyEdit {
    pub id: i64,

    #[validate(length(min = 1, max = 32, message = "名称不能为空;长度不能超过32位"))]
    pub name: String,

    /// 监听端口
    pub server_port: Option<String>,

    /// 出口 0:NPS服务器 大于0:客户端id
    pub exit_client_id: i64,

    /// 认证用户名,用户名和密码都不填表示不需要认证
    #[validate(length(max = 64, message = "用户名长度不能超过64位"))]
    pub username: Option<String>,

    /// 认证密码
    #[validate(length(max = 64, message = "密码长度不能超过64位"))]
    pub password: Option<String>,

    /// 域名黑白名单 0:关闭 1:白名单 2:黑名单
    pub acl_mode: i64,

    /// 域名名单,一行一个
    pub acl_list: Option<String>,

    /// 禁止访问内网地址
    pub deny_private: bool,

    /// 是否记录访问日志
    pub log_enabled: bool,

    /// 日志保存天数
    #[validate(range(min = 1, max = 365, message = "日志保存天数必须在1~365之间"))]
    pub log_days: i64,

    pub remark: Option<String>,
}
