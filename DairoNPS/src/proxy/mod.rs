//! 正向代理(HTTP代理)
//!
//! 浏览器、Docker、Gradle等在代理设置里填写NPS的地址和端口后,由NPS代为访问目标网站
//! - HTTPS: 浏览器发送 CONNECT 域名:端口,NPS连接目标后两边直接转发加密数据
//! - HTTP: 浏览器发送完整网址的请求,NPS改写成普通请求后转发给目标
//! - 出口可以是NPS服务器本身,也可以是某个客户端(经过客户端所在的网络访问目标)

use crate::dao::proxy_dao::Proxy;
use crate::proxy::acl::Acl;
use dashmap::DashMap;
use lib_np_common::data_io_len::{AtomicDataIOLen, DataIOLen};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::sync::{Arc, LazyLock};
use tokio::sync::{Mutex, Notify};

pub mod accept;
pub mod acl;
pub mod handler;
pub mod log;
pub mod proxy_timer;

/// 正向代理的监听信息
pub static PROXY_LIVE_MAP: LazyLock<Mutex<HashMap<i64, ProxyLive>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// 正在通信的代理连接(一条到目标的连接算一个)
pub static PROXY_BRIDGING_MAP: LazyLock<DashMap<u64, ProxyBridging>> = LazyLock::new(DashMap::new);

/// 正向代理的监听信息
#[derive(Debug)]
pub struct ProxyLive {
    /// 当前流量总和
    pub data_len: AtomicDataIOLen,

    /// 监听开始时的流量总和(统计任务以此为起点计算增量)
    pub start_len: DataIOLen,

    /// 关闭通知
    pub closer: Arc<Notify>,

    /// 当前到目标的连接数
    pub bridge_count: Arc<AtomicUsize>,
}

/// 正在通信的代理连接
#[derive(Debug, Clone)]
pub struct ProxyBridging {
    /// 使用者的ip地址
    pub ip: String,

    /// 正向代理ID
    pub proxy_id: i64,

    /// 目标(域名:端口)
    pub target: String,

    /// 流量
    pub data_len: AtomicDataIOLen,

    /// 访问日志的id,没有记录日志时为None(日志列表里用来显示进行中的连接的实时流量)
    pub log_id: Option<i64>,

    /// 创建时间(毫秒)
    pub create_time: u64,

    /// 最后通信时间(毫秒)
    pub last_rw_time: Arc<AtomicU64>,

    /// 关闭通知
    pub closer: Arc<Notify>,
}

/// 正向代理的配置,开始监听时从数据库读取并解析好,每个连接直接使用
/// 修改配置时会重新监听,所以这里的配置不会变化
#[derive(Debug)]
pub struct ProxyConfig {
    pub id: i64,

    /// 出口 0:NPS服务器 大于0:客户端id
    pub exit_client_id: i64,

    /// 认证用户名和密码,没有设置时为None
    pub auth: Option<(String, String)>,

    /// 域名黑白名单
    pub acl: Acl,

    /// 禁止访问内网地址
    pub deny_private: bool,

    /// 是否记录访问日志
    pub log_enabled: bool,
}

impl ProxyConfig {
    /// 从数据库的正向代理信息生成配置
    pub fn from(proxy: &Proxy) -> Result<Self, String> {
        let username = proxy.username.as_deref().unwrap_or_default();
        let password = proxy.password.as_deref().unwrap_or_default();
        let auth = if username.is_empty() && password.is_empty() {
            None
        } else {
            Some((username.to_string(), password.to_string()))
        };
        Ok(Self {
            id: proxy.id,
            exit_client_id: proxy.exit_client_id,
            auth,
            acl: Acl::parse(proxy.acl_mode, proxy.acl_list.as_deref().unwrap_or_default())?,
            deny_private: proxy.deny_private,
            log_enabled: proxy.log_enabled,
        })
    }
}

/// 开启所有正向代理的监听,并启动流量统计和日志任务
pub fn ready() {
    proxy_timer::init();
    tokio::spawn(async {
        //先初始化日志(确定日志id的起点),再开始监听
        log::init().await;
        if let Err(e) = accept::ready().await {
            eprintln!("监听正向代理发生了错误:{:?}", e);
        }
    });
}
