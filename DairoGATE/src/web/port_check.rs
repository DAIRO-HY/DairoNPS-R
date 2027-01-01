use crate::{application, biz_errorf};
use crate::dao::{npc_tunnel_dao, domain_dao, forward_dao, proxy_dao};
use crate::web::biz_error::BizError;
use sqlx_context::DbContext;

/// 隧道模式:TCP
const MODE_TCP: i64 = 1;

/// 隧道模式:UDP
const MODE_UDP: i64 = 2;

/// 检查隧道或端口转发的端口是否已被占用
/// - mode 1:TCP 2:UDP
/// - port 端口,TCP模式可以不填(只通过域名访问)
/// - exclude_npc_tunnel_id 排除的隧道id(编辑隧道时排除自己)
/// - exclude_forward_id 排除的端口转发id(编辑端口转发时排除自己)
pub async fn check_port(
    ctx: &mut DbContext,
    mode: i64,
    port: Option<i64>,
    exclude_npc_tunnel_id: i64,
    exclude_forward_id: i64,
) -> Result<(), BizError> {
    match (mode, port) {
        (MODE_TCP, None) => Ok(()),
        (MODE_TCP, Some(port)) => check_tcp_port(ctx, port, exclude_npc_tunnel_id, exclude_forward_id, 0).await,
        (MODE_UDP, None) => Err(port_error("UDP协议里没有域名，只能通过端口访问，请填写端口。")),
        (MODE_UDP, Some(port)) => check_udp_port(ctx, port, exclude_npc_tunnel_id, exclude_forward_id).await,
        _ => Err(biz_errorf!("不支持的模式:{}", mode)),
    }
}

/// 检查正向代理的端口是否已被占用
/// - exclude_proxy_id 排除的正向代理id(编辑正向代理时排除自己)
pub async fn check_proxy_port(ctx: &mut DbContext, port: i64, exclude_proxy_id: i64) -> Result<(), BizError> {
    check_tcp_port(ctx, port, 0, 0, exclude_proxy_id).await
}

/// 检查域名解析的端口是否可以使用
/// 多个域名可以共用同一个端口(按域名区分),但同一个端口只能用于一种协议(HTTP或HTTPS)
/// - is_https 这个端口是否用作HTTPS端口
/// - exclude_domain_id 排除的域名id(编辑域名时排除自己)
/// - field 端口输入框的字段名
pub async fn check_domain_port(
    ctx: &mut DbContext,
    port: i64,
    is_https: bool,
    exclude_domain_id: i64,
    field: &str,
) -> Result<(), BizError> {
    let error = |msg: &str| BizError::field(field, msg);
    if !(1..=65535).contains(&port) {
        return Err(error("端口必须在1~65535之间。"));
    }
    let args = &application::ARGS;
    if port == args.web_port as i64 || port == args.tcp_port as i64 {
        return Err(error("该端口已被系统占用，请换一个端口。"));
    }
    if npc_tunnel_dao::count_by_server_port(ctx, port, MODE_TCP, 0).await.map_err(db_error)? > 0 {
        return Err(error("该端口已被TCP隧道占用，请换一个端口。"));
    }
    if forward_dao::count_by_server_port(ctx, port, MODE_TCP, 0).await.map_err(db_error)? > 0 {
        return Err(error("该端口已被TCP端口转发占用，请换一个端口。"));
    }
    if proxy_dao::count_by_server_port(ctx, port, 0).await.map_err(db_error)? > 0 {
        return Err(error("该端口已被正向代理占用，请换一个端口。"));
    }

    //同一个端口已经被其他域名用作另一种协议
    if is_https {
        if domain_dao::count_by_http_port(ctx, port, exclude_domain_id).await.map_err(db_error)? > 0 {
            return Err(error("该端口已被其他域名用作HTTP端口，同一个端口只能用于一种协议。"));
        }
    } else if domain_dao::count_by_https_port(ctx, port, exclude_domain_id).await.map_err(db_error)? > 0 {
        return Err(error("该端口已被其他域名用作HTTPS端口，同一个端口只能用于一种协议。"));
    }
    Ok(())
}

/// 检查TCP端口是否已被占用(系统端口、TCP隧道、TCP端口转发、正向代理、域名解析)
async fn check_tcp_port(
    ctx: &mut DbContext,
    port: i64,
    exclude_npc_tunnel_id: i64,
    exclude_forward_id: i64,
    exclude_proxy_id: i64,
) -> Result<(), BizError> {
    check_range(port)?;
    let args = &application::ARGS;
    if port == args.web_port as i64 || port == args.tcp_port as i64 {
        return Err(port_error("该端口已被系统占用，请换一个端口。"));
    }
    if npc_tunnel_dao::count_by_server_port(ctx, port, MODE_TCP, exclude_npc_tunnel_id).await.map_err(db_error)? > 0 {
        return Err(port_error("该端口已被其他隧道占用，请换一个端口。"));
    }
    if forward_dao::count_by_server_port(ctx, port, MODE_TCP, exclude_forward_id).await.map_err(db_error)? > 0 {
        return Err(port_error("该端口已被其他端口转发占用，请换一个端口。"));
    }
    if proxy_dao::count_by_server_port(ctx, port, exclude_proxy_id).await.map_err(db_error)? > 0 {
        return Err(port_error("该端口已被正向代理占用，请换一个端口。"));
    }
    let domain_count = domain_dao::count_by_http_port(ctx, port, 0).await.map_err(db_error)?
        + domain_dao::count_by_https_port(ctx, port, 0).await.map_err(db_error)?;
    if domain_count > 0 {
        return Err(port_error("该端口已被域名解析占用，请换一个端口。"));
    }
    Ok(())
}

/// 检查UDP端口是否已被占用(UDP隧道、UDP端口转发),UDP和TCP是两套独立的端口,同一个端口号可以同时使用
async fn check_udp_port(
    ctx: &mut DbContext,
    port: i64,
    exclude_npc_tunnel_id: i64,
    exclude_forward_id: i64,
) -> Result<(), BizError> {
    check_range(port)?;
    if npc_tunnel_dao::count_by_server_port(ctx, port, MODE_UDP, exclude_npc_tunnel_id).await.map_err(db_error)? > 0 {
        return Err(port_error("该端口已被其他隧道占用，请换一个端口。"));
    }
    if forward_dao::count_by_server_port(ctx, port, MODE_UDP, exclude_forward_id).await.map_err(db_error)? > 0 {
        return Err(port_error("该端口已被其他端口转发占用，请换一个端口。"));
    }
    Ok(())
}

/// 检查端口范围是否合法
fn check_range(port: i64) -> Result<(), BizError> {
    if !(1..=65535).contains(&port) {
        return Err(port_error("端口必须在1~65535之间。"));
    }
    Ok(())
}

/// 端口字段的错误信息
fn port_error(msg: &str) -> BizError {
    BizError::field("serverPort", msg)
}

/// 数据库查询失败的错误信息
fn db_error(e: sqlx::Error) -> BizError {
    biz_errorf!("检查端口占用失败:{}", e)
}
