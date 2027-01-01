use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::sign::CertifiedKey;
use std::sync::Arc;
use x509_parser::extensions::GeneralName;
use x509_parser::prelude::{FromDer, X509Certificate};

/// 解析好的证书,TLS握手时直接使用
pub struct CertInfo {
    /// 证书链和私钥
    pub certified: Arc<CertifiedKey>,

    /// 证书到期时间(毫秒)
    pub expire_at: i64,

    /// 证书包含的域名
    pub names: Vec<String>,
}

/// 解析证书和私钥(nginx使用的PEM格式: fullchain.pem 和 privkey.pem)
/// - cert_pem 证书,可以包含证书链
/// - key_pem 私钥,支持PKCS#8、PKCS#1(RSA)、SEC1(EC)格式,不支持带密码的私钥
pub fn parse(cert_pem: &str, key_pem: &str) -> Result<CertInfo, String> {
    let certs = CertificateDer::pem_slice_iter(cert_pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("证书格式错误:{}", e))?;
    if certs.is_empty() {
        return Err("没有找到证书,请上传PEM格式的证书(以-----BEGIN CERTIFICATE-----开头)".to_string());
    }
    if key_pem.contains("ENCRYPTED PRIVATE KEY") || key_pem.contains("Proc-Type: 4,ENCRYPTED") {
        return Err("不支持带密码的私钥,请先去掉私钥密码".to_string());
    }
    let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes())
        .map_err(|_| "没有找到私钥,请上传PEM格式的私钥(以-----BEGIN PRIVATE KEY-----等开头)".to_string())?;
    let signing_key = rustls::crypto::ring::sign::any_supported_type(&key)
        .map_err(|e| format!("不支持的私钥类型:{}", e))?;

    //第一个证书是网站自己的证书,后面的是中间证书
    let (_, x509) = X509Certificate::from_der(certs[0].as_ref()).map_err(|e| format!("证书解析失败:{}", e))?;
    let expire_at = x509.validity().not_after.timestamp() * 1000;
    let names = cert_names(&x509);
    let certified = CertifiedKey::new(certs, signing_key);
    if certified.keys_match().is_err() {
        return Err("证书和私钥不匹配".to_string());
    }
    Ok(CertInfo {
        certified: Arc::new(certified),
        expire_at,
        names,
    })
}

/// 获取证书包含的域名,优先使用SAN扩展,没有时使用CN
fn cert_names(x509: &X509Certificate) -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(Some(san)) = x509.subject_alternative_name() {
        for it in &san.value.general_names {
            if let GeneralName::DNSName(name) = it {
                names.push(name.to_ascii_lowercase());
            }
        }
    }
    if names.is_empty() {
        for cn in x509.subject().iter_common_name() {
            if let Ok(name) = cn.as_str() {
                names.push(name.to_ascii_lowercase());
            }
        }
    }
    names
}

/// 证书是否包含这个域名,支持通配符证书(*.example.com 匹配 a.example.com,不匹配 example.com 和 a.b.example.com)
pub fn is_name_match(names: &[String], domain: &str) -> bool {
    names.iter().any(|name| {
        if let Some(suffix) = name.strip_prefix("*.") {
            match domain.split_once('.') {
                Some((first, rest)) => !first.is_empty() && rest == suffix,
                None => false,
            }
        } else {
            name == domain
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard_match() {
        let names = vec!["*.example.com".to_string(), "example.org".to_string()];
        assert!(is_name_match(&names, "a.example.com"));
        assert!(!is_name_match(&names, "example.com"));
        assert!(!is_name_match(&names, "a.b.example.com"));
        assert!(is_name_match(&names, "example.org"));
        assert!(!is_name_match(&names, "www.example.org"));
    }
}
