use crate::dao::npc_dao::Npc;
use crate::dao::{npc_tunnel_dao, npc_dao, traffic_stats_dao};
use crate::extension::number::NumberExtension;
use crate::nps::nps_proxy::tcp_proxy;
use crate::web::biz_error::BizError;
use crate::web::form;
use crate::{biz_error, biz_errorf, nps};
use hyperoute_macro::{DELETE, GET, POST, PUT};
use rand::distr::{Alphanumeric, SampleString};
use std::collections::HashSet;
use validator::Validate;
use crate::nps::nps_client::nps_session;
use crate::web::apple_device;

/// 客户端列表
#[GET("/api/npc/list")]
pub async fn list() -> Vec<model::ClitentList> {
    let online_npc_set: HashSet<i64> = nps::NPC_LIVE_MAP
        .lock()
        .await
        .keys()
        .map(|it| it.clone())
        .collect(); //收集在线状态的客户端id
    let list = npc_dao::select_all(&mut lib_db::get_context())
        .await
        .unwrap_or_default()
        .into_iter()
        .rev()
        .map(|it| model::ClitentList {
            id: it.id,
            name: it.name,
            key: it.key,
            ip: it.ip.unwrap_or("未连接".to_string()),
            npc_version: it.npc_version.unwrap_or("未连接".to_string()),
            device: it.device.map_or("未连接".to_string(), |it| apple_device::display_name(&it)),
            is_enabled: it.is_enabled,
            in_len: it.in_len.data_size(),
            out_len: it.out_len.data_size(),
            is_online: online_npc_set.contains(&it.id),
        })
        .collect::<Vec<_>>();
    list
}

/// 获取客户端详情API
#[GET("/api/npc/detail")]
pub async fn detail(id: i64) -> Result<model::NpcDetail, BizError> {
    let detail = if id > 0 {
        let Ok(npc) = npc_dao::select_one(&mut lib_db::get_context(), id).await else {
            return Err(biz_error!("未找到穿透客户端信息"));
        };
        model::NpcDetail {
            id: npc.id,
            name: npc.name,
            version: npc.version,
            npc_version: npc.npc_version,
            key: npc.key,
            ip: npc.ip,
            device: npc.device.map(|it| apple_device::display_name(&it)),
            in_len: npc.in_len.data_size(),
            out_len: npc.out_len.data_size(),
            online_state: if nps::NPC_LIVE_MAP.lock().await.contains_key(&npc.id) {
                "在线".to_string()
            } else {
                "离线".to_string()
            },
            is_enabled: if npc.is_enabled {
                "开启"
            } else {
                "关闭"
            }
            .to_string(),
            last_login_date: npc.last_login_date.date_format(),
            created_at: npc.created_at.date_format(),
            updated_at: npc.updated_at.date_format(),
            remark: npc.remark,
        }
    } else {
        model::NpcDetail {
            key: Alphanumeric.sample_string(&mut rand::rng(), 32),
            ..Default::default()
        }
    };
    Ok(detail)
}

// 提交表单API
#[POST("/api/npc/edit")]
pub async fn edit(form: form::NpcEdit) -> Result<(), BizError> {
    if let Err(e) = form.validate() {
        //验证表单数据是否合法
        return Err(BizError::fields(e));
    }

    let mut ctx = lib_db::get_context();
    let mut npc = if form.id == 0 {
        Npc {
            is_enabled: true,
            ..Default::default()
        }
    } else {
        if let Ok(it) = npc_dao::select_one(&mut ctx, form.id).await {
            it
        } else {
            return Err(biz_error!("未找到穿透客户端信息"));
        }
    };

    npc.id = form.id;
    npc.name = form.name; //名称
    npc.version = form.version; //乐观排他用的版本号
    npc.key = form.key; //连接认证秘钥
    npc.remark = form.remark; //一些备注信息,错误信息等

    let mut err = None;
    if form.id == 0 {
        if let Err(e) = npc_dao::insert(&mut ctx, npc).await {
            err = Some(e);
        }
    } else {
        err = npc_dao::update(&mut ctx, npc).await.err();
    }
    if let Some(e) = err {
        let err_msg = e.to_string();
        if err_msg == "UNIQUE constraint failed: npc.key" {
            return Err(BizError::field("key", "该秘钥已被其他穿透客户端使用，请换一个秘钥。"));
        }
        return Err(biz_error!(e.to_string()));
    }

    //通知关闭该客户端会话
    nps_session::shutdown(form.id).await.unwrap();
    Ok(())
}

/// 通过id删除一个客户端
#[DELETE("/api/npc/delete")]
pub async fn delete(id: i64) -> Result<(), BizError> {
    //关闭客户端会话(先关会话,统计任务就不会再产生这个客户端的新数据)
    let _ = nps_session::shutdown(id).await;

    //关闭会话只是通知了隧道监听关闭,这里要等到该客户端下所有隧道监听真正停止
    let npc_tunnel_ids: Vec<i64> = nps::NPC_TUNNEL_LIVE_MAP
        .lock()
        .await
        .iter()
        .filter(|(_, npc_tunnel_live)| npc_tunnel_live.npc_id == id)
        .map(|(npc_tunnel_id, _)| *npc_tunnel_id)
        .collect();
    for npc_tunnel_id in npc_tunnel_ids {
        tcp_proxy::shutdown_by_npc_tunnel(npc_tunnel_id).await;
    }

    //移除还没写入数据库的流量统计缓存,否则删除后还会写入孤儿数据
    nps::nps_timer::INSERT_CACHE_LIST
        .lock()
        .await
        .retain(|it| it.npc_id != id);
    let mut ctx = lib_db::get_context();
    ctx.begin().await.unwrap();
    let rs = async {
        //删除客户端的流量统计(包含该客户端下所有隧道的流量统计)
        traffic_stats_dao::delete_by_npc_id(&mut ctx, id).await?;

        //删除客户端下的所有隧道
        npc_tunnel_dao::delete_by_npc_id(&mut ctx, id).await?;
        npc_dao::delete(&mut ctx, id).await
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
#[PUT("/api/npc/toggle_enable")]
pub async fn toggle_enable(id: i64) {
    let mut ctx = lib_db::get_context();
    let npc = npc_dao::select_one(&mut ctx, id).await.unwrap();
    let to = if npc.is_enabled {
        //关闭客户端
        nps_session::shutdown(id)
            .await
            .unwrap();
        false
    } else {
        true
    };
    npc_dao::toggle_enable(&mut ctx, id, to)
        .await
        .unwrap();
}

pub mod model {
    use serde::{Deserialize, Serialize};
    use validator::Validate;

    #[derive(Debug, Default, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct ClitentList {
        pub id: i64,
        pub name: String,
        pub key: String,
        pub ip: String,
        pub npc_version: String,

        // 最后一次连接的设备
        pub device: String,
        pub is_enabled: bool,
        pub in_len: String,
        pub out_len: String,
        pub is_online: bool,
    }

    // 客户端编辑信息
    #[derive(Debug, Default, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct NpcDetail {
        // id
        pub id: i64,

        // 名称
        pub name: String,

        // 乐观排他用的版本号
        pub version: i64,

        // 客户端版本
        pub npc_version: Option<String>,

        // 连接认证秘钥
        pub key: String,

        // ip地址
        pub ip: Option<String>,

        // 最后一次连接的设备
        pub device: Option<String>,

        // 入网流量
        pub in_len: String,

        // 出网流量
        pub out_len: String,

        // 在线状态
        pub online_state: String,

        // 启用状态
        pub is_enabled: String,

        // 最后一次连接时间
        pub last_login_date: String,

        // 创建时间
        pub created_at: String,

        // 最后一次更新时间
        pub updated_at: String,

        // 一些备注信息,错误信息等
        pub remark: Option<String>,
    }

}
