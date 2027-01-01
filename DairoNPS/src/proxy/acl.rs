//! 正向代理的域名黑白名单
//!
//! 名单一行一条:
//! - `example.com`   只匹配这个域名本身
//! - `*.example.com` 匹配所有子域名(不包括example.com本身)
//! - `1.2.3.4`、`::1` 匹配这个IP
//! - 空行和 # 开头的行会被忽略
//!
//! 保存时解析成集合放在内存里,每个连接直接在内存里匹配

use std::collections::HashSet;

/// 黑白名单关闭
pub const ACL_OFF: i64 = 0;

/// 白名单: 只允许名单里的域名
pub const ACL_WHITE: i64 = 1;

/// 黑名单: 不允许名单里的域名
pub const ACL_BLACK: i64 = 2;

/// 名单最多条数
const MAX_ITEMS: usize = 2000;

#[derive(Debug, Default)]
pub struct Acl {
    /// 0:关闭 1:白名单 2:黑名单
    mode: i64,

    /// 完整匹配的域名或IP
    exact: HashSet<String>,

    /// 子域名匹配的后缀(*.example.com 保存为 example.com)
    wildcard: HashSet<String>,
}

impl Acl {
    /// 解析名单,名单格式不对时返回错误信息
    pub fn parse(mode: i64, list: &str) -> Result<Self, String> {
        if ![ACL_OFF, ACL_WHITE, ACL_BLACK].contains(&mode) {
            return Err(format!("不支持的黑白名单模式:{}", mode));
        }
        let mut acl = Acl { mode, ..Default::default() };
        for (i, line) in list.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (is_wildcard, name) = match line.strip_prefix("*.") {
                Some(rest) => (true, rest),
                None => (false, line),
            };
            let name = normalize_host(name);
            if !is_valid_name(&name) {
                return Err(format!("第{}行「{}」格式不正确，只能填写域名、*.域名 或者IP。", i + 1, line));
            }
            if is_wildcard {
                acl.wildcard.insert(name);
            } else {
                acl.exact.insert(name);
            }
            if acl.exact.len() + acl.wildcard.len() > MAX_ITEMS {
                return Err(format!("名单最多只能填写{}条。", MAX_ITEMS));
            }
        }
        if mode == ACL_WHITE && acl.exact.is_empty() && acl.wildcard.is_empty() {
            return Err("白名单为空时所有网站都无法访问，请至少填写一条。".to_string());
        }
        Ok(acl)
    }

    /// 是否允许访问这个域名
    /// - host 已经规范化的域名(小写,没有末尾的点,IPv6没有中括号)
    pub fn allow(&self, host: &str) -> bool {
        match self.mode {
            ACL_WHITE => self.matches(host),
            ACL_BLACK => !self.matches(host),
            _ => true,
        }
    }

    /// 域名是否在名单里
    fn matches(&self, host: &str) -> bool {
        if self.exact.contains(host) {
            return true;
        }
        if self.wildcard.is_empty() {
            return false;
        }

        //a.b.example.com 依次检查 b.example.com、example.com、com
        let mut rest = host;
        while let Some(i) = rest.find('.') {
            rest = &rest[i + 1..];
            if self.wildcard.contains(rest) {
                return true;
            }
        }
        false
    }
}

/// 规范化域名: 转小写,去掉末尾的点和IPv6的中括号
pub fn normalize_host(host: &str) -> String {
    let host = host.trim();
    let host = host.strip_prefix('[').and_then(|it| it.strip_suffix(']')).unwrap_or(host);
    host.trim_end_matches('.').to_ascii_lowercase()
}

/// 名单里的一条是否合法: 域名(字母、数字、-、.)或者IP
fn is_valid_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 253 {
        return false;
    }
    if name.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    name.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn white_list() {
        let acl = Acl::parse(ACL_WHITE, "example.com\n*.docker.io\n# 注释\n\n1.2.3.4\nFOO.com.").unwrap();
        assert!(acl.allow("example.com"));
        assert!(!acl.allow("a.example.com"));
        assert!(acl.allow("registry-1.docker.io"));
        assert!(acl.allow("a.b.docker.io"));
        assert!(!acl.allow("docker.io"));
        assert!(acl.allow("1.2.3.4"));
        assert!(acl.allow("foo.com"));
        assert!(!acl.allow("google.com"));
        assert!(!acl.allow("notdocker.io"));
    }

    #[test]
    fn black_list() {
        let acl = Acl::parse(ACL_BLACK, "*.example.com\nexample.com").unwrap();
        assert!(!acl.allow("example.com"));
        assert!(!acl.allow("www.example.com"));
        assert!(acl.allow("example.org"));
    }

    #[test]
    fn off_and_errors() {
        assert!(Acl::parse(ACL_OFF, "").unwrap().allow("anything.com"));
        assert!(Acl::parse(ACL_WHITE, "").is_err());
        assert!(Acl::parse(ACL_BLACK, "exa mple.com").is_err());
        assert!(Acl::parse(ACL_BLACK, "*.*.com").is_err());
        assert!(Acl::parse(ACL_BLACK, "http://a.com").is_err());
        assert!(Acl::parse(ACL_BLACK, "[::1]").unwrap().matches("::1"));
    }

    #[test]
    fn normalize() {
        assert_eq!(normalize_host("WWW.Example.COM."), "www.example.com");
        assert_eq!(normalize_host("[::1]"), "::1");
    }
}
