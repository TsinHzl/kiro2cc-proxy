//! 凭据代理优先级、敏感字段脱敏、externalIdp 规范化与多端点 LB（自 tests.rs 拆分，纯代码搬移）。

use super::*;

// ============ 账号级代理优先级测试 ============

#[test]
fn test_effective_proxy_credential_overrides_global() {
    let global = ProxyConfig::new("http://global:8080");
    let mut creds = KiroCredentials::default();
    creds.proxy_url = Some("socks5://cred:1080".to_string());

    let result = creds.effective_proxy(Some(&global));
    assert_eq!(result, Some(ProxyConfig::new("socks5://cred:1080")));
}

#[test]
fn test_effective_proxy_credential_with_auth() {
    let global = ProxyConfig::new("http://global:8080");
    let mut creds = KiroCredentials::default();
    creds.proxy_url = Some("http://proxy:3128".to_string());
    creds.proxy_username = Some("user".to_string());
    creds.proxy_password = Some("pass".to_string());

    let result = creds.effective_proxy(Some(&global));
    let expected = ProxyConfig::new("http://proxy:3128").with_auth("user", "pass");
    assert_eq!(result, Some(expected));
}

#[test]
fn test_effective_proxy_direct_bypasses_global() {
    let global = ProxyConfig::new("http://global:8080");
    let mut creds = KiroCredentials::default();
    creds.proxy_url = Some("direct".to_string());

    let result = creds.effective_proxy(Some(&global));
    assert_eq!(result, None);
}

#[test]
fn test_effective_proxy_direct_case_insensitive() {
    let global = ProxyConfig::new("http://global:8080");
    let mut creds = KiroCredentials::default();
    creds.proxy_url = Some("DIRECT".to_string());

    let result = creds.effective_proxy(Some(&global));
    assert_eq!(result, None);
}

#[test]
fn test_effective_proxy_fallback_to_global() {
    let global = ProxyConfig::new("http://global:8080");
    let creds = KiroCredentials::default();

    let result = creds.effective_proxy(Some(&global));
    assert_eq!(result, Some(ProxyConfig::new("http://global:8080")));
}

#[test]
fn test_effective_proxy_none_when_no_proxy() {
    let creds = KiroCredentials::default();
    let result = creds.effective_proxy(None);
    assert_eq!(result, None);
}

#[test]
fn test_debug_redacts_sensitive_fields() {
    let mut creds = KiroCredentials::default();
    creds.access_token = Some("secret_access".to_string());
    creds.refresh_token = Some("secret_refresh".to_string());
    creds.client_secret = Some("secret_client".to_string());
    creds.proxy_password = Some("secret_proxy_pw".to_string());
    creds.email = Some("user@example.com".to_string());

    let debug_str = format!("{:?}", creds);
    assert!(!debug_str.contains("secret_access"));
    assert!(!debug_str.contains("secret_refresh"));
    assert!(!debug_str.contains("secret_client"));
    assert!(!debug_str.contains("secret_proxy_pw"));
    assert!(!debug_str.contains("user@example.com"));
    assert!(debug_str.contains("u***@example.com")); // 邮箱掩码，仅保留首字符与域名
    assert_eq!(debug_str.matches("[REDACTED]").count(), 4);
}

#[test]
fn test_debug_none_sensitive_fields_shown_as_none() {
    let creds = KiroCredentials::default();
    let debug_str = format!("{:?}", creds);
    assert!(debug_str.contains("access_token: None"));
    assert!(debug_str.contains("refresh_token: None"));
    assert!(debug_str.contains("client_secret: None"));
    assert!(debug_str.contains("proxy_password: None"));
}

#[test]
fn test_canonicalize_external_idp_variants() {
    let cases = [
        ("AzureAD", "external_idp"),
        ("azuread", "external_idp"),
        ("AZUREAD", "external_idp"),
        ("EntraID", "external_idp"),
        ("entraid", "external_idp"),
        ("external_idp", "external_idp"),
        ("social", "social"),
        ("idc", "idc"),
        ("IdC", "idc"),
        ("IDC", "idc"),
        ("builder-id", "idc"),
        ("iam", "idc"),
    ];
    for (input, expected) in cases {
        assert_eq!(
            canonicalize_auth_method_value(input),
            expected,
            "canonicalize({input}) should be {expected}"
        );
    }
}

// -------- 多端点 LB: effective_endpoints --------

use crate::kiro::endpoint::EndpointName;

#[test]
fn test_effective_endpoints_unset_returns_all_in_default_order() {
    let creds = KiroCredentials::default();
    let eps = creds.effective_endpoints("us-east-1");
    assert_eq!(eps.len(), 4);
    assert_eq!(eps[0].name, EndpointName::Ide);
    assert_eq!(eps[1].name, EndpointName::Runtime);
    assert_eq!(eps[2].name, EndpointName::Codewhisperer);
    assert_eq!(eps[3].name, EndpointName::Amazonq);
}

#[test]
fn test_effective_endpoints_empty_vec_returns_all() {
    let creds = KiroCredentials {
        endpoint: Some(vec![]),
        ..Default::default()
    };
    let eps = creds.effective_endpoints("us-east-1");
    assert_eq!(eps.len(), 4);
    assert_eq!(eps[0].name, EndpointName::Ide);
}

#[test]
fn test_effective_endpoints_single_preferred_prefixes_with_default_tail() {
    let creds = KiroCredentials {
        endpoint: Some(vec![EndpointName::Runtime]),
        ..Default::default()
    };
    let eps = creds.effective_endpoints("us-east-1");
    assert_eq!(
        eps.iter().map(|e| e.name).collect::<Vec<_>>(),
        vec![
            EndpointName::Runtime,
            EndpointName::Ide,
            EndpointName::Codewhisperer,
            EndpointName::Amazonq,
        ]
    );
}

#[test]
fn test_effective_endpoints_multiple_preferred_dedups() {
    let creds = KiroCredentials {
        endpoint: Some(vec![EndpointName::Runtime, EndpointName::Codewhisperer]),
        ..Default::default()
    };
    let eps = creds.effective_endpoints("us-east-1");
    // 首选 [Runtime, Codewhisperer] + 剩余默认序去重 [Ide, Amazonq]
    assert_eq!(
        eps.iter().map(|e| e.name).collect::<Vec<_>>(),
        vec![
            EndpointName::Runtime,
            EndpointName::Codewhisperer,
            EndpointName::Ide,
            EndpointName::Amazonq,
        ]
    );
}

#[test]
fn test_endpoint_field_serialization_roundtrip() {
    // 配置 endpoint 后，序列化 / 反序列化往返一致
    let json = r#"{
            "accessToken": "test",
            "endpoint": ["runtime", "codewhisperer"]
        }"#;
    let creds = KiroCredentials::from_json(json).unwrap();
    assert_eq!(
        creds.endpoint,
        Some(vec![EndpointName::Runtime, EndpointName::Codewhisperer])
    );
    let serialized = creds.to_pretty_json().unwrap();
    assert!(serialized.contains("\"endpoint\""));
    assert!(serialized.contains("\"runtime\""));
    assert!(serialized.contains("\"codewhisperer\""));
}

#[test]
fn test_endpoint_field_unset_not_serialized() {
    // 未配置时不写入 endpoint 字段（向后兼容）
    let creds = KiroCredentials {
        access_token: Some("token".to_string()),
        ..Default::default()
    };
    let json = creds.to_pretty_json().unwrap();
    assert!(!json.contains("endpoint"));
}
