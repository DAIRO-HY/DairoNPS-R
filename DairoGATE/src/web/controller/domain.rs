use crate::dao::domain_dao::Domain;
use crate::dao::{npc_tunnel_dao, npc_dao, domain_dao, forward_dao};
use crate::domain::header_rule::{self, EvalContext, HeaderConfig};
use crate::domain::{cert, health, listener, upstream, TargetRef, DOMAIN_TABLE, TARGET_NPC_TUNNEL, TARGET_FORWARD};
use crate::extension::number::NumberExtension;
use crate::web::biz_error::BizError;
use crate::web::filter::request_headers::RequestHeaders;
use crate::web::{form, port_check};
use crate::{biz_error, biz_errorf, domain};
use hyper::header::{HeaderValue, HOST};
use hyper::{Method, Uri, Version};
use hyperoute_core::Ext;
use hyperoute_macro::{DELETE, GET, POST, PUT};
use lib_np_common::time_util;
use std::collections::HashMap;

/// 证书剩余有效期少于这个时间时提醒(毫秒)
const CERT_WARN_TIME: i64 = 30 * 24 * 60 * 60 * 1000;

/// 隧道或端口转发的名称和模式
struct TargetInfo {
    name: String,
    mode: i64,
}

/// 查询所有隧道和端口转发的名称,key为 (目标类型, 目标ID)
async fn select_targets(ctx: &mut sqlx_context::DbContext) -> HashMap<(i64, i64), TargetInfo> {
    let npc_id_name: HashMap<i64, String> = npc_dao::select_all(ctx)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|it| (it.id, it.name))
        .collect();
    let mut targets = HashMap::new();
    for it in npc_tunnel_dao::select_all(ctx).await.unwrap_or_default() {
        let npc_name = npc_id_name.get(&it.npc_id).map(String::as_str).unwrap_or("未知");
        targets.insert(
            (TARGET_NPC_TUNNEL, it.id),
            TargetInfo {
                name: format!("{} / {}", npc_name, it.name),
                mode: it.mode,
            },
        );
    }
    for it in forward_dao::select_all(ctx).await.unwrap_or_default() {
        targets.insert((TARGET_FORWARD, it.id), TargetInfo { name: it.name, mode: it.mode });
    }
    targets
}

/// 域名解析列表
#[GET("/api/domain/list")]
pub async fn list() -> Vec<model::DomainList> {
    let mut ctx = lib_db::get_context();
    let targets = select_targets(&mut ctx).await;
    let table = DOMAIN_TABLE.load();
    let entry_by_id: HashMap<i64, _> = table.by_domain.values().map(|it| (it.id, it.clone())).collect();
    let now = time_util::current_millis() as i64;
    let domains = domain_dao::select_all(&mut ctx).await.unwrap_or_default();
    let mut list = Vec::with_capacity(domains.len());
    for it in domains {
        let refs = domain::parse_targets(&it.targets);
        let lives = upstream::find_targets(&refs).await;
        let target_list = refs
            .iter()
            .zip(lives)
            .map(|(target, live)| {
                let info = targets.get(&(target.target_type, target.id));
                let (state, message) = match (info, live) {
                    (None, _) => (3, Some("目标已被删除".to_string())),
                    (Some(info), _) if info.mode != 1 => (2, Some("目标不是TCP模式".to_string())),
                    (Some(_), Err(msg)) => (2, Some(msg.to_string())),
                    (Some(_), Ok(_)) => match health::get(target) {
                        Some(down) => (
                            1,
                            Some(format!(
                                "{}({}秒后重试)",
                                down.error,
                                down.until.saturating_sub(now as u64).div_ceil(1000)
                            )),
                        ),
                        None => (0, None),
                    },
                };
                model::TargetStatus {
                    type_name: if target.target_type == TARGET_NPC_TUNNEL { "隧道" } else { "端口转发" },
                    name: info.map(|it| it.name.clone()).unwrap_or_default(),
                    state,
                    message,
                }
            })
            .collect();
        list.push({

            //加载错误和端口监听错误(只有启用的域名才会监听端口)
            let mut errors = Vec::new();
            if it.is_enabled {
                if let Some(err) = entry_by_id.get(&it.id).and_then(|it| it.load_error.clone()) {
                    errors.push(err);
                }
                for port in [it.http_port, it.https_port].into_iter().flatten() {
                    if let Some(err) = listener::port_error(port as u16) {
                        errors.push(err);
                    }
                }
            }
            let cert_state = match (it.https_port, it.cert_expire_at) {
                (Some(_), Some(expire_at)) if expire_at <= now => 3,
                (Some(_), Some(expire_at)) if expire_at - now <= CERT_WARN_TIME => 2,
                (Some(_), Some(_)) => 1,
                _ => 0,
            };
            model::DomainList {
                id: it.id,
                domain: it.domain,
                lb_mode: it.lb_mode,
                targets: target_list,
                http_port: it.http_port,
                https_port: it.https_port,
                force_https: it.force_https,
                cert_expire_at: it.cert_expire_at.unwrap_or_default().date_format(),
                cert_state,
                is_enabled: it.is_enabled,
                error: (!errors.is_empty()).then(|| errors.join(";")),
                remark: it.remark,
            }
        });
    }
    list
}

/// 可以选择的转发目标(只有TCP模式的隧道和端口转发)
#[GET("/api/domain/targets")]
pub async fn targets() -> Vec<model::DomainTarget> {
    let mut ctx = lib_db::get_context();
    let mut list: Vec<(i64, i64, TargetInfo)> = select_targets(&mut ctx)
        .await
        .into_iter()
        .filter(|(_, it)| it.mode == 1)
        .map(|((target_type, id), it)| (target_type, id, it))
        .collect();
    list.sort_by(|a, b| (a.0, &a.2.name).cmp(&(b.0, &b.2.name)));
    list.into_iter()
        .map(|(target_type, id, it)| model::DomainTarget {
            value: format!("{}-{}", target_type, id),
            name: if target_type == TARGET_NPC_TUNNEL {
                format!("隧道: {}", it.name)
            } else {
                format!("端口转发: {}", it.name)
            },
        })
        .collect()
}

/// 域名解析详情
#[GET("/api/domain/detail")]
pub async fn detail(id: i64) -> Result<model::DomainDetail, BizError> {
    if id <= 0 {
        //新建时端口不填默认值,由用户自己填写
        return Ok(model::DomainDetail {
            targets: "[]".to_string(),
            lb_mode: domain::LB_RANDOM,
            request_headers: "[]".to_string(),
            ..Default::default()
        });
    }
    let mut ctx = lib_db::get_context();
    let Ok(it) = domain_dao::select_one(&mut ctx, id).await else {
        return Err(biz_error!("未找到域名解析信息"));
    };

    //证书包含的域名
    let cert_names = match (&it.cert_pem, &it.key_pem) {
        (Some(cert_pem), Some(key_pem)) => cert::parse(cert_pem, key_pem).map(|it| it.names.join(", ")).unwrap_or_default(),
        _ => String::new(),
    };
    Ok(model::DomainDetail {
        id: it.id,
        domain: it.domain,
        targets: serde_json::to_string(
            &domain::parse_targets(&it.targets)
                .iter()
                .map(|t| format!("{}-{}", t.target_type, t.id))
                .collect::<Vec<_>>(),
        )
        .unwrap(),
        lb_mode: it.lb_mode,
        http_port: it.http_port,
        https_port: it.https_port,
        force_https: if it.force_https { "1".to_string() } else { String::new() },
        has_cert: it.cert_pem.is_some() && it.key_pem.is_some(),
        cert_names,
        cert_expire_at: it.cert_expire_at.unwrap_or_default().date_format(),
        request_headers: it.request_headers.unwrap_or_else(|| "[]".to_string()),
        remark: it.remark,
        created_at: it.created_at.date_format(),
        is_enabled: if it.is_enabled { "开启" } else { "关闭" }.to_string(),
    })
}

/// 提交域名解析
#[POST("/api/domain/edit")]
pub async fn edit(form: form::DomainEdit) -> Result<(), BizError> {
    let mut ctx = lib_db::get_context();
    let mut domain = if form.id == 0 {
        Domain {
            is_enabled: true,
            ..Default::default()
        }
    } else {
        match domain_dao::select_one(&mut ctx, form.id).await {
            Ok(it) => it,
            Err(_) => return Err(biz_error!("未找到域名解析信息")),
        }
    };

    //域名
    let name = domain::normalize_domain(&form.domain);
    domain::check_domain(&name).map_err(|e| BizError::field("domain", &e))?;
    domain.domain = name;

    //转发目标
    let targets: Vec<TargetRef> =
        serde_json::from_str(&form.targets).map_err(|_| BizError::field("targets", "转发目标格式错误"))?;
    if targets.is_empty() {
        return Err(BizError::field("targets", "请至少选择一个转发目标"));
    }
    for (i, target) in targets.iter().enumerate() {
        if targets[..i].contains(target) {
            return Err(BizError::field("targets", &format!("第{}个目标和前面的重复了", i + 1)));
        }
        let mode = match target.target_type {
            TARGET_NPC_TUNNEL => npc_tunnel_dao::select_one(&mut ctx, target.id).await.map(|it| it.mode).ok(),
            TARGET_FORWARD => forward_dao::select_one(&mut ctx, target.id).await.map(|it| it.mode).ok(),
            _ => None,
        };
        match mode {
            None => return Err(BizError::field("targets", &format!("第{}个目标不存在，请重新选择", i + 1))),
            Some(mode) if mode != 1 => {
                return Err(BizError::field("targets", &format!("第{}个目标不是TCP模式，只能选择TCP模式的隧道或端口转发", i + 1)));
            }
            _ => {}
        }
    }
    if !(domain::LB_RANDOM..=domain::LB_LEAST_CONN).contains(&form.lb_mode) {
        return Err(BizError::field("lbMode", "请选择负载均衡模式"));
    }
    domain.targets = serde_json::to_string(&targets).unwrap();
    domain.lb_mode = form.lb_mode;

    //端口
    let http_port = form::parse_port(&form.http_port, "httpPort")?;
    let https_port = form::parse_port(&form.https_port, "httpsPort")?;
    if http_port.is_none() && https_port.is_none() {
        return Err(BizError::field("httpPort", "HTTP端口和HTTPS端口至少填写一个。"));
    }
    if http_port.is_some() && http_port == https_port {
        return Err(BizError::field("httpsPort", "HTTPS端口不能和HTTP端口相同。"));
    }
    if let Some(port) = http_port {
        port_check::check_domain_port(&mut ctx, port, false, domain.id, "httpPort").await?;
    }
    if let Some(port) = https_port {
        port_check::check_domain_port(&mut ctx, port, true, domain.id, "httpsPort").await?;
    }
    domain.http_port = http_port;
    domain.https_port = https_port;
    domain.force_https = http_port.is_some() && https_port.is_some() && form.force_https.as_deref() == Some("1");

    //证书: 没有重新上传时继续使用已上传的证书
    let cert_pem = non_empty(form.cert_pem).or(domain.cert_pem.take());
    let key_pem = non_empty(form.key_pem).or(domain.key_pem.take());
    if https_port.is_some() {
        let (Some(cert_pem), Some(key_pem)) = (&cert_pem, &key_pem) else {
            return Err(BizError::field("certPem", "使用HTTPS时必须上传证书和私钥。"));
        };
        let info = cert::parse(cert_pem, key_pem).map_err(|e| BizError::field("certPem", &e))?;
        if !cert::is_name_match(&info.names, &domain.domain) {
            return Err(BizError::field(
                "certPem",
                &format!("证书里不包含域名{}，证书包含的域名:{}", domain.domain, info.names.join(", ")),
            ));
        }
        if info.expire_at <= time_util::current_millis() as i64 {
            return Err(BizError::field("certPem", &format!("证书已经在{}过期了。", info.expire_at.date_format())));
        }
        domain.cert_expire_at = Some(info.expire_at);
    }
    domain.cert_pem = cert_pem;
    domain.key_pem = key_pem;

    //自定义请求头(忽略名称和值都没填的行)
    let configs: Vec<HeaderConfig> = match non_empty(form.request_headers) {
        Some(json) => serde_json::from_str(&json).map_err(|e| BizError::field("requestHeaders", &format!("请求头格式错误:{}", e)))?,
        None => Vec::new(),
    };
    let configs: Vec<HeaderConfig> = configs
        .into_iter()
        .filter(|it| !it.name.trim().is_empty() || !it.value.is_empty())
        .map(|it| HeaderConfig {
            name: it.name.trim().to_string(),
            value: it.value,
        })
        .collect();
    if let Err((index, msg)) = header_rule::compile(&configs) {
        return Err(BizError::field("requestHeaders", &format!("第{}行:{}", index + 1, msg)));
    }
    domain.request_headers = (!configs.is_empty()).then(|| serde_json::to_string(&configs).unwrap());
    domain.remark = form.remark;

    let result = if domain.id == 0 {
        domain_dao::insert(&mut ctx, &domain).await.map(|_| ())
    } else {
        domain_dao::update(&mut ctx, &domain).await.map(|_| ())
    };
    if let Err(e) = result {
        //sqlx的错误信息带有前缀,例如: error returned from database: (code: 2067) UNIQUE constraint failed: domain.domain
        if e.to_string().contains("UNIQUE constraint failed: domain.domain") {
            return Err(BizError::field("domain", "该域名已经配置过了。"));
        }
        return Err(biz_error!(e.to_string()));
    }
    reload().await
}

/// 删除域名解析
#[DELETE("/api/domain/delete")]
pub async fn delete(id: i64) -> Result<(), BizError> {
    if let Err(e) = domain_dao::delete(&mut lib_db::get_context(), id).await {
        return Err(biz_errorf!("删除失败:{}", e));
    }
    reload().await
}

/// 修改可用状态
#[PUT("/api/domain/toggle_enable")]
pub async fn toggle_enable(id: i64) -> Result<(), BizError> {
    let mut ctx = lib_db::get_context();
    let Ok(domain) = domain_dao::select_one(&mut ctx, id).await else {
        return Err(biz_error!("未找到域名解析信息"));
    };
    if let Err(e) = domain_dao::toggle_enable(&mut ctx, id, !domain.is_enabled).await {
        return Err(biz_errorf!("修改失败:{}", e));
    }
    reload().await
}

/// 预览自定义请求头替换变量后的结果
/// 请求头用当前访问后台的请求,客户端IP、端口等连接信息用示例值
/// - name 请求头名称
/// - value 请求头的值
/// - domain 域名
/// - is_https 是否按HTTPS访问计算
#[GET("/api/domain/preview_header")]
pub async fn preview_header(
    name: String,
    value: String,
    domain: String,
    is_https: bool,
    port: u16,
    headers: Ext<RequestHeaders>,
) -> model::HeaderPreview {
    let preview = |value: &str, error: Option<String>| model::HeaderPreview {
        value: value.to_string(),
        error,
    };
    if !name.trim().is_empty() {
        //检查名称是否允许修改
        let config = HeaderConfig {
            name: name.trim().to_string(),
            value: String::new(),
        };
        if let Err((_, e)) = header_rule::compile(&[config]) {
            return preview("", Some(e));
        }
    }
    if value.is_empty() {
        return preview("(删除这个请求头)", None);
    }
    let parts = match header_rule::parse_template(&value) {
        Ok(it) => it,
        Err(e) => return preview("", Some(e)),
    };
    let host = domain::normalize_domain(&domain);
    let mut headers = headers.into_inner().0;
    if !host.is_empty() {
        let host_header = match (is_https, port) {
            (true, 443) | (false, 80) => host.clone(),
            _ => format!("{}:{}", host, port),
        };
        if let Ok(it) = HeaderValue::from_str(&host_header) {
            headers.insert(HOST, it);
        }
    }
    let uri: Uri = "/path/page?a=1&b=2".parse().unwrap();
    let ctx = EvalContext {
        remote: "203.0.113.10:52311".parse().unwrap(),
        server_port: port,
        is_https,
        sni: is_https.then_some(host.as_str()),
        host: &host,
        method: &Method::GET,
        uri: &uri,
        version: Version::HTTP_11,
        headers: &headers,
        now: chrono::Local::now(),
        request_id: Default::default(),
    };
    let result = ctx.eval(&parts);
    if result.is_empty() {
        return preview("(结果为空，不发送这个请求头)", None);
    }
    preview(&result, None)
}

/// 重新加载域名配置
async fn reload() -> Result<(), BizError> {
    domain::reload().await.map_err(|e| biz_errorf!("加载域名配置失败:{:?}", e))
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|it| !it.trim().is_empty())
}

pub mod model {
    use serde::Serialize;

    #[derive(Debug, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct DomainList {
        pub id: i64,
        pub domain: String,

        /// 负载均衡模式
        pub lb_mode: i64,

        /// 转发目标和状态
        pub targets: Vec<TargetStatus>,
        pub http_port: Option<i64>,
        pub https_port: Option<i64>,
        pub force_https: bool,
        pub cert_expire_at: String,

        /// 证书状态 0:没有使用HTTPS 1:正常 2:快到期 3:已过期
        pub cert_state: i32,
        pub is_enabled: bool,
        pub error: Option<String>,
        pub remark: Option<String>,
    }

    #[derive(Debug, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct TargetStatus {
        /// 隧道或端口转发
        pub type_name: &'static str,
        pub name: String,

        /// 状态 0:正常 1:故障(暂停分配) 2:不可用(未启用、客户端不在线等) 3:已被删除
        pub state: i32,
        pub message: Option<String>,
    }

    #[derive(Debug, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct HeaderPreview {
        /// 替换变量后的结果
        pub value: String,

        /// 写法错误时的错误信息
        pub error: Option<String>,
    }

    #[derive(Debug, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct DomainTarget {
        /// 格式: 目标类型-目标ID
        pub value: String,
        pub name: String,
    }

    #[derive(Debug, Serialize, Default)]
    #[serde(rename_all = "camelCase")]
    pub struct DomainDetail {
        pub id: i64,
        pub domain: String,

        /// 转发目标(JSON数组),每一项格式: 目标类型-目标ID
        pub targets: String,

        /// 负载均衡模式
        pub lb_mode: i64,
        pub http_port: Option<i64>,
        pub https_port: Option<i64>,

        /// 勾选时为1
        pub force_https: String,

        /// 是否已经上传过证书
        pub has_cert: bool,

        /// 证书包含的域名
        pub cert_names: String,
        pub cert_expire_at: String,

        /// 自定义请求头(JSON数组)
        pub request_headers: String,
        pub remark: Option<String>,
        pub created_at: String,
        pub is_enabled: String,
    }
}
