//! 域名解析: 按域名把HTTP/HTTPS请求转发到隧道或端口转发
//!
//! - 所有启用的域名配置在启动时加载到内存(证书、请求头规则都提前解析好),连接和请求进来时只读内存,不访问数据库
//! - 后台修改域名配置后重新生成整张配置表并整体替换,正在处理的请求继续使用旧配置
//! - 端口监听按端口号管理,多个域名可以共用一个端口

pub mod cert;
pub mod header_rule;
pub mod health;
pub mod listener;
pub mod proxy;
pub mod upstream;

use crate::dao::domain_dao;
use crate::dao::domain_dao::Domain;
use crate::nps_error::NpsError;
use arc_swap::ArcSwap;
use header_rule::HeaderRule;
use rustls::sign::CertifiedKey;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};
use tokio::sync::{Mutex, Notify};

/// 转发目标类型:隧道
pub const TARGET_NPC_TUNNEL: i64 = 1;

/// 转发目标类型:端口转发
pub const TARGET_FORWARD: i64 = 2;

/// 负载均衡:随机
pub const LB_RANDOM: i64 = 1;

/// 负载均衡:轮询(按列表顺序一个接一个分配)
pub const LB_ROUND_ROBIN: i64 = 2;

/// 负载均衡:主备(总是使用列表里第一个可用的目标)
pub const LB_FAILOVER: i64 = 3;

/// 负载均衡:IP哈希(同一个访问者IP总是分到同一个目标)
pub const LB_IP_HASH: i64 = 4;

/// 负载均衡:最少连接(分给当前连接数最少的目标)
pub const LB_LEAST_CONN: i64 = 5;

/// 一个转发目标
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TargetRef {
    /// 转发目标类型 1:隧道 2:端口转发
    #[serde(rename = "type")]
    pub target_type: i64,

    /// 隧道ID或端口转发ID
    pub id: i64,
}

/// 解析数据库里保存的转发目标(JSON)
pub fn parse_targets(json: &str) -> Vec<TargetRef> {
    serde_json::from_str(json).unwrap_or_default()
}

/// 内存里的域名配置表
pub static DOMAIN_TABLE: LazyLock<ArcSwap<DomainTable>> = LazyLock::new(|| ArcSwap::from_pointee(DomainTable::default()));

/// 防止同时重新加载配置
static RELOAD_LOCK: Mutex<()> = Mutex::const_new(());

/// 域名配置表
#[derive(Default)]
pub struct DomainTable {
    /// 域名(小写) -> 配置
    pub by_domain: HashMap<String, Arc<DomainEntry>>,
}

/// 一条域名的配置
pub struct DomainEntry {
    pub id: i64,

    /// 域名(小写)
    pub domain: String,

    /// 转发目标(按页面上的顺序)
    pub targets: Vec<TargetRef>,

    /// 负载均衡模式
    pub lb_mode: i64,

    /// 轮询模式下一次从哪个目标开始
    pub round_robin_next: AtomicUsize,
    pub http_port: Option<u16>,
    pub https_port: Option<u16>,

    /// HTTP访问时是否跳转到HTTPS
    pub force_https: bool,

    /// 证书和私钥(已解析)
    pub cert: Option<Arc<CertifiedKey>>,

    /// 自定义请求头规则(已解析)
    pub headers: Vec<HeaderRule>,

    /// 加载配置时的错误(例如数据库里的证书无法解析)
    pub load_error: Option<String>,

    /// 配置被修改、停用或删除时,用来关闭正在通信的连接
    pub closer: Arc<Notify>,

    /// 配置是否已经失效(用来防止连接错过关闭通知)
    pub closed: AtomicBool,

    /// 生成这条配置的数据,用来判断重新加载时配置有没有变化
    source: Domain,
}

impl DomainEntry {
    fn from(domain: Domain) -> Self {
        let mut load_error = None;
        let cert = match (domain.https_port, &domain.cert_pem, &domain.key_pem) {
            (Some(_), Some(cert_pem), Some(key_pem)) => match cert::parse(cert_pem, key_pem) {
                Ok(it) => Some(it.certified),
                Err(e) => {
                    load_error = Some(format!("证书加载失败:{}", e));
                    None
                }
            },
            (Some(_), _, _) => {
                load_error = Some("没有上传证书".to_string());
                None
            }
            _ => None,
        };
        let headers = match header_rule::parse_json(domain.request_headers.as_deref()) {
            Ok(it) => it,
            Err(e) => {
                load_error = Some(e);
                Vec::new()
            }
        };
        Self {
            id: domain.id,
            domain: domain.domain.to_ascii_lowercase(),
            targets: parse_targets(&domain.targets),
            lb_mode: domain.lb_mode,
            round_robin_next: AtomicUsize::new(0),
            http_port: domain.http_port.map(|it| it as u16),
            https_port: domain.https_port.map(|it| it as u16),
            force_https: domain.force_https,
            cert,
            headers,
            load_error,
            closer: Arc::new(Notify::new()),
            closed: AtomicBool::new(false),
            source: domain,
        }
    }

    /// 配置失效,关闭使用这条配置的所有连接
    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.closer.notify_waiters();
    }

    /// 等待配置失效
    pub async fn wait_closed(&self) {
        let notified = self.closer.notified();
        tokio::pin!(notified);

        //先开始监听通知再检查状态,否则检查之后、等待之前发出的通知会错过
        notified.as_mut().enable();
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        notified.await;
    }

    /// 按负载均衡模式排列候选目标,返回目标在targets里的下标,排在前面的优先使用
    /// - peer_ip 访问者IP,IP哈希模式使用
    /// - conn_counts 每个目标当前的连接数(和targets一一对应,最少连接模式使用)
    pub fn candidate_order(&self, peer_ip: &std::net::IpAddr, conn_counts: &[usize]) -> Vec<usize> {
        let count = self.targets.len();
        if count == 0 {
            return Vec::new();
        }

        //从start开始依次往后排,某个目标不可用时就用它后面的那个
        let rotate = |start: usize| (0..count).map(|i| (start + i) % count).collect::<Vec<_>>();
        match self.lb_mode {
            LB_ROUND_ROBIN => rotate(self.round_robin_next.fetch_add(1, Ordering::Relaxed) % count),
            LB_FAILOVER => (0..count).collect(),
            LB_IP_HASH => rotate((ip_hash(peer_ip) % count as u64) as usize),
            LB_LEAST_CONN => {
                let mut order: Vec<usize> = (0..count).collect();

                //连接数相同时按列表顺序
                order.sort_by_key(|&i| (conn_counts.get(i).copied().unwrap_or(0), i));
                order
            }
            _ => rotate((rand::random::<u64>() % count as u64) as usize),
        }
    }

    /// 配置是否相同(不比较备注、启用状态以外的字段变化都需要重新生成)
    fn is_same(&self, domain: &Domain) -> bool {
        let it = &self.source;
        it.domain == domain.domain
            && it.targets == domain.targets
            && it.lb_mode == domain.lb_mode
            && it.http_port == domain.http_port
            && it.https_port == domain.https_port
            && it.force_https == domain.force_https
            && it.cert_pem == domain.cert_pem
            && it.key_pem == domain.key_pem
            && it.request_headers == domain.request_headers
    }
}

/// 启动时加载域名配置并开启端口监听
pub fn ready() {
    tokio::spawn(async {
        if let Err(e) = reload().await {
            println!("加载域名解析配置失败:{:?}", e);
        }
    });
}

/// 从数据库重新加载域名配置,并按新配置开启/关闭端口监听
/// 后台修改、启用/停用、删除域名后调用
pub async fn reload() -> Result<(), NpsError> {
    let _lock = RELOAD_LOCK.lock().await;
    let list = domain_dao::select_enabled(&mut lib_db::get_context()).await?;
    let old = DOMAIN_TABLE.load_full();
    let mut old_by_id: HashMap<i64, Arc<DomainEntry>> =
        old.by_domain.values().map(|it| (it.id, it.clone())).collect();
    let mut table = DomainTable::default();
    for domain in list {
        //配置没变时继续使用原来的配置,正在通信的连接不受影响
        let entry = match old_by_id.remove(&domain.id) {
            Some(old_entry) if old_entry.is_same(&domain) => old_entry,
            Some(old_entry) => {
                old_entry.close();
                Arc::new(DomainEntry::from(domain))
            }
            None => Arc::new(DomainEntry::from(domain)),
        };
        table.by_domain.insert(entry.domain.clone(), entry);
    }

    //被删除或停用的域名,关闭正在通信的连接
    for (_, entry) in old_by_id {
        entry.close();
    }
    let table = Arc::new(table);
    DOMAIN_TABLE.store(table.clone());
    listener::sync(&table).await;
    Ok(())
}

/// 计算IP的哈希值(FNV-1a),重启后同一个IP的结果不变
fn ip_hash(ip: &std::net::IpAddr) -> u64 {
    let bytes = match ip.to_canonical() {
        std::net::IpAddr::V4(it) => it.octets().to_vec(),
        std::net::IpAddr::V6(it) => it.octets().to_vec(),
    };
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// 规范化域名: 去掉首尾空格、末尾的点,转成小写
pub fn normalize_domain(domain: &str) -> String {
    domain.trim().trim_end_matches('.').to_ascii_lowercase()
}

/// 检查域名格式是否正确
pub fn check_domain(domain: &str) -> Result<(), String> {
    if domain.is_empty() {
        return Err("域名不能为空".to_string());
    }
    if !domain.is_ascii() {
        return Err("中文域名请填写punycode格式(xn--开头)".to_string());
    }
    if domain.len() > 253 {
        return Err("域名长度不能超过253个字符".to_string());
    }
    for label in domain.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err("域名格式不正确".to_string());
        }
        if !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err("域名只能包含字母、数字、-和.".to_string());
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err("域名的每一段不能以-开头或结尾".to_string());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_format() {
        assert!(check_domain("a.example.com").is_ok());
        assert!(check_domain("localhost").is_ok());
        assert!(check_domain("xn--fiq228c.com").is_ok());
        assert!(check_domain("").is_err());
        assert!(check_domain("a..com").is_err());
        assert!(check_domain("-a.com").is_err());
        assert!(check_domain("*.a.com").is_err());
        assert!(check_domain("中文.com").is_err());
        assert!(check_domain("a_b.com").is_err());
        assert_eq!(normalize_domain(" WWW.Example.COM. "), "www.example.com");
    }

    fn entry(lb_mode: i64, count: usize) -> DomainEntry {
        let targets: Vec<TargetRef> = (1..=count as i64).map(|id| TargetRef { target_type: 1, id }).collect();
        DomainEntry::from(Domain {
            domain: "a.test".to_string(),
            targets: serde_json::to_string(&targets).unwrap(),
            lb_mode,
            http_port: Some(80),
            ..Default::default()
        })
    }

    #[test]
    fn load_balance_order() {
        let ip: std::net::IpAddr = "1.2.3.4".parse().unwrap();
        let ip2: std::net::IpAddr = "5.6.7.8".parse().unwrap();

        //主备: 总是按列表顺序
        let e = entry(LB_FAILOVER, 3);
        assert_eq!(e.candidate_order(&ip, &[]), vec![0, 1, 2]);
        assert_eq!(e.candidate_order(&ip2, &[]), vec![0, 1, 2]);

        //轮询: 每次往后移一个
        let e = entry(LB_ROUND_ROBIN, 3);
        assert_eq!(e.candidate_order(&ip, &[]), vec![0, 1, 2]);
        assert_eq!(e.candidate_order(&ip, &[]), vec![1, 2, 0]);
        assert_eq!(e.candidate_order(&ip, &[]), vec![2, 0, 1]);
        assert_eq!(e.candidate_order(&ip, &[]), vec![0, 1, 2]);

        //IP哈希: 同一个IP结果不变,IPv4映射的IPv6地址和IPv4地址相同
        let e = entry(LB_IP_HASH, 3);
        let first = e.candidate_order(&ip, &[]);
        for _ in 0..10 {
            assert_eq!(e.candidate_order(&ip, &[]), first);
        }
        let mapped: std::net::IpAddr = "::ffff:1.2.3.4".parse().unwrap();
        assert_eq!(e.candidate_order(&mapped, &[]), first);
        let mut hit = [0; 3];
        for i in 0..300u32 {
            let ip = std::net::IpAddr::V4(std::net::Ipv4Addr::from(0x0a000000 + i));
            hit[e.candidate_order(&ip, &[])[0]] += 1;
        }
        assert!(hit.iter().all(|&it| it > 50), "IP哈希分布不均匀:{:?}", hit);

        //最少连接: 连接数少的在前,相同时按列表顺序
        let e = entry(LB_LEAST_CONN, 3);
        assert_eq!(e.candidate_order(&ip, &[5, 1, 1]), vec![1, 2, 0]);

        //随机: 每个目标都会被选到,而且总是包含所有目标
        let e = entry(LB_RANDOM, 3);
        let mut hit = [0; 3];
        for _ in 0..300 {
            let order = e.candidate_order(&ip, &[]);
            let mut sorted = order.clone();
            sorted.sort();
            assert_eq!(sorted, vec![0, 1, 2]);
            hit[order[0]] += 1;
        }
        assert!(hit.iter().all(|&it| it > 50), "随机分布不均匀:{:?}", hit);
    }
}
