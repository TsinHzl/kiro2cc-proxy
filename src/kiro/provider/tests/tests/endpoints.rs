//! 多端点 LB：select_endpoint、amz_target 注入、IDE 身份头与重试池大小（自 tests.rs 拆分，纯代码搬移）。

use super::*;

// -------- 多端点 LB: select_endpoint + amz_target 注入 --------

#[test]
fn test_select_endpoint_skips_throttled_buckets() {
    let mut config = Config::default();
    config.region = "us-east-1".to_string();
    let mut creds = KiroCredentials::default();
    creds.id = Some(1);
    creds.refresh_token = Some("a".repeat(150));
    let provider = create_test_provider(config, creds.clone());

    // 封禁 Ide 与 Runtime 两个桶
    provider
        .endpoint_registry
        .throttle(1, EndpointName::Ide, BUCKET_THROTTLE_DURATION);
    provider
        .endpoint_registry
        .throttle(1, EndpointName::Runtime, BUCKET_THROTTLE_DURATION);

    let picked = provider
        .select_endpoint(&creds, 0)
        .expect("应跳过封禁桶返回剩余端点");
    assert_eq!(picked.name, EndpointName::Codewhisperer);
}

#[test]
fn test_select_endpoint_attempt_offset_rotates_endpoints() {
    let mut config = Config::default();
    config.region = "us-east-1".to_string();
    let mut creds = KiroCredentials::default();
    creds.id = Some(2);
    creds.refresh_token = Some("a".repeat(150));
    let provider = create_test_provider(config, creds.clone());

    // 4 桶均未封禁：attempt=0/1/2/3 应轮询 Ide/Runtime/Codewhisperer/Amazonq
    assert_eq!(
        provider.select_endpoint(&creds, 0).unwrap().name,
        EndpointName::Ide
    );
    assert_eq!(
        provider.select_endpoint(&creds, 1).unwrap().name,
        EndpointName::Runtime
    );
    assert_eq!(
        provider.select_endpoint(&creds, 2).unwrap().name,
        EndpointName::Codewhisperer
    );
    assert_eq!(
        provider.select_endpoint(&creds, 3).unwrap().name,
        EndpointName::Amazonq
    );
    // attempt=4 回卷到 Ide
    assert_eq!(
        provider.select_endpoint(&creds, 4).unwrap().name,
        EndpointName::Ide
    );
}

#[test]
fn test_select_endpoint_returns_none_when_all_throttled() {
    let mut config = Config::default();
    config.region = "us-east-1".to_string();
    let mut creds = KiroCredentials::default();
    creds.id = Some(3);
    creds.refresh_token = Some("a".repeat(150));
    let provider = create_test_provider(config, creds.clone());

    // 封禁全部 4 桶
    for name in EndpointName::ALL {
        provider
            .endpoint_registry
            .throttle(3, name, BUCKET_THROTTLE_DURATION);
    }

    assert!(provider.select_endpoint(&creds, 0).is_none());
}

#[test]
fn test_select_endpoint_respects_account_preferred_order() {
    let mut config = Config::default();
    config.region = "us-east-1".to_string();
    let mut creds = KiroCredentials::default();
    creds.id = Some(4);
    creds.refresh_token = Some("a".repeat(150));
    // 账号声明首选 Runtime
    creds.endpoint = Some(vec![EndpointName::Runtime]);
    let provider = create_test_provider(config, creds.clone());

    // attempt=0 应选 Runtime（首选在首）
    assert_eq!(
        provider.select_endpoint(&creds, 0).unwrap().name,
        EndpointName::Runtime
    );
    // attempt=1 跳过 Runtime → Ide（默认序下一个）
    assert_eq!(
        provider.select_endpoint(&creds, 1).unwrap().name,
        EndpointName::Ide
    );
}

#[test]
fn test_build_headers_injects_amz_target_for_codewhisperer_endpoint() {
    let mut config = Config::default();
    config.region = "us-east-1".to_string();
    config.kiro_version = "0.8.0".to_string();
    let mut creds = KiroCredentials::default();
    creds.id = Some(5);
    creds.refresh_token = Some("a".repeat(150));

    let provider = create_test_provider(config, creds.clone());
    let ctx = CallContext {
        id: 5,
        credentials: creds,
        token: "tok".to_string(),
    };
    let endpoint = Endpoint::by_name(EndpointName::Codewhisperer, "us-east-1");
    let headers = provider
        .build_headers(&ctx, "{}", 0, &endpoint, None)
        .unwrap();

    assert_eq!(
        headers.get("x-amz-target").unwrap(),
        "AmazonCodeWhispererStreamingService.GenerateAssistantResponse"
    );
    assert_eq!(
        headers.get("host").unwrap(),
        "codewhisperer.us-east-1.amazonaws.com"
    );
}

#[test]
fn test_build_headers_omits_amz_target_for_ide_endpoint() {
    let mut config = Config::default();
    config.region = "us-east-1".to_string();
    let mut creds = KiroCredentials::default();
    creds.id = Some(6);
    creds.refresh_token = Some("a".repeat(150));

    let provider = create_test_provider(config, creds.clone());
    let ctx = CallContext {
        id: 6,
        credentials: creds,
        token: "tok".to_string(),
    };
    let endpoint = Endpoint::by_name(EndpointName::Ide, "us-east-1");
    let headers = provider
        .build_headers(&ctx, "{}", 0, &endpoint, None)
        .unwrap();

    assert!(headers.get("x-amz-target").is_none());
    assert_eq!(headers.get("host").unwrap(), "q.us-east-1.amazonaws.com");
}

fn ide_identity_headers(
    ide_identity: bool,
    auth_method: Option<&str>,
    attempt: usize,
    invocation_id: Option<&str>,
) -> reqwest::header::HeaderMap {
    let mut config = Config::default();
    config.region = "us-east-1".to_string();
    config.ide_identity = ide_identity;
    let mut creds = KiroCredentials::default();
    creds.id = Some(7);
    creds.refresh_token = Some("a".repeat(150));
    creds.auth_method = auth_method.map(str::to_string);

    let provider = create_test_provider(config, creds.clone());
    let ctx = CallContext {
        id: 7,
        credentials: creds,
        token: "tok".to_string(),
    };
    let endpoint = Endpoint::by_name(EndpointName::Ide, "us-east-1");
    provider
        .build_headers(&ctx, "{}", attempt, &endpoint, invocation_id)
        .unwrap()
}

#[test]
fn test_ide_identity_off_keeps_legacy_headers() {
    let headers = ide_identity_headers(false, Some("idc"), 0, None);
    let ua = headers.get("user-agent").unwrap().to_str().unwrap();
    assert!(ua.contains("api/codewhispererstreaming#1.0.27 m/E"));
    assert!(!ua.contains("kiroruntime"));
    assert!(headers.get("x-amzn-kiro-client-attribution").is_none());
    assert!(headers.get("x-amzn-kiro-attempt").is_none());
    assert!(headers.get("TokenType").is_none());
}

#[test]
fn test_ide_identity_on_sets_ide_headers() {
    let headers = ide_identity_headers(true, Some("social"), 0, None);
    let ua = headers.get("user-agent").unwrap().to_str().unwrap();
    assert!(ua.contains("api/kiroruntime#1.0.0 m/N"));
    assert!(ua.contains("KAS/0.66.89 acp-client/kiro-ide"));
    let amz_ua = headers.get("x-amz-user-agent").unwrap().to_str().unwrap();
    assert!(amz_ua.starts_with("aws-sdk-js/1.0.0 KiroIDE-"));
    assert_eq!(
        headers.get("x-amzn-kiro-client-attribution").unwrap(),
        "kiro-ide"
    );
    assert_eq!(headers.get("x-amzn-kiro-attempt").unwrap(), "1;max=3");
    assert_eq!(headers.get("amz-sdk-request").unwrap(), "attempt=1; max=3");
    assert!(headers.get("TokenType").is_none());
}

#[test]
fn test_ide_identity_on_clamps_attempt_to_max() {
    let headers = ide_identity_headers(true, Some("social"), 7, None);
    assert_eq!(headers.get("x-amzn-kiro-attempt").unwrap(), "3;max=3");
    assert_eq!(headers.get("amz-sdk-request").unwrap(), "attempt=3; max=3");
}

#[test]
fn test_ide_identity_on_sets_sso_oidc_for_idc() {
    let headers = ide_identity_headers(true, Some("idc"), 0, None);
    assert_eq!(headers.get("TokenType").unwrap(), "SSO_OIDC");
    let headers = ide_identity_headers(true, Some("builder-id"), 0, None);
    assert_eq!(headers.get("TokenType").unwrap(), "SSO_OIDC");
}

#[test]
fn test_ide_identity_keeps_external_idp_token_type() {
    let headers = ide_identity_headers(true, Some("external_idp"), 0, None);
    assert_eq!(headers.get("TokenType").unwrap(), "EXTERNAL_IDP");
}

#[test]
fn test_invocation_id_reused_when_provided() {
    let id = "11111111-2222-4333-8444-555555555555";
    let a = ide_identity_headers(true, Some("idc"), 0, Some(id));
    let b = ide_identity_headers(true, Some("idc"), 1, Some(id));
    assert_eq!(a.get("amz-sdk-invocation-id").unwrap(), id);
    assert_eq!(b.get("amz-sdk-invocation-id").unwrap(), id);
}

#[test]
fn test_invocation_id_random_when_absent() {
    let a = ide_identity_headers(false, None, 0, None);
    let b = ide_identity_headers(false, None, 0, None);
    assert_ne!(
        a.get("amz-sdk-invocation-id").unwrap(),
        b.get("amz-sdk-invocation-id").unwrap()
    );
}

fn pool_provider(disabled_flags: &[bool]) -> KiroProvider {
    let creds: Vec<KiroCredentials> = disabled_flags
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let mut c = KiroCredentials::default();
            c.id = Some(i as u64 + 1);
            c.refresh_token = Some("a".repeat(150));
            c.disabled = *d;
            c
        })
        .collect();
    let tm = MultiTokenManager::new(Config::default(), creds, None, None, false).unwrap();
    KiroProvider::new(Arc::new(tm))
}

#[test]
fn test_retry_pool_size_excludes_disabled_credentials() {
    let provider = pool_provider(&[false, true, true]);
    assert_eq!(provider.retry_pool_size(&[]), 1);
}

#[test]
fn test_retry_pool_size_at_least_one_when_all_disabled() {
    let provider = pool_provider(&[true, true]);
    assert_eq!(provider.retry_pool_size(&[]), 1);
}

#[test]
fn test_retry_pool_size_bound_ids_count_only_enabled() {
    let provider = pool_provider(&[false, false, false]);
    assert_eq!(provider.retry_pool_size(&[1, 2]), 2);
    assert_eq!(provider.retry_pool_size(&[]), 3);

    // 绑定 [1,2,3]，仅账号 1 启用：预算按 1 个账号算
    let provider = pool_provider(&[false, true, true]);
    assert_eq!(provider.retry_pool_size(&[1, 2, 3]), 1);
}

#[test]
fn test_retry_pool_size_bound_ids_all_disabled_at_least_one() {
    let provider = pool_provider(&[true, true]);
    assert_eq!(provider.retry_pool_size(&[1, 2]), 1);
}

#[test]
fn test_next_cred_attempt_counts_per_credential() {
    use crate::kiro::provider::retry::next_cred_attempt;
    use std::collections::HashMap;

    let mut m: HashMap<u64, usize> = HashMap::new();
    assert_eq!(next_cred_attempt(&mut m, 1), 0);
    assert_eq!(next_cred_attempt(&mut m, 1), 1);
    assert_eq!(next_cred_attempt(&mut m, 2), 0);
    assert_eq!(next_cred_attempt(&mut m, 1), 2);
}

#[test]
fn test_ide_identity_off_does_not_clamp_attempt() {
    let headers = ide_identity_headers(false, None, 7, None);
    assert_eq!(headers.get("amz-sdk-request").unwrap(), "attempt=8; max=3");
    assert!(headers.get("x-amzn-kiro-attempt").is_none());
}
