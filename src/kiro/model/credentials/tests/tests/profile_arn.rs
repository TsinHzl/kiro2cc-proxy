//! 凭据基础：opus 订阅判定、JSON 解析、profileArn 补全与优先级排序（自 tests.rs 拆分，纯代码搬移）。

use super::*;

#[test]
fn test_supports_opus_non_idc_requires_known_non_free_subscription() {
    // 无租户 IdC 身份的账号：等级未知（None / 空 / 空白）一律不支持，只有明确的非 Free 才支持
    let cases = [
        (None, false),
        (Some(""), false),
        (Some("   "), false),
        (Some("KIRO FREE"), false),
        (Some("  Kiro Free  "), false),
        (Some("KIRO PRO"), true),
        (Some("Kiro Pro+"), true),
        (Some("ENTERPRISE"), true),
    ];

    for (title, expected) in cases {
        let credentials = KiroCredentials {
            subscription_title: title.map(str::to_string),
            ..Default::default()
        };
        assert_eq!(credentials.supports_opus(), expected, "title={title:?}");
    }
}

#[test]
fn test_supports_opus_tenant_idc_without_title_is_allowed() {
    // 企业版 IdC（真实租户 profileArn）上游可能不返回标题：无标题 / 空白标题视为支持
    for title in [None, Some(""), Some("   ")] {
        let credentials = KiroCredentials {
            auth_method: Some("idc".to_string()),
            profile_arn: Some(TENANT_ARN.to_string()),
            subscription_title: title.map(str::to_string),
            ..Default::default()
        };
        assert!(credentials.is_tenant_idc());
        assert!(credentials.supports_opus(), "title={title:?}");
    }
}

#[test]
fn test_supports_opus_tenant_idc_with_explicit_free_title_is_rejected() {
    // 明确的 Free 标题优先于租户身份
    let credentials = KiroCredentials {
        auth_method: Some("idc".to_string()),
        profile_arn: Some(TENANT_ARN.to_string()),
        subscription_title: Some("KIRO FREE".to_string()),
        ..Default::default()
    };
    assert!(!credentials.supports_opus());
}

#[test]
fn test_supports_opus_idc_without_real_profile_arn_stays_rejected() {
    // 个人 BuilderId（占位 ARN）、企业备用 ARN、无 ARN 都不是租户身份，等级未知时不支持
    for arn in [
        None,
        Some(""),
        Some(BUILDER_ID_PLACEHOLDER_PROFILE_ARN),
        Some(ENTERPRISE_FALLBACK_PROFILE_ARN_US),
        Some(ENTERPRISE_FALLBACK_PROFILE_ARN_EU),
    ] {
        let credentials = KiroCredentials {
            auth_method: Some("idc".to_string()),
            profile_arn: arn.map(str::to_string),
            subscription_title: None,
            ..Default::default()
        };
        assert!(!credentials.is_tenant_idc(), "arn={arn:?}");
        assert!(!credentials.supports_opus(), "arn={arn:?}");
    }
}

#[test]
fn test_supports_opus_social_with_profile_arn_and_no_title_stays_rejected() {
    // social 账号即便带 profileArn 也不是 IdC 租户
    let credentials = KiroCredentials {
        auth_method: Some("social".to_string()),
        profile_arn: Some(TENANT_ARN.to_string()),
        subscription_title: None,
        ..Default::default()
    };
    assert!(!credentials.is_tenant_idc());
    assert!(!credentials.supports_opus());
}

#[test]
fn test_from_json() {
    let json = r#"{
            "accessToken": "test_token",
            "refreshToken": "test_refresh",
            "profileArn": "arn:aws:test",
            "expiresAt": "2024-01-01T00:00:00Z",
            "authMethod": "social"
        }"#;

    let creds = KiroCredentials::from_json(json).unwrap();
    assert_eq!(creds.access_token, Some("test_token".to_string()));
    assert_eq!(creds.refresh_token, Some("test_refresh".to_string()));
    assert_eq!(creds.profile_arn, Some("arn:aws:test".to_string()));
    assert_eq!(creds.expires_at, Some("2024-01-01T00:00:00Z".to_string()));
    assert_eq!(creds.auth_method, Some("social".to_string()));
}

#[test]
fn test_from_json_with_unknown_keys() {
    let json = r#"{
            "accessToken": "test_token",
            "unknownField": "should be ignored"
        }"#;

    let creds = KiroCredentials::from_json(json).unwrap();
    assert_eq!(creds.access_token, Some("test_token".to_string()));
}

#[test]
fn test_fill_missing_profile_arn_social() {
    let mut cred = KiroCredentials::default();
    cred.auth_method = Some("social".to_string());
    assert!(cred.fill_missing_profile_arn());
    assert_eq!(cred.profile_arn, Some(SOCIAL_PROFILE_ARN.to_string()));
    // 已有 ARN 后再调用不覆盖
    assert!(!cred.fill_missing_profile_arn());
}

#[test]
fn test_fill_missing_profile_arn_idc_placeholder() {
    let mut cred = KiroCredentials::default();
    cred.auth_method = Some("idc".to_string());
    assert!(cred.fill_missing_profile_arn());
    assert_eq!(
        cred.profile_arn,
        Some(BUILDER_ID_PLACEHOLDER_PROFILE_ARN.to_string())
    );
}

#[test]
fn test_fill_missing_profile_arn_infers_idc_from_oidc_creds() {
    // auth_method 缺失但带 OIDC clientId/secret → 推断为 idc
    let mut cred = KiroCredentials::default();
    cred.client_id = Some("c".to_string());
    cred.client_secret = Some("s".to_string());
    assert!(cred.fill_missing_profile_arn());
    assert_eq!(
        cred.profile_arn,
        Some(BUILDER_ID_PLACEHOLDER_PROFILE_ARN.to_string())
    );
}

#[test]
fn test_fill_missing_profile_arn_keeps_user_explicit_arn() {
    let mut cred = KiroCredentials::default();
    cred.profile_arn = Some("arn:aws:user-explicit".to_string());
    assert!(!cred.fill_missing_profile_arn());
    assert_eq!(cred.profile_arn, Some("arn:aws:user-explicit".to_string()));
}

#[test]
fn test_fill_missing_profile_arn_treats_empty_string_as_missing() {
    // 空字符串 profile_arn（credentials.json 手工编辑产生的脏数据）
    // 视为缺失：补全覆盖，避免空值原样发往上游
    let mut cred = KiroCredentials::default();
    cred.auth_method = Some("idc".to_string());
    cred.profile_arn = Some(String::new());
    assert!(cred.fill_missing_profile_arn());
    assert_eq!(
        cred.profile_arn,
        Some(BUILDER_ID_PLACEHOLDER_PROFILE_ARN.to_string())
    );
}

#[test]
fn test_fallback_profile_arn_value_empty_auth_method_falls_back_to_inference() {
    // 空字符串 auth_method 视为未声明：按 OIDC 凭据存在性推断（而非落入未知类型）
    let mut cred = KiroCredentials::default();
    cred.auth_method = Some("   ".to_string());
    cred.client_id = Some("c".to_string());
    cred.client_secret = Some("s".to_string());
    assert_eq!(
        fallback_profile_arn_value(&cred),
        Some(BUILDER_ID_PLACEHOLDER_PROFILE_ARN)
    );

    let mut cred = KiroCredentials::default();
    cred.auth_method = Some(String::new());
    assert_eq!(fallback_profile_arn_value(&cred), Some(SOCIAL_PROFILE_ARN));
}

#[test]
fn test_enterprise_provider_never_gets_builder_id_placeholder() {
    // issue #43：provider=Enterprise 的账号不得被补全 BuilderId 占位符
    // （占位符属于另一个 AWS 账号，企业账号用它会被上游拒绝），改用区域化企业备用 ARN
    for provider in ["Enterprise", "enterprise", " ENTERPRISE "] {
        let mut cred = KiroCredentials::default();
        cred.auth_method = Some("idc".to_string());
        cred.client_id = Some("c".to_string());
        cred.client_secret = Some("s".to_string());
        cred.provider = Some(provider.to_string());
        assert_eq!(
            fallback_profile_arn_value(&cred),
            Some(ENTERPRISE_FALLBACK_PROFILE_ARN_US),
            "provider={provider}"
        );
        assert!(cred.fill_missing_profile_arn(), "provider={provider}");
        assert_eq!(
            cred.profile_arn.as_deref(),
            Some(ENTERPRISE_FALLBACK_PROFILE_ARN_US)
        );
    }

    // eu-* 区域用欧洲备用 ARN（api_region 优先于 region）
    let mut cred = KiroCredentials::default();
    cred.auth_method = Some("idc".to_string());
    cred.provider = Some("Enterprise".to_string());
    cred.region = Some("us-east-1".to_string());
    cred.api_region = Some("eu-west-1".to_string());
    assert_eq!(
        fallback_profile_arn_value(&cred),
        Some(ENTERPRISE_FALLBACK_PROFILE_ARN_EU)
    );

    // BuilderId / 未声明 provider 的 idc 账号行为不变
    for provider in [None, Some("BuilderId")] {
        let mut cred = KiroCredentials::default();
        cred.auth_method = Some("idc".to_string());
        cred.provider = provider.map(str::to_string);
        assert_eq!(
            fallback_profile_arn_value(&cred),
            Some(BUILDER_ID_PLACEHOLDER_PROFILE_ARN)
        );
    }
}

#[test]
fn test_is_idc_infers_from_oidc_fields_only_when_auth_method_missing() {
    // 与 refresh_token 一致：缺失 authMethod 且 clientId/clientSecret 齐全 → idc
    let mut cred = KiroCredentials {
        client_id: Some("cid".to_string()),
        client_secret: Some("secret".to_string()),
        ..Default::default()
    };
    assert!(cred.is_idc());

    // 字段不完整 → 不是 idc
    cred.client_secret = None;
    assert!(!cred.is_idc());
    cred.client_secret = Some("secret".to_string());
    cred.client_id = None;
    assert!(!cred.is_idc());

    // 显式声明优先：external_idp / social 即使带完整 OIDC 字段也不是 idc
    cred.client_id = Some("cid".to_string());
    for m in ["external_idp", "social"] {
        cred.auth_method = Some(m.to_string());
        assert!(!cred.is_idc(), "{m}");
    }
}

#[test]
fn test_is_idc_and_has_no_real_profile_arn() {
    let mut cred = KiroCredentials::default();
    assert!(!cred.is_idc());
    for m in ["idc", "IdC", "builder-id", "IAM"] {
        cred.auth_method = Some(m.to_string());
        assert!(cred.is_idc(), "{m}");
    }
    for m in ["social", "external_idp"] {
        cred.auth_method = Some(m.to_string());
        assert!(!cred.is_idc(), "{m}");
    }

    // 缺失 / 空 / 仍是 BuilderId 占位符都视为“没有真实 ARN”
    for arn in [
        None,
        Some(""),
        Some("  "),
        Some(BUILDER_ID_PLACEHOLDER_PROFILE_ARN),
    ] {
        cred.profile_arn = arn.map(str::to_string);
        assert!(cred.has_no_real_profile_arn(), "{arn:?}");
    }
    cred.profile_arn =
        Some("arn:aws:codewhisperer:us-east-1:123456789012:profile/REALTENANT".to_string());
    assert!(!cred.has_no_real_profile_arn());
}

#[test]
fn test_fill_missing_profile_arn_skips_external_idp_and_unknown() {
    // 企业 IdC 与未知类型不补全：真实 ARN 因租户而异，
    // 保留 None 交由数据面 400 触发 ProfileArnMissing 禁用
    for method in ["external_idp", "enterprise", "unknown"] {
        let mut cred = KiroCredentials::default();
        cred.auth_method = Some(method.to_string());
        assert!(
            !cred.fill_missing_profile_arn(),
            "auth_method={method} 不应补全"
        );
        assert!(
            cred.profile_arn.is_none(),
            "auth_method={method} 应保持 None"
        );
    }
}

#[test]
fn test_to_json() {
    let creds = KiroCredentials {
        id: None,
        access_token: Some("token".to_string()),
        sso_access_token: None,
        refresh_token: None,
        profile_arn: None,
        expires_at: None,
        auth_method: Some("social".to_string()),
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
    assert!(json.contains("accessToken"));
    assert!(json.contains("authMethod"));
    assert!(!json.contains("refreshToken"));
    // priority 为 0 时不序列化
    assert!(!json.contains("priority"));
}

#[test]
fn test_default_credentials_path() {
    assert_eq!(
        KiroCredentials::default_credentials_path(),
        "credentials.json"
    );
}

#[test]
fn test_priority_default() {
    let json = r#"{"refreshToken": "test"}"#;
    let creds = KiroCredentials::from_json(json).unwrap();
    assert_eq!(creds.priority, 0);
}

#[test]
fn test_priority_explicit() {
    let json = r#"{"refreshToken": "test", "priority": 5}"#;
    let creds = KiroCredentials::from_json(json).unwrap();
    assert_eq!(creds.priority, 5);
}

#[test]
fn test_credentials_config_single() {
    let json = r#"{"refreshToken": "test", "expiresAt": "2025-12-31T00:00:00Z"}"#;
    let config: CredentialsConfig = serde_json::from_str(json).unwrap();
    assert!(matches!(config, CredentialsConfig::Single(_)));
    assert_eq!(config.len(), 1);
}

#[test]
fn test_credentials_config_multiple() {
    let json = r#"[
            {"refreshToken": "test1", "priority": 1},
            {"refreshToken": "test2", "priority": 0}
        ]"#;
    let config: CredentialsConfig = serde_json::from_str(json).unwrap();
    assert!(matches!(config, CredentialsConfig::Multiple(_)));
    assert_eq!(config.len(), 2);
}

#[test]
fn test_credentials_config_priority_sorting() {
    let json = r#"[
            {"refreshToken": "t1", "priority": 2},
            {"refreshToken": "t2", "priority": 0},
            {"refreshToken": "t3", "priority": 1}
        ]"#;
    let config: CredentialsConfig = serde_json::from_str(json).unwrap();
    let list = config.into_sorted_credentials();

    // 验证按优先级排序
    assert_eq!(list[0].refresh_token, Some("t2".to_string())); // priority 0
    assert_eq!(list[1].refresh_token, Some("t3".to_string())); // priority 1
    assert_eq!(list[2].refresh_token, Some("t1".to_string())); // priority 2
}
