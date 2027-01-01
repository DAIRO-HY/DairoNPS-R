pub mod nps_bridge;
pub mod nps_client;
pub mod nps_pool;
pub mod nps_proxy;
pub mod nps_timer;

use crate::nps::nps_pool::tcp_pool::TCPPool;
use dashmap::DashMap;
use itertools::Itertools;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::sync::Arc;
use std::sync::LazyLock;
use tokio::sync::mpsc::Sender;
use tokio::sync::{Mutex, Notify};
use lib_np_common::crypto::{InstanceId, Master};
use lib_np_common::data_io_len::{AtomicDataIOLen, DataIOLen};

/// 客户端连接池
pub static NPC_LIVE_MAP: LazyLock<Mutex<HashMap<i64, NpcLive>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// 隧道穿透信息
pub static NPC_TUNNEL_LIVE_MAP: LazyLock<Mutex<HashMap<i64, NpcTunnelLive>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// 正在通信的桥接信息
pub static NPC_TUNNEL_BRIDGING_MAP: LazyLock<DashMap<u64, TCPBridging>> =
    LazyLock::new(|| DashMap::new());

/// 隧道监听相关的连接信息
#[derive(Debug)]
pub struct NpcTunnelLive {
    /// 所属客户端ID
    pub npc_id: i64,

    /// 隧道模式 1:TCP 2:UDP
    pub mode: i64,

    /// 目标端口(ip:端口),域名访问时用来连接目标
    pub target_port: String,

    /// 当前流量总和
    pub data_len: AtomicDataIOLen,

    /// 监听开始时的流量总和(统计任务以此为起点计算增量)
    pub start_len: DataIOLen,

    /// 关闭通知
    pub closer: Arc<Notify>,

    /// 用来统计桥接数量，虽然bridger也可以统计桥接数量，但是当不统计数据流量时bridger将无效
    pub bridge_count: Arc<AtomicUsize>,
}

/// 穿透客户端监听相关的连接信息
pub struct NpcLive {
    /// 与客户端的tcp连接池
    pub tcp_pool: Vec<TCPPool>,

    /// 有新的连接加入连接池时的通知(用来唤醒正在等待连接池的代理连接)
    pub tcp_pool_notify: Arc<Notify>,

    /// 与客户端通信的消息发送器
    pub sender: Sender<Vec<u8>>,

    /// 最后一次收到客户端心跳时间
    pub heart_time: Arc<AtomicU64>,

    /// 关闭通知
    pub closer: Arc<Notify>,

    /// 本次会话的主密钥,用来认证加入连接池的连接,以及派生每条连接的密钥
    pub master: Master,

    /// 会话编号,每次登录都不一样
    pub session_id: u64,

    /// 客户端实例ID,用来区分是同一个客户端重连,还是其他客户端使用了同一个秘钥
    pub instance_id: InstanceId,
}

/// TCP桥接通信信息
#[derive(Debug,Clone)]
pub struct TCPBridging {
    /// 代理客户端ip地址
    pub ip: String,

    /// 隧道ID
    pub npc_tunnel_id: i64,

    /// 隧道模式 1:TCP 2:UDP(UDP时一个会话算一个桥接,ip为外部用户的ip:端口)
    pub mode: i64,

    /// 流量
    pub data_len: AtomicDataIOLen,

    /// 创建时间(毫秒)
    pub create_time: u64,

    /// 记录最后通信时间(毫秒)
    pub last_rw_time: Arc<AtomicU64>,

    ///关闭监听器
    pub closer: Arc<Notify>,
}
