use crate::dao::forward_dao::Forward;
use crate::dao::{forward_dao, traffic_stats_dao};
use crate::extension::number::NumberExtension;
use crate::web::biz_error::BizError;
use crate::web::{form, port_check};
use crate::{biz_error, biz_errorf, forward};
use hyperoute_macro::{DELETE, GET, POST, PUT};
use std::collections::HashMap;
use validator::Validate;

/// 端口转发列表
#[GET("/api/forward/list")]
pub async fn list() -> Vec<model::ForwardList> {
    let mut ctx = lib_db::get_context();
    let forward_id_name_map = forward_dao::select_all(&mut ctx)
        .await
        .unwrap_or_default()
        .into_iter()
        .rev()
        .map(|it| (it.id, it.name))
        .collect::<HashMap<_, _>>();
    let list = forward_dao::select_all(&mut ctx)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|it| model::ForwardList {
            id: it.id,
            name: it.name,
            mode: it.mode,
            server_port: it.server_port,
            target_port: it.target_port,
            is_enabled: it.is_enabled,
            in_len: it.in_len.data_size(),
            out_len: it.out_len.data_size(),
            error: it.error,
        })
        .collect::<Vec<_>>();
    list
}

/// 端口转发详情获取API
#[GET("/api/forward/detail")]
pub async fn detail(id: i64) -> Result<model::ForwardDetail, BizError> {
    let mut ctx = lib_db::get_context();
    let detail = if id > 0 {
        let Ok(npc_tunnel) = forward_dao::select_one(&mut ctx, id).await else {
            return Err(biz_error!("未找到隧道信息"));
        };
        model::ForwardDetail {
            id: npc_tunnel.id,
            name: npc_tunnel.name,
            mode: npc_tunnel.mode,
            server_port: npc_tunnel.server_port,
            target_port: npc_tunnel.target_port,
            remark: npc_tunnel.remark,
            created_at: npc_tunnel.created_at.date_format(),
            is_enabled: if npc_tunnel.is_enabled {
                "开启"
            } else {
                "关闭"
            }
            .to_string(),
            in_len: npc_tunnel.in_len.data_size(),
            out_len: npc_tunnel.out_len.data_size(),
        }
    } else {
        //新建时默认TCP
        model::ForwardDetail {
            mode: 1,
            ..model::ForwardDetail::default()
        }
    };
    Ok(detail)
}

// Edit 提交表单API
#[POST("/api/forward/edit")]
pub async fn edit(form: form::ForwardEdit) -> Result<(), BizError> {
    if let Err(e) = form.validate() {
        //验证表单数据是否合法
        return Err(BizError::fields(e));
    }
    let mut ctx = lib_db::get_context();
    let mut forward = if form.id == 0 {
        Forward {
            is_enabled: true,
            ..Default::default()
        }
    } else {
        if let Ok(it) = forward_dao::select_one(&mut ctx, form.id).await {
            it
        } else {
            return Err(biz_error!("未找到端口转发信息"));
        }
    };
    forward.id = form.id;
    forward.name = form.name;
    forward.mode = form.mode;
    forward.server_port = form::parse_port(&form.server_port, "serverPort")?;
    forward.target_port = form.target_port;
    forward.remark = form.remark;

    //检查端口是否已被占用
    if forward.mode != 1 && forward.mode != 2 {
        return Err(biz_error!("不支持的转发模式"));
    }
    port_check::check_port(&mut ctx, forward.mode, forward.server_port, 0, forward.id).await?;

    let mut err = None;
    if form.id == 0 {
        match forward_dao::insert(&mut ctx, &forward).await {
            Err(e) => err = Some(e),
            Ok(id) => forward.id = id,
        }
    } else {
        err = forward_dao::update(&mut ctx, &forward).await.err();
    }
    if let Some(e) = err {
        let err_msg = e.to_string();
        //sqlx的错误信息带有前缀,例如: error returned from database: (code: 2067) UNIQUE constraint failed: forward.name
        if err_msg.contains("UNIQUE constraint failed: forward.name") {
            return Err(BizError::field("name", "该名称已被其他端口转发使用，请换一个名称。"));
        }
        return Err(biz_error!(e.to_string()));
    }
    //先关闭正在运行的监听,否则从TCP改成UDP(或者反过来)时,原来的监听会一直存在
    forward::tcp_accept::shutdown(forward.id).await;
    if forward.is_enabled {
        forward::accept(forward);
    }
    Ok(())
}

/// 通过id删除一个端口转发
#[DELETE("/api/forward/delete")]
pub async fn delete(id: i64) -> Result<(), BizError> {
    //关闭端口转发监听(先关监听,统计任务就不会再产生这个端口转发的新数据)
    forward::tcp_accept::shutdown(id).await;

    //移除还没写入数据库的流量统计缓存,否则删除后还会写入孤儿数据
    forward::forward_timer::INSERT_CACHE_LIST
        .lock()
        .await
        .retain(|it| it.forward_id != id);
    let mut ctx = lib_db::get_context();
    ctx.begin().await.unwrap();
    let rs = async {
        forward_dao::delete(&mut ctx, id).await?;
        traffic_stats_dao::delete_by_forward_id(&mut ctx, id).await
    }
    .await;
    if let Err(e) = rs {
        let _ = ctx.rollback().await;
        return Err(biz_errorf!("删除失败:{}", e));
    }

    //提交事务
    let _ = ctx.commit().await;
    Ok(())
}

/// 修改可用状态
#[PUT("/api/forward/toggle_enable")]
pub async fn toggle_enable(id: i64) {
    let mut ctx = lib_db::get_context();
    let mut forward = forward_dao::select_one(&mut ctx, id).await.unwrap();
    forward_dao::toggle_enable(&mut ctx, id, !forward.is_enabled)
        .await
        .unwrap();
    if forward.is_enabled {
        //关闭端口转发监听
        forward::tcp_accept::shutdown(id).await;
    } else {
        forward.is_enabled = true;
        forward::accept(forward);
    };
}

pub mod model {
    use serde::{Deserialize, Serialize};
    use validator::Validate;

    #[derive(Debug, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct ForwardList {
        pub id: i64,
        pub name: String,
        pub mode: i64,
        pub server_port: Option<i64>,
        pub target_port: String,
        pub is_enabled: bool,
        pub in_len: String,
        pub out_len: String,
        pub error: Option<String>,
    }

    #[derive(Debug, Serialize, Default)]
    #[serde(rename_all = "camelCase")]
    pub struct ForwardDetail {
        pub id: i64,
        pub name: String,
        pub mode: i64,
        pub server_port: Option<i64>,
        pub target_port: String,
        pub remark: Option<String>,
        pub created_at: String,
        pub is_enabled: String,

        pub in_len: String,
        pub out_len: String,
    }

}
