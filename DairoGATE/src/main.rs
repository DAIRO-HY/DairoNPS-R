// #![allow(warnings)] //忽略所有警告
mod application;
mod dao;
mod domain;
mod entity;
mod extension;
mod forward;
mod model;
mod nps;
mod nps_error;
mod proxy;
mod udp_relay;
mod util;
mod web;

use crate::extension::number::NumberExtension;
use crate::nps::nps_client;
use itertools::Itertools;
use sqlx::{Column, Executor, Statement, TypeInfo};

fn main() -> tokio::io::Result<()> {
    //兼容旧版本的环境变量,必须在启动tokio运行时(创建线程)之前执行
    //SAFETY: 这时还没有创建任何线程
    unsafe { application::apply_legacy_env() };
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(run())
}

async fn run() -> tokio::io::Result<()> {
    println!("{:?}", *application::ARGS);

    //数据保存目录不存在时创建
    if let Err(e) = std::fs::create_dir_all(&application::ARGS.data_dir) {
        eprintln!("-->创建数据保存目录:{}失败: {}", application::ARGS.data_dir, e);
        std::process::exit(1);
    }
    lib_db::init(&application::ARGS.data_dir).await;
    web::server::ready();

    //开启内网穿透监听
    nps_client::ready();

    //开启端口转发监听
    forward::read();

    //开启域名解析监听
    domain::ready();

    //开启正向代理监听
    proxy::ready();

    //等待程序推出
    application::SHUTDOWN_NOTIFY.notified().await;
    println!("-->即将退出");

    // 等待一段时间再退出确保监听端口都已经关闭
    tokio::time::sleep(tokio::time::Duration::from_secs(1)).await;
    println!("-->程序已退出");
    Ok(())
}
