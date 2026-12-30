use clap::Parser;
use clap::builder::NonEmptyStringValueParser;
use std::string::ToString;
use std::sync::LazyLock;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, AtomicU16, AtomicU64};
use tokio::sync::Notify;
use lib_np_common::crypto::{self, InstanceId};

/// 程序版本
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// 用来接收关闭通知的全局异步通知器
pub static APP_CLOSER: Notify = Notify::const_new();

/// 标记是否正在运行,防止重复启动
pub static IS_OPENED: LazyLock<Mutex<bool>> = LazyLock::new(|| Mutex::new(false));

/// 标记NPC监听是否正在运行
pub static IS_NPC_RUNNING: LazyLock<Mutex<bool>> = LazyLock::new(|| Mutex::new(false));

/// NPC服务连接状态
pub static NPC_CLOSER: Notify = Notify::const_new();

/// 最后一次收到心跳反馈时间
pub static LAST_HEART_TIME: AtomicU64 = AtomicU64::new(0);

/// 心跳间隔时间
pub const HEART_TIME: u64 = 3000;

/// 每隔一段时间检测心跳存活状态
pub const CHECK_HEART_TIME: u64 = HEART_TIME * 3;

/// 桥接数量
pub static BRIDGE_COUNT: AtomicU16 = AtomicU16::new(0);

/// 连接池数量
pub static POOL_COUNT: AtomicU16 = AtomicU16::new(0);

/// 客户端ID
pub static CLIENT_ID: AtomicI64 = AtomicI64::new(0);

/// 客户端实例ID,进程启动时随机生成,进程不退出就不会变
/// 服务端用它区分是同一个客户端重连(例如网络切换),还是其他客户端使用了同一个秘钥
pub static INSTANCE_ID: LazyLock<InstanceId> = LazyLock::new(crypto::random_nonce);

/// NPC运行状态信息
pub static NPC_CONNECT_MSG: LazyLock<Mutex<String>> =
    LazyLock::new(|| Mutex::new("NPC服务未启动".to_string()));

/// 入网总流量
pub static IN_LEN: AtomicU64 = AtomicU64::new(0);

/// 出网总流量
pub static OUT_LEN: AtomicU64 = AtomicU64::new(0);

/// 程序启动参数
#[derive(Parser, Clone)]
#[command(name = "npc", version, about = "示例程序")]
pub struct Argument {
    #[arg(long, env = "DAIRO_NPC_HOST", default_value = "127.0.0.1")]
    pub host: String,

    #[arg(short, long, env = "DAIRO_NPC_TCP_PORT", default_value = "1881")]
    pub tcp_port: u16,

    #[arg(short, long, env = "DAIRO_NPC_UDP_PORT", default_value = "1882")]
    pub udp_port: u16,

    /// 客户端秘钥(必填),在服务端后台添加客户端时生成
    #[arg(short, long, env = "DAIRO_NPC_KEY", value_parser = NonEmptyStringValueParser::new())]
    pub key: String,

    /// 设备名称,显示在服务端后台的客户端列表中,不填时自动获取(主机名 / 系统 架构)
    /// 在Docker中运行时主机名是容器ID,建议手动指定
    #[arg(long, env = "DAIRO_NPC_DEVICE_NAME")]
    pub device_name: Option<String>,
}

/// 设备信息最大长度(字节)
pub const DEVICE_NAME_MAX_LEN: usize = 64;

impl Argument {
    /// 发送给服务端的设备信息,超长时在字符边界截断
    pub fn device_info(&self) -> String {
        let device = match &self.device_name {
            Some(it) if !it.trim().is_empty() => it.trim().to_string(),
            _ => format!(
                "{} / {} {}",
                gethostname::gethostname().to_string_lossy(),
                std::env::consts::OS,
                std::env::consts::ARCH
            ),
        };
        truncate_utf8(&device, DEVICE_NAME_MAX_LEN).to_string()
    }

    /// 脱敏后的秘钥,用于打印日志,长度大于等于8时只保留首尾各2个字符,否则全部隐藏
    pub fn masked_key(&self) -> String {
        let chars: Vec<char> = self.key.chars().collect();
        if chars.len() < 8 {
            return "****".to_string();
        }
        let head: String = chars[..2].iter().collect();
        let tail: String = chars[chars.len() - 2..].iter().collect();
        format!("{}****{}", head, tail)
    }
}

/// 手动实现Debug,防止打印日志时泄露秘钥
impl std::fmt::Debug for Argument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Argument")
            .field("host", &self.host)
            .field("tcp_port", &self.tcp_port)
            .field("udp_port", &self.udp_port)
            .field("key", &self.masked_key())
            .field("device_name", &self.device_name)
            .finish()
    }
}

/// 按字节长度截断字符串,不会截断在一个字符的中间
fn truncate_utf8(s: &str, max_len: usize) -> &str {
    if s.len() <= max_len {
        return s;
    }
    let mut end = max_len;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(device_name: Option<&str>) -> Argument {
        Argument {
            host: String::new(),
            tcp_port: 1881,
            udp_port: 1882,
            key: String::new(),
            device_name: device_name.map(|it| it.to_string()),
        }
    }

    #[test]
    fn device_info() {
        assert_eq!(args(Some(" 家里的NAS ")).device_info(), "家里的NAS");

        //没有指定或者为空时自动获取
        let auto = args(None).device_info();
        assert!(auto.contains(std::env::consts::OS) && auto.contains(" / "), "{}", auto);
        assert_eq!(args(Some("  ")).device_info(), auto);

        //超长时在字符边界截断
        let long = "设备".repeat(20);
        let info = args(Some(&long)).device_info();
        assert!(info.len() <= DEVICE_NAME_MAX_LEN);
        assert_eq!(info, "设备".repeat(10) + "设");
    }
}
