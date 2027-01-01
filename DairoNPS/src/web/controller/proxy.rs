use crate::dao::proxy_dao::Proxy;
use crate::dao::{client_dao, proxy_dao, traffic_stats_dao};
use crate::extension::number::NumberExtension;
use crate::proxy::acl::Acl;
use crate::proxy::{accept, log, proxy_timer, PROXY_BRIDGING_MAP, PROXY_LIVE_MAP};
use crate::web::biz_error::BizError;
use crate::web::{form, port_check};
use crate::{biz_error, biz_errorf, nps};
use hyperoute_core::Query;
use hyperoute_macro::{DELETE, GET, POST, PUT};
use sqlx::{QueryBuilder, Row, Sqlite};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use validator::Validate;

/// 日志每页最多条数
const MAX_PAGE_SIZE: i64 = 200;

/// 正向代理列表
#[GET("/api/proxy/list")]
pub async fn list() -> Vec<model::ProxyList> {
    let mut ctx = lib_db::get_context();
    let client_name_map: HashMap<i64, String> = client_dao::select_all(&mut ctx)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|it| (it.id, it.name))
        .collect();
    let online_client_ids: Vec<i64> = nps::CLIENT_LIVE_MAP.lock().await.keys().copied().collect();
    let conn_count_map: HashMap<i64, usize> = PROXY_LIVE_MAP
        .lock()
        .await
        .iter()
        .map(|(id, live)| (*id, live.bridge_count.load(Ordering::Relaxed)))
        .collect();
    proxy_dao::select_all(&mut ctx)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|it| {
            let (exit_name, exit_online) = exit_info(it.exit_client_id, &client_name_map, &online_client_ids);
            model::ProxyList {
                id: it.id,
                name: it.name,
                server_port: it.server_port,
                exit_client_id: it.exit_client_id,
                exit_name,
                exit_online,
                has_auth: it.username.as_deref().is_some_and(|u| !u.is_empty()),
                acl_mode: it.acl_mode,
                log_enabled: it.log_enabled,
                is_enabled: it.is_enabled,
                in_len: it.in_len.data_size(),
                out_len: it.out_len.data_size(),
                conn_count: conn_count_map.get(&it.id).copied().unwrap_or_default(),
                error: it.error,
            }
        })
        .collect()
}

/// 出口的名称和在线状态
fn exit_info(exit_client_id: i64, client_name_map: &HashMap<i64, String>, online: &[i64]) -> (String, bool) {
    if exit_client_id == 0 {
        return ("NPS服务器".to_string(), true);
    }
    match client_name_map.get(&exit_client_id) {
        Some(name) => (format!("客户端：{}", name), online.contains(&exit_client_id)),
        None => ("客户端已被删除".to_string(), false),
    }
}

/// 正向代理详情
#[GET("/api/proxy/detail")]
pub async fn detail(id: i64) -> Result<model::ProxyDetail, BizError> {
    if id == 0 {
        //新建时的默认值
        return Ok(model::ProxyDetail {
            deny_private: true,
            log_days: 7,
            ..Default::default()
        });
    }
    let Ok(it) = proxy_dao::select_one(&mut lib_db::get_context(), id).await else {
        return Err(biz_error!("未找到正向代理信息"));
    };
    Ok(model::ProxyDetail {
        id: it.id,
        name: it.name,
        server_port: Some(it.server_port),
        exit_client_id: it.exit_client_id,
        username: it.username,
        password: it.password,
        acl_mode: it.acl_mode,
        acl_list: it.acl_list,
        deny_private: it.deny_private,
        log_enabled: it.log_enabled,
        log_days: it.log_days,
        remark: it.remark,
        created_at: it.created_at.date_format(),
        is_enabled: if it.is_enabled { "开启" } else { "关闭" }.to_string(),
        in_len: it.in_len.data_size(),
        out_len: it.out_len.data_size(),
    })
}

/// 添加或修改正向代理
#[POST("/api/proxy/edit")]
pub async fn edit(form: form::ProxyEdit) -> Result<(), BizError> {
    if let Err(e) = form.validate() {
        return Err(BizError::fields(e));
    }
    let mut ctx = lib_db::get_context();
    let mut proxy = if form.id == 0 {
        Proxy {
            is_enabled: true,
            ..Default::default()
        }
    } else {
        match proxy_dao::select_one(&mut ctx, form.id).await {
            Ok(it) => it,
            Err(_) => return Err(biz_error!("未找到正向代理信息")),
        }
    };
    let Some(server_port) = form::parse_port(&form.server_port, "serverPort")? else {
        return Err(BizError::field("serverPort", "请填写端口。"));
    };
    port_check::check_proxy_port(&mut ctx, server_port, form.id).await?;

    //认证信息: 用户名和密码要么都填,要么都不填
    let username = form.username.map(|it| it.trim().to_string()).filter(|it| !it.is_empty());
    let password = form.password.filter(|it| !it.is_empty());
    match (&username, &password) {
        (Some(_), None) => return Err(BizError::field("password", "填写了用户名时必须填写密码。")),
        (None, Some(_)) => return Err(BizError::field("username", "填写了密码时必须填写用户名。")),
        (Some(u), Some(_)) if u.contains(':') => {
            return Err(BizError::field("username", "用户名不能包含冒号。"));
        }
        _ => {}
    }

    //出口客户端
    if form.exit_client_id > 0 && client_dao::select_one(&mut ctx, form.exit_client_id).await.is_err() {
        return Err(BizError::field("exitClientId", "选择的客户端不存在。"));
    }

    //黑白名单
    let acl_list = form.acl_list.unwrap_or_default().replace("\r\n", "\n");
    if let Err(msg) = Acl::parse(form.acl_mode, &acl_list) {
        return Err(BizError::field("aclList", &msg));
    }

    proxy.id = form.id;
    proxy.name = form.name;
    proxy.server_port = server_port;
    proxy.exit_client_id = form.exit_client_id.max(0);
    proxy.username = username;
    proxy.password = password;
    proxy.acl_mode = form.acl_mode;
    proxy.acl_list = Some(acl_list).filter(|it| !it.trim().is_empty());
    proxy.deny_private = form.deny_private;
    proxy.log_enabled = form.log_enabled;
    proxy.log_days = form.log_days;
    proxy.remark = form.remark;

    let result = if form.id == 0 {
        proxy_dao::insert(&mut ctx, &proxy).await.map(|id| proxy.id = id)
    } else {
        proxy_dao::update(&mut ctx, &proxy).await.map(|_| ())
    };
    if let Err(e) = result {
        if e.to_string().contains("UNIQUE constraint failed: proxy.name") {
            return Err(BizError::field("name", "该名称已被其他正向代理使用，请换一个名称。"));
        }
        return Err(biz_error!(e.to_string()));
    }

    //重新监听,让新配置生效
    accept::shutdown(proxy.id).await;
    if proxy.is_enabled {
        accept::accept_proxy(proxy);
    }
    Ok(())
}

/// 删除正向代理
#[DELETE("/api/proxy/delete")]
pub async fn delete(id: i64) -> Result<(), BizError> {
    //先关闭监听,统计任务就不会再产生这个正向代理的新数据
    accept::shutdown(id).await;

    //移除还没写入数据库的流量统计缓存,否则删除后还会写入孤儿数据
    proxy_timer::INSERT_CACHE_LIST.lock().await.retain(|it| it.proxy_id != id);
    let mut ctx = lib_db::get_context();
    ctx.begin().await.map_err(|e| biz_errorf!("删除失败:{}", e))?;
    let rs = async {
        proxy_dao::delete(&mut ctx, id).await?;
        traffic_stats_dao::delete_by_proxy_id(&mut ctx, id).await
    }
    .await;
    if let Err(e) = rs {
        let _ = ctx.rollback().await;
        return Err(biz_errorf!("删除失败:{}", e));
    }
    let _ = ctx.commit().await;

    //日志可能很多,放在事务外面删除
    if let Err(e) = log::delete_by_proxy(id).await {
        return Err(biz_errorf!("删除访问日志失败:{}", e));
    }
    Ok(())
}

/// 启用或停用
#[PUT("/api/proxy/toggle_enable")]
pub async fn toggle_enable(id: i64) -> Result<(), BizError> {
    let mut ctx = lib_db::get_context();
    let Ok(mut proxy) = proxy_dao::select_one(&mut ctx, id).await else {
        return Err(biz_error!("未找到正向代理信息"));
    };
    proxy_dao::toggle_enable(&mut ctx, id, !proxy.is_enabled)
        .await
        .map_err(|e| biz_errorf!("修改失败:{}", e))?;
    if proxy.is_enabled {
        accept::shutdown(id).await;
    } else {
        proxy.is_enabled = true;
        accept::accept_proxy(proxy);
    }
    Ok(())
}

/// 按查询条件拼接where条件
fn push_log_where(builder: &mut QueryBuilder<'_, Sqlite>, q: &model::LogQuery) {
    builder.push(" where proxy_id = ").push_bind(q.proxy_id);
    if q.start_time > 0 {
        builder.push(" and start_at >= ").push_bind(q.start_time);
    }
    if q.end_time > 0 {
        builder.push(" and start_at <= ").push_bind(q.end_time);
    }
    let host = q.host.trim().to_ascii_lowercase();
    if !host.is_empty() {
        builder.push(" and instr(host, ").push_bind(host).push(") > 0");
    }
    let ip = q.ip.trim().to_string();
    if !ip.is_empty() {
        builder.push(" and ip = ").push_bind(ip);
    }
    if let Ok(result) = q.result.trim().parse::<i64>() {
        builder.push(" and result = ").push_bind(result);
    }
}

/// 访问日志列表(分页)
#[GET("/api/proxy/log_list")]
pub async fn log_list(q: Query<model::LogQuery>) -> Result<model::LogPage, BizError> {
    let q = q.into_inner();
    let pool = lib_db::get();
    let db_error = |e: sqlx::Error| biz_errorf!("查询日志失败:{}", e);

    let mut count = QueryBuilder::<Sqlite>::new("select count(*) from proxy_log");
    push_log_where(&mut count, &q);
    let total: i64 = count.build_query_scalar().fetch_one(&pool).await.map_err(db_error)?;

    let page_size = q.page_size.clamp(1, MAX_PAGE_SIZE);
    let page = q.page.max(1);
    let mut select = QueryBuilder::<Sqlite>::new(
        "select id, start_at, duration, ip, username, method, host, port, result, error, in_len, out_len from proxy_log",
    );
    push_log_where(&mut select, &q);
    select
        .push(" order by start_at desc, id desc limit ")
        .push_bind(page_size)
        .push(" offset ")
        .push_bind((page - 1) * page_size);
    let rows = select.build().fetch_all(&pool).await.map_err(db_error)?;

    //进行中的连接,流量和持续时间从内存里取实时的值
    let now = lib_np_common::time_util::current_millis() as i64;
    let live_len: HashMap<i64, (i64, i64)> = PROXY_BRIDGING_MAP
        .iter()
        .filter_map(|it| {
            let len = it.data_len.load();
            it.log_id.map(|id| (id, (len.in_len as i64, len.out_len as i64)))
        })
        .collect();
    let list = rows
        .into_iter()
        .map(|row| {
            let id: i64 = row.get("id");
            let host: String = row.get("host");
            let port: i64 = row.get("port");
            let result: i64 = row.get("result");
            let start_at: i64 = row.get("start_at");
            let mut duration: i64 = row.get("duration");
            let mut in_len: i64 = row.get("in_len");
            let mut out_len: i64 = row.get("out_len");
            if result == log::RESULT_ACTIVE {
                duration = (now - start_at).max(0);
                if let Some((i, o)) = live_len.get(&id) {
                    in_len = *i;
                    out_len = *o;
                }
            }
            model::LogItem {
                time: start_at.date_format(),
                duration: format_duration(duration),
                ip: row.get("ip"),
                username: row.get("username"),
                method: row.get("method"),
                target: if host.contains(':') { format!("[{}]:{}", host, port) } else { format!("{}:{}", host, port) },
                result,
                result_name: result_name(result),
                error: row.get("error"),
                in_len: in_len.data_size(),
                out_len: out_len.data_size(),
            }
        })
        .collect();
    Ok(model::LogPage { total, list })
}

/// 访问最多的域名
#[GET("/api/proxy/log_top")]
pub async fn log_top(q: Query<model::LogQuery>) -> Result<Vec<model::TopHost>, BizError> {
    let q = q.into_inner();
    let mut select = QueryBuilder::<Sqlite>::new(
        "select host, count(*) as cnt, sum(in_len + out_len) as data_len, sum(case when result in (0, 1) then 0 else 1 end) as denied from proxy_log",
    );
    push_log_where(&mut select, &q);
    select.push(" group by host order by cnt desc limit 20");
    let rows = select
        .build()
        .fetch_all(&lib_db::get())
        .await
        .map_err(|e| biz_errorf!("查询日志失败:{}", e))?;
    Ok(rows
        .into_iter()
        .map(|row| model::TopHost {
            host: row.get("host"),
            count: row.get("cnt"),
            denied: row.get("denied"),
            data_len: row.get::<i64, _>("data_len").data_size(),
        })
        .collect())
}

/// 清空访问日志
#[DELETE("/api/proxy/log_clear")]
pub async fn log_clear(proxy_id: i64) -> Result<(), BizError> {
    log::delete_by_proxy(proxy_id).await.map_err(|e| biz_errorf!("清空日志失败:{}", e))
}

/// 日志结果的名称
fn result_name(result: i64) -> &'static str {
    match result {
        log::RESULT_ACTIVE => "进行中",
        log::RESULT_OK => "成功",
        log::RESULT_ACL_DENIED => "黑白名单拒绝",
        log::RESULT_AUTH_FAILED => "认证失败",
        log::RESULT_CONNECT_FAILED => "连接失败",
        log::RESULT_PRIVATE_DENIED => "禁止访问内网",
        _ => "未知",
    }
}

/// 持续时间显示: 毫秒、秒、分:秒、时:分:秒
fn format_duration(millis: i64) -> String {
    if millis < 1000 {
        return format!("{}ms", millis);
    }
    if millis < 60_000 {
        return format!("{:.1}s", millis as f64 / 1000.0);
    }
    millis.time_format()
}

pub mod model {
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct ProxyList {
        pub id: i64,
        pub name: String,
        pub server_port: i64,
        pub exit_client_id: i64,
        pub exit_name: String,
        pub exit_online: bool,
        pub has_auth: bool,
        pub acl_mode: i64,
        pub log_enabled: bool,
        pub is_enabled: bool,
        pub in_len: String,
        pub out_len: String,
        pub conn_count: usize,
        pub error: Option<String>,
    }

    #[derive(Debug, Serialize, Default)]
    #[serde(rename_all = "camelCase")]
    pub struct ProxyDetail {
        pub id: i64,
        pub name: String,
        pub server_port: Option<i64>,
        pub exit_client_id: i64,
        pub username: Option<String>,
        pub password: Option<String>,
        pub acl_mode: i64,
        pub acl_list: Option<String>,
        pub deny_private: bool,
        pub log_enabled: bool,
        pub log_days: i64,
        pub remark: Option<String>,
        pub created_at: String,
        pub is_enabled: String,
        pub in_len: String,
        pub out_len: String,
    }

    /// 日志查询条件
    #[derive(Debug, Clone, Default, Deserialize)]
    #[serde(rename_all = "camelCase", default)]
    pub struct LogQuery {
        pub proxy_id: i64,

        /// 开始时间(毫秒),0表示不限
        pub start_time: i64,

        /// 结束时间(毫秒),0表示不限
        pub end_time: i64,

        /// 域名关键字
        pub host: String,

        /// 使用者ip
        pub ip: String,

        /// 结果,空表示全部(0表示进行中)
        pub result: String,
        pub page: i64,
        pub page_size: i64,
    }

    #[derive(Debug, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct LogPage {
        pub total: i64,
        pub list: Vec<LogItem>,
    }

    #[derive(Debug, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct LogItem {
        pub time: String,
        pub duration: String,
        pub ip: String,
        pub username: Option<String>,
        pub method: String,
        pub target: String,
        pub result: i64,
        pub result_name: &'static str,
        pub error: Option<String>,
        pub in_len: String,
        pub out_len: String,
    }

    #[derive(Debug, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct TopHost {
        pub host: String,
        pub count: i64,
        pub denied: i64,
        pub data_len: String,
    }
}
