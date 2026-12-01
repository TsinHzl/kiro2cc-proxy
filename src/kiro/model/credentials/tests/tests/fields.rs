//! 凭据字段：region / machineId / auth·api region / thinking_adaptive / cli_protocol / created_at 的解析与生效优先级（自 tests.rs 拆分，纯代码搬移）。

use super::*;

// ============ Region 字段测试 ============

#[test]
fn test_region_field_parsing() {
    // 测试解析包含 region 字段的 JSON
    let json = r#"{
            "refreshToken": "test_refresh",
            "region": "us-east-1"
        }"#;

    let creds = KiroCredentials::from_json(json).unwrap();
    assert_eq!(creds.refresh_token, Some("test_refresh".to_string()));
    assert_eq!(creds.region, Some("us-east-1".to_string()));
}

#[test]
fn test_region_field_missing_backward_compat() {
    // 测试向后兼容：不包含 region 字段的旧格式 JSON
    let json = r#"{
            "refreshToken": "test_refresh",
            "authMethod": "social"
        }"#;

    let creds = KiroCredentials::from_json(json).unwrap();
    assert_eq!(creds.refresh_token, Some("test_refresh".to_string()));
    assert_eq!(creds.region, None);
}

#[test]
fn test_region_field_serialization() {
    // 测试序列化时正确输出 region 字段
    let creds = KiroCredentials {
        id: None,
        access_token: None,
        sso_access_token: None,
        refresh_token: Some("test".to_string()),
        profile_arn: None,
        expires_at: None,
        auth_method: None,
        client_id: None,
        client_secret: None,
        provider: None,
        token_endpoint: None,
        scopes: None,
        priority: 0,
        region: Some("eu-west-1".to_string()),
        auth_region: None,
        api_region: None,
        machine_id: None,
        email: None,
        nickname: None,
        subscription_title: None,
        proxy_url: None,
        proxy_username: None,
        proxy_password: None,
        disabled: false,
        endpoint: None,
        thinking_adaptive: false,
        cli_protocol: false,
        created_at: None,
    };

    let json = creds.to_pretty_json().unwrap();
    assert!(json.contains("region"));
    assert!(json.contains("eu-west-1"));
}

#[test]
fn test_region_field_none_not_serialized() {
    // 测试 region 为 None 时不序列化
    let creds = KiroCredentials {
        id: None,
        access_token: None,
        sso_access_token: None,
        refresh_token: Some("test".to_string()),
        profile_arn: None,
        expires_at: None,
        auth_method: None,
        client_id: None,
        client_secret: None,
        provider: None,
        token_endpoint: None,
        scopes: None,
        priority: 0,
        region: None,
        auth_region: None,
        api_region: None,
        machine_id: None,
        email: None,
        nickname: None,
        subscription_title: None,
        proxy_url: None,
        proxy_username: None,
        proxy_password: None,
        disabled: false,
        endpoint: None,
        thinking_adaptive: false,
        cli_protocol: false,
        created_at: None,
    };

    let json = creds.to_pretty_json().unwrap();
    assert!(!json.contains("region"));
}

// ============ MachineId 字段测试 ============

#[test]
fn test_machine_id_field_parsing() {
    let machine_id = "a".repeat(64);
    let json = format!(
        r#"{{
                "refreshToken": "test_refresh",
                "machineId": "{machine_id}"
            }}"#
    );

    let creds = KiroCredentials::from_json(&json).unwrap();
    assert_eq!(creds.refresh_token, Some("test_refresh".to_string()));
    assert_eq!(creds.machine_id, Some(machine_id));
}

#[test]
fn test_machine_id_field_serialization() {
    let mut creds = KiroCredentials::default();
    creds.refresh_token = Some("test".to_string());
    creds.machine_id = Some("b".repeat(64));

    let json = creds.to_pretty_json().unwrap();
    assert!(json.contains("machineId"));
}

#[test]
fn test_machine_id_field_none_not_serialized() {
    let mut creds = KiroCredentials::default();
    creds.refresh_token = Some("test".to_string());
    creds.machine_id = None;

    let json = creds.to_pretty_json().unwrap();
    assert!(!json.contains("machineId"));
}

#[test]
fn test_multiple_credentials_with_different_regions() {
    // 测试多账号场景下不同账号使用各自的 region
    let json = r#"[
            {"refreshToken": "t1", "region": "us-east-1"},
            {"refreshToken": "t2", "region": "eu-west-1"},
            {"refreshToken": "t3"}
        ]"#;

    let config: CredentialsConfig = serde_json::from_str(json).unwrap();
    let list = config.into_sorted_credentials();

    assert_eq!(list[0].region, Some("us-east-1".to_string()));
    assert_eq!(list[1].region, Some("eu-west-1".to_string()));
    assert_eq!(list[2].region, None);
}

#[test]
fn test_region_field_with_all_fields() {
    // 测试包含所有字段的完整 JSON
    let json = r#"{
            "id": 1,
            "accessToken": "access",
            "refreshToken": "refresh",
            "profileArn": "arn:aws:test",
            "expiresAt": "2025-12-31T00:00:00Z",
            "authMethod": "idc",
            "clientId": "client123",
            "clientSecret": "secret456",
            "priority": 5,
            "region": "ap-northeast-1"
        }"#;

    let creds = KiroCredentials::from_json(json).unwrap();
    assert_eq!(creds.id, Some(1));
    assert_eq!(creds.access_token, Some("access".to_string()));
    assert_eq!(creds.refresh_token, Some("refresh".to_string()));
    assert_eq!(creds.profile_arn, Some("arn:aws:test".to_string()));
    assert_eq!(creds.expires_at, Some("2025-12-31T00:00:00Z".to_string()));
    assert_eq!(creds.auth_method, Some("idc".to_string()));
    assert_eq!(creds.client_id, Some("client123".to_string()));
    assert_eq!(creds.client_secret, Some("secret456".to_string()));
    assert_eq!(creds.priority, 5);
    assert_eq!(creds.region, Some("ap-northeast-1".to_string()));
}

#[test]
fn test_region_roundtrip() {
    // 测试序列化和反序列化的往返一致性
    let original = KiroCredentials {
        id: Some(42),
        access_token: Some("token".to_string()),
        sso_access_token: None,
        refresh_token: Some("refresh".to_string()),
        profile_arn: None,
        expires_at: None,
        auth_method: Some("social".to_string()),
        client_id: None,
        client_secret: None,
        provider: None,
        token_endpoint: None,
        scopes: None,
        priority: 3,
        region: Some("us-west-2".to_string()),
        auth_region: None,
        api_region: None,
        machine_id: Some("c".repeat(64)),
        email: None,
        nickname: None,
        subscription_title: None,
        proxy_url: None,
        proxy_username: None,
        proxy_password: None,
        disabled: false,
        endpoint: None,
        thinking_adaptive: false,
        cli_protocol: false,
        created_at: None,
    };

    let json = original.to_pretty_json().unwrap();
    let parsed = KiroCredentials::from_json(&json).unwrap();

    assert_eq!(parsed.id, original.id);
    assert_eq!(parsed.access_token, original.access_token);
    assert_eq!(parsed.refresh_token, original.refresh_token);
    assert_eq!(parsed.priority, original.priority);
    assert_eq!(parsed.region, original.region);
    assert_eq!(parsed.machine_id, original.machine_id);
}

// ============ auth_region / api_region 字段测试 ============

#[test]
fn test_auth_region_field_parsing() {
    let json = r#"{
            "refreshToken": "test_refresh",
            "authRegion": "eu-central-1"
        }"#;
    let creds = KiroCredentials::from_json(json).unwrap();
    assert_eq!(creds.auth_region, Some("eu-central-1".to_string()));
    assert_eq!(creds.api_region, None);
}

#[test]
fn test_api_region_field_parsing() {
    let json = r#"{
            "refreshToken": "test_refresh",
            "apiRegion": "ap-southeast-1"
        }"#;
    let creds = KiroCredentials::from_json(json).unwrap();
    assert_eq!(creds.api_region, Some("ap-southeast-1".to_string()));
    assert_eq!(creds.auth_region, None);
}

#[test]
fn test_auth_api_region_serialization() {
    let mut creds = KiroCredentials::default();
    creds.refresh_token = Some("test".to_string());
    creds.auth_region = Some("eu-west-1".to_string());
    creds.api_region = Some("us-west-2".to_string());

    let json = creds.to_pretty_json().unwrap();
    assert!(json.contains("authRegion"));
    assert!(json.contains("eu-west-1"));
    assert!(json.contains("apiRegion"));
    assert!(json.contains("us-west-2"));
}

// ============ thinking_adaptive 字段测试 ============

#[test]
fn test_thinking_adaptive_default_true_for_legacy_json() {
    // 旧版本 credentials.json 不含 thinkingAdaptive 字段 → 反序列化为 true（默认开启）
    let json = r#"{"refreshToken": "test"}"#;
    let creds = KiroCredentials::from_json(json).unwrap();
    assert!(creds.thinking_adaptive);
}

#[test]
fn test_thinking_adaptive_explicit_true() {
    let json = r#"{"refreshToken": "test", "thinkingAdaptive": true}"#;
    let creds = KiroCredentials::from_json(json).unwrap();
    assert!(creds.thinking_adaptive);
}

#[test]
fn test_thinking_adaptive_explicit_false_is_respected() {
    // 显式落盘 false 的账号不得被 default_true 覆盖（升级后仍保持关闭）
    let json = r#"{"refreshToken": "test", "thinkingAdaptive": false}"#;
    let creds = KiroCredentials::from_json(json).unwrap();
    assert!(!creds.thinking_adaptive);
}

#[test]
fn test_thinking_adaptive_roundtrip() {
    let mut creds = KiroCredentials::default();
    creds.refresh_token = Some("test".to_string());
    creds.thinking_adaptive = true;

    let json = creds.to_pretty_json().unwrap();
    assert!(json.contains("thinkingAdaptive"));
    let parsed = KiroCredentials::from_json(&json).unwrap();
    assert!(parsed.thinking_adaptive);
}

// ============ cli_protocol 字段测试 ============

#[test]
fn test_cli_protocol_default_false_and_not_serialized() {
    // 旧 credentials.json 无该字段 → false；false 不落盘，保持文件内容不变
    let creds = KiroCredentials::from_json(r#"{"refreshToken": "test"}"#).unwrap();
    assert!(!creds.cli_protocol);
    assert!(!creds.to_pretty_json().unwrap().contains("cliProtocol"));
}

#[test]
fn test_cli_protocol_roundtrip() {
    let json = r#"{"refreshToken": "test", "cliProtocol": true}"#;
    let creds = KiroCredentials::from_json(json).unwrap();
    assert!(creds.cli_protocol);
    let parsed = KiroCredentials::from_json(&creds.to_pretty_json().unwrap()).unwrap();
    assert!(parsed.cli_protocol);
}

// ============ created_at 字段测试 ============

#[test]
fn test_created_at_missing_for_legacy_json() {
    // 旧版 credentials.json 不含 createdAt 字段 → 反序列化为 None（由加载流程补写）
    let json = r#"{"refreshToken": "test"}"#;
    let creds = KiroCredentials::from_json(json).unwrap();
    assert!(creds.created_at.is_none());
}

#[test]
fn test_created_at_roundtrip() {
    let creds = KiroCredentials {
        refresh_token: Some("test".to_string()),
        created_at: Some("2026-11-01T13:00:00+00:00".to_string()),
        ..Default::default()
    };

    let json = creds.to_pretty_json().unwrap();
    assert!(json.contains("createdAt"));
    let parsed = KiroCredentials::from_json(&json).unwrap();
    assert_eq!(
        parsed.created_at.as_deref(),
        Some("2026-11-01T13:00:00+00:00")
    );
}

#[test]
fn test_auth_api_region_none_not_serialized() {
    let mut creds = KiroCredentials::default();
    creds.refresh_token = Some("test".to_string());
    creds.auth_region = None;
    creds.api_region = None;

    let json = creds.to_pretty_json().unwrap();
    assert!(!json.contains("authRegion"));
    assert!(!json.contains("apiRegion"));
}

#[test]
fn test_auth_api_region_roundtrip() {
    let mut original = KiroCredentials::default();
    original.refresh_token = Some("refresh".to_string());
    original.region = Some("us-east-1".to_string());
    original.auth_region = Some("eu-west-1".to_string());
    original.api_region = Some("ap-northeast-1".to_string());

    let json = original.to_pretty_json().unwrap();
    let parsed = KiroCredentials::from_json(&json).unwrap();

    assert_eq!(parsed.region, original.region);
    assert_eq!(parsed.auth_region, original.auth_region);
    assert_eq!(parsed.api_region, original.api_region);
}

#[test]
fn test_backward_compat_no_auth_api_region() {
    // 旧格式 JSON 不包含 authRegion/apiRegion，应正常解析
    let json = r#"{
            "refreshToken": "test_refresh",
            "region": "us-east-1"
        }"#;
    let creds = KiroCredentials::from_json(json).unwrap();
    assert_eq!(creds.region, Some("us-east-1".to_string()));
    assert_eq!(creds.auth_region, None);
    assert_eq!(creds.api_region, None);
}

// ============ effective_auth_region / effective_api_region 优先级测试 ============

#[test]
fn test_effective_auth_region_credential_auth_region_highest() {
    // 账号.auth_region > 账号.region > config.auth_region > config.region
    let mut config = Config::default();
    config.region = "config-region".to_string();
    config.auth_region = Some("config-auth-region".to_string());

    let mut creds = KiroCredentials::default();
    creds.region = Some("cred-region".to_string());
    creds.auth_region = Some("cred-auth-region".to_string());

    assert_eq!(creds.effective_auth_region(&config), "cred-auth-region");
}

#[test]
fn test_effective_auth_region_fallback_to_credential_region() {
    let mut config = Config::default();
    config.region = "config-region".to_string();
    config.auth_region = Some("config-auth-region".to_string());

    let mut creds = KiroCredentials::default();
    creds.region = Some("cred-region".to_string());
    // auth_region 未设置

    assert_eq!(creds.effective_auth_region(&config), "cred-region");
}

#[test]
fn test_effective_auth_region_fallback_to_config_auth_region() {
    let mut config = Config::default();
    config.region = "config-region".to_string();
    config.auth_region = Some("config-auth-region".to_string());

    let creds = KiroCredentials::default();
    // auth_region 和 region 均未设置

    assert_eq!(creds.effective_auth_region(&config), "config-auth-region");
}

#[test]
fn test_effective_auth_region_fallback_to_config_region() {
    let mut config = Config::default();
    config.region = "config-region".to_string();
    // config.auth_region 未设置

    let creds = KiroCredentials::default();

    assert_eq!(creds.effective_auth_region(&config), "config-region");
}

#[test]
fn test_effective_api_region_credential_api_region_highest() {
    // 账号.api_region > config.api_region > config.region
    let mut config = Config::default();
    config.region = "config-region".to_string();
    config.api_region = Some("config-api-region".to_string());

    let mut creds = KiroCredentials::default();
    creds.api_region = Some("cred-api-region".to_string());

    assert_eq!(creds.effective_api_region(&config), "cred-api-region");
}

#[test]
fn test_effective_api_region_fallback_to_config_api_region() {
    let mut config = Config::default();
    config.region = "config-region".to_string();
    config.api_region = Some("config-api-region".to_string());

    let creds = KiroCredentials::default();

    assert_eq!(creds.effective_api_region(&config), "config-api-region");
}

#[test]
fn test_effective_api_region_fallback_to_config_region() {
    let mut config = Config::default();
    config.region = "config-region".to_string();

    let creds = KiroCredentials::default();

    assert_eq!(creds.effective_api_region(&config), "config-region");
}

#[test]
fn test_effective_api_region_ignores_credential_region() {
    // 账号.region 不参与 api_region 的回退链
    let mut config = Config::default();
    config.region = "config-region".to_string();

    let mut creds = KiroCredentials::default();
    creds.region = Some("cred-region".to_string());

    assert_eq!(creds.effective_api_region(&config), "config-region");
}

#[test]
fn test_auth_and_api_region_independent() {
    // auth_region 和 api_region 互不影响
    let mut config = Config::default();
    config.region = "default".to_string();

    let mut creds = KiroCredentials::default();
    creds.auth_region = Some("auth-only".to_string());
    creds.api_region = Some("api-only".to_string());

    assert_eq!(creds.effective_auth_region(&config), "auth-only");
    assert_eq!(creds.effective_api_region(&config), "api-only");
}
