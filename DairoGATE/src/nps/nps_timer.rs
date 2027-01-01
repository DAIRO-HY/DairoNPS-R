use crate::dao::traffic_stats_dao::TrafficStats;
use crate::dao::{npc_tunnel_dao, traffic_stats_dao, npc_dao, system_config_dao};
use crate::{application, nps};
use itertools::Itertools;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::LazyLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;
/// 一些定时任务
use tokio::time::sleep;
use lib_np_common::{head_flag, time_util};
use lib_np_common::data_io_len::{DataIOLen, PreDataIOLen};
use crate::nps::nps_client::nps_session;

//准备用来存入数据库的数据缓存，避免频繁操作数据库
pub static INSERT_CACHE_LIST: LazyLock<Mutex<Vec<TrafficStats>>> = LazyLock::new(|| Mutex::new(Vec::new()));

pub fn init() {
    //统计隧道数据总量
    tokio::spawn(npc_tunnel_collect_data());

    //关闭长时间没有心跳的客户端连接
    tokio::spawn(close_not_heart_npc());

    //超时连接池整理
    tokio::spawn(tcp_pool_timeout_check());

    //删除过期的流量数据
    tokio::spawn(delete_expired_traffic_stats());
}

/// 统计隧道数据总量
async fn npc_tunnel_collect_data() {
    //上一次统计到的隧道数据长度
    let mut pre_npc_tunnel_len_map: HashMap<i64, PreDataIOLen> = HashMap::new();

    // 记录距离上次统计间隔时间
    let mut pre_insert_time: u64 = 0;
    loop {
        sleep(Duration::from_millis(application::ARGS.data_collect_interval)).await;
        collect_data(
            &mut pre_npc_tunnel_len_map,
            &mut pre_insert_time,
        )
        .await
        .unwrap_or_else(|it| {
            //@这里应该写入日志文件，后续开发
            println!("数据统计出错：{:?}", it);
        });
    }
}

/// 收集流量数据
async fn collect_data(
    pre_npc_tunnel_len_map: &mut HashMap<i64, PreDataIOLen>,
    pre_insert_time: &mut u64,
) -> Result<(), sqlx::Error> {
    let mut insert_cache_list = INSERT_CACHE_LIST.lock().await;
    *pre_insert_time += application::ARGS.data_collect_interval;

    //当前时间戳
    let now = time_util::current_secs() as i64;
    let npc_tunnel_live_map = nps::NPC_TUNNEL_LIVE_MAP.lock().await;
    for (npc_tunnel_id, npc_tunnel_live) in npc_tunnel_live_map.iter() {
        let pre = pre_npc_tunnel_len_map
            .entry(*npc_tunnel_id)
            .or_insert_with(|| PreDataIOLen::new(&npc_tunnel_live.data_len, &npc_tunnel_live.start_len));
        if !pre.data_len.is_same(&npc_tunnel_live.data_len) {
            //监听重启过(编辑/切换/客户端重连),从本次监听的起点开始统计,否则会和上次监听的数据相减
            *pre = PreDataIOLen::new(&npc_tunnel_live.data_len, &npc_tunnel_live.start_len);
        }
        let pre_len = &mut pre.len;

        //每隔STATS_INTERVAL毫秒统计一次数据总量
        let current_data_io = npc_tunnel_live.data_len.load();
        if *pre_len == current_data_io {
            //如果数据总量没有变化，跳过
            // println!("-->数据总量没有变化，跳过");
            continue;
        }
        insert_cache_list.push(TrafficStats {
            forward_id:0,
            npc_id: npc_tunnel_live.npc_id,
            npc_tunnel_id: npc_tunnel_id.clone(),
            proxy_id: 0,
            date: now,
            in_len: (current_data_io.in_len - pre_len.in_len) as i64, //计算数据长度差
            out_len: (current_data_io.out_len - pre_len.out_len) as i64,
        });

        //更新上次统计数量
        *pre_len = current_data_io;
    }

    //移除已经停止监听的隧道
    pre_npc_tunnel_len_map.retain(|npc_tunnel_id, _| npc_tunnel_live_map.contains_key(npc_tunnel_id));
    drop(npc_tunnel_live_map);
    if *pre_insert_time > application::ARGS.data_collect_insert_interval {
        let mut ctx = lib_db::get_context();
        ctx.begin().await?;
        let rs: Result<(), sqlx::Error> = async {
            //批量循环插入数据
            for it in &*insert_cache_list {
                traffic_stats_dao::insert(&mut ctx, it).await?
            }

            //-------------------------------------统计隧道流量------------------------------------------
            //按隧道对应的本次变化数据大小
            let npc_tunnel_2_len = insert_cache_list
                .iter()
                .into_grouping_map_by(|it| it.npc_tunnel_id)
                .fold(DataIOLen::default(), |pre, _, it| {
                    DataIOLen::from(
                        pre.in_len + it.in_len as u64,
                        pre.out_len + it.out_len as u64,
                    )
                });
            for (npc_tunnel_id, data_len) in &npc_tunnel_2_len {
                npc_tunnel_dao::set_data_len(
                    &mut ctx,
                    *npc_tunnel_id,
                    data_len.in_len as i64,
                    data_len.out_len as i64,
                )
                .await?;
            }

            //-------------------------------------统计客户端流量------------------------------------------
            //按客户端对应的本次变化数据大小
            let client_2_len = insert_cache_list
                .iter()
                // .map(|it| (it.npc_id, it.npc_tunnel_id))
                .into_grouping_map_by(|it| it.npc_id)
                .fold(DataIOLen::default(), |pre, _, it| {
                    DataIOLen::from(
                        pre.in_len + it.in_len as u64,
                        pre.out_len + it.out_len as u64,
                    )
                });
            for (npc_id, data_len) in &client_2_len {
                npc_dao::set_data_len(
                    &mut ctx,
                    *npc_id,
                    data_len.in_len as i64,
                    data_len.out_len as i64,
                )
                .await?;
            }

            //-------------------------------------统计总流量------------------------------------------
            let total = client_2_len
                .into_iter()
                .fold(DataIOLen::default(), |pre, (_, it)| pre + it);
            system_config_dao::update_data_io(&mut ctx, total.in_len as i64, total.out_len as i64)
                .await?;

            Ok(())
        }
        .await;
        if let Err(e) = rs {
            ctx.rollback().await?;
            return Err(e);
        }
        ctx.commit().await?;
        insert_cache_list.clear();
        *pre_insert_time = 0;
        //println!("-->执行了一次统计")
    }
    Ok(())
}

/// 关闭长时间没有心跳的客户端连接
async fn close_not_heart_npc() {
    loop {
        sleep(Duration::from_millis(application::HEART_TIME * 2)).await;
        let now = time_util::current_millis();
        let not_heart_npc_id: Vec<i64> = nps::NPC_LIVE_MAP
            .lock()
            .await
            .iter()
            .filter_map(|(npc_id, it)| -> Option<i64> {
                //心跳时间可能是在取now之后写入的(比now大),直接相减会溢出,所以用saturating_sub
                if now.saturating_sub(it.heart_time.load(Ordering::Relaxed)) > application::HEART_TIME * 2 {
                    //指定时间内没有心跳
                    Some(npc_id.clone())
                } else {
                    None
                }
            })
            .collect();
        for it in not_heart_npc_id {
            let _ = nps_session::shutdown(it).await;
        }
    }
}

/// 超时连接池整理
async fn tcp_pool_timeout_check() {
    loop {
        sleep(Duration::from_millis(application::ARGS.recycle_pool_time_out / 2)).await;
        let now = time_util::current_millis();
        let mut npc_map = nps::NPC_LIVE_MAP.lock().await;

        //用来记录连接池被清空的客户端ID,用于请求创建新的连接池
        let mut empty_pool_npcs = Vec::new();
        for (npc_id, npc_live) in npc_map.iter_mut() {
            npc_live.tcp_pool.retain_mut(|it| {
                //连接池超过指定时间,关闭连接
                //连接可能是在取now之后加入连接池的(创建时间比now大),直接相减会溢出,所以用saturating_sub
                if now.saturating_sub(it.create_time) > application::ARGS.recycle_pool_time_out {
                    //连接池超过指定时间,关闭连接
                    return false;
                }
                return true;
            });
            if npc_live.tcp_pool.len() == 0 {
                //如果连接池被清空，则记录客户端ID,用于请求创建新的连接池,而不是直接在这里请求创建新的连接池,因为这里还持有连接池的锁,如果在这里请求创建新的连接池,可能会导致死锁
                empty_pool_npcs.push(*npc_id);
            }
        }
        drop(npc_map); //释放连接池锁

        //请求添加连接池
        for npc_id in empty_pool_npcs {
            nps_session::send_tcp_pool_request(
                npc_id,
                application::ARGS.add_pool_count
            )
                .await;
        }
    }
}

/// 删除过期的流量数据
async fn delete_expired_traffic_stats() {
    if application::ARGS.traffic_stats_expired <= 0{//无期限
        return;
    }
    loop {
        sleep(Duration::from_hours(1)).await;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let target_date = now.saturating_sub(application::ARGS.traffic_stats_expired);
        let _ = traffic_stats_dao::delete_expired(&mut lib_db::get_context(),target_date as i64).await;
    }
}
