use crate::dao::traffic_stats_dao::TrafficStats;
use crate::dao::{proxy_dao, system_config_dao, traffic_stats_dao};
use crate::{application, proxy};
use itertools::Itertools;
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::time::sleep;
use lib_np_common::data_io_len::{DataIOLen, PreDataIOLen};
use lib_np_common::time_util;

/// 准备用来存入数据库的数据缓存，避免频繁操作数据库
pub static INSERT_CACHE_LIST: LazyLock<Mutex<Vec<TrafficStats>>> =
    LazyLock::new(|| Mutex::new(Vec::new()));

/// 定时统计正向代理流量
pub fn init() {
    //统计正向代理数据总量
    tokio::spawn(collect_data_len());
}

/// 统计正向代理数据总量
async fn collect_data_len() {
    //上一次统计到的隧道数据长度
    let mut pre_len_map: HashMap<i64, PreDataIOLen> = HashMap::new();

    // 记录距离上次统计间隔时间
    let mut pre_insert_time: u64 = 0;
    loop {
        sleep(Duration::from_millis(application::ARGS.data_collect_interval)).await;
        collect_data(&mut pre_len_map, &mut pre_insert_time)
            .await
            .unwrap_or_else(|it| {
                //@这里应该写入日志文件，后续开发
                println!("数据统计出错：{:?}", it);
            });
    }
}

/// 收集流量数据
async fn collect_data(
    pre_len_map: &mut HashMap<i64, PreDataIOLen>,
    pre_insert_time: &mut u64,
) -> Result<(), sqlx::Error> {
    let mut insert_cache_list = INSERT_CACHE_LIST.lock().await;
    *pre_insert_time += application::ARGS.data_collect_interval;

    //当前时间戳
    let now = time_util::current_secs() as i64;
    let proxy_live_map = proxy::PROXY_LIVE_MAP.lock().await;
    for (proxy_id, proxy_live) in proxy_live_map.iter() {
        let pre = pre_len_map
            .entry(*proxy_id)
            .or_insert_with(|| PreDataIOLen::new(&proxy_live.data_len, &proxy_live.start_len));
        if !pre.data_len.is_same(&proxy_live.data_len) {
            //监听重启过(编辑/切换),从本次监听的起点开始统计,否则会和上次监听的数据相减
            *pre = PreDataIOLen::new(&proxy_live.data_len, &proxy_live.start_len);
        }
        let pre_len = &mut pre.len;

        //每隔STATS_INTERVAL毫秒统计一次数据总量
        let current_data_io = proxy_live.data_len.load();
        if *pre_len == current_data_io {
            //如果数据总量没有变化，跳过
            // println!("-->数据总量没有变化，跳过");
            continue;
        }
        insert_cache_list.push(TrafficStats {
            forward_id: 0,
            client_id: 0,
            channel_id: 0,
            proxy_id: *proxy_id,
            date: now,
            in_len: (current_data_io.in_len - pre_len.in_len) as i64, //计算数据长度差
            out_len: (current_data_io.out_len - pre_len.out_len) as i64,
        });

        //更新上次统计数量
        *pre_len = current_data_io;
    }

    //移除已经停止监听的正向代理
    pre_len_map.retain(|proxy_id, _| proxy_live_map.contains_key(proxy_id));
    drop(proxy_live_map);
    if *pre_insert_time > application::ARGS.data_collect_insert_interval {
        let mut ctx = lib_db::get_context();
        ctx.begin().await?;
        let rs: Result<(), sqlx::Error> = async {
            //批量循环插入数据
            for it in &*insert_cache_list {
                traffic_stats_dao::insert(&mut ctx, it).await?
            }

            //-------------------------------------统计正向代理流量------------------------------------------
            //按正向代理对应的本次变化数据大小
            let proxy_2_len = insert_cache_list
                .iter()
                .into_grouping_map_by(|it| it.proxy_id)
                .fold(DataIOLen::default(), |pre, _, it| {
                    DataIOLen::from(
                        pre.in_len + it.in_len as u64,
                        pre.out_len + it.out_len as u64,
                    )
                });
            for (proxy_id, data_len) in &proxy_2_len {
                proxy_dao::set_data_len(
                    &mut ctx,
                    *proxy_id,
                    data_len.in_len as i64,
                    data_len.out_len as i64,
                )
                .await?;
            }

            //-------------------------------------统计总流量------------------------------------------
            let total = insert_cache_list
                .iter()
                .map(|it|DataIOLen::from(it.in_len as u64,it.out_len as u64))
                .fold(DataIOLen::default(), |pre, it| pre + it);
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
    }
    Ok(())
}
