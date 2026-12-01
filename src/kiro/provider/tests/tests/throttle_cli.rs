//! 429 账号级限流（原因识别 / 等待提示 / 退避决策）与 cli 协议形态（自 tests.rs 拆分，纯代码搬移）。

use super::*;

// -------- 429 账号级限流：原因识别 / 等待提示 / 退避决策 --------

#[test]
fn test_is_account_rate_limited_reasons() {
    let yes = [
        r#"{"message":"Too many requests","reason":"USER_REQUEST_RATE_EXCEEDED"}"#,
        r#"{"reason":"CREDIT_CONSUMPTION_RATE_EXCEEDED"}"#,
        r#"{"error":{"reason":"USER_REQUEST_RATE_EXCEEDED"}}"#,
    ];
    for body in yes {
        assert!(KiroProvider::is_account_rate_limited(body), "{body}");
    }
    let no = [
        r#"{"reason":"SERVICE_REQUEST_RATE_EXCEEDED"}"#,
        r#"{"message":"Too many requests"}"#,
        "USER_REQUEST_RATE_EXCEEDED",
        "",
    ];
    for body in no {
        assert!(!KiroProvider::is_account_rate_limited(body), "{body}");
    }
}

#[test]
fn test_upstream_retry_after_priority_and_units() {
    use reqwest::header::{HeaderMap, HeaderValue};
    use std::time::Duration;

    let body = r#"{"retryAfterMilliseconds":3000}"#;
    let mut h = HeaderMap::new();
    h.insert(
        "x-amzn-kiro-ratelimit-retry-after",
        HeaderValue::from_static("1500"),
    );
    h.insert("x-amz-retry-after", HeaderValue::from_static("2500"));
    h.insert("retry-after", HeaderValue::from_static("9"));
    assert_eq!(
        KiroProvider::upstream_retry_after(&h, body),
        Some(Duration::from_millis(1500))
    );

    h.remove("x-amzn-kiro-ratelimit-retry-after");
    assert_eq!(
        KiroProvider::upstream_retry_after(&h, body),
        Some(Duration::from_millis(2500))
    );

    h.remove("x-amz-retry-after");
    assert_eq!(
        KiroProvider::upstream_retry_after(&h, body),
        Some(Duration::from_millis(3000))
    );
    // 小数毫秒向上取整
    assert_eq!(
        KiroProvider::upstream_retry_after(&h, r#"{"retryAfterMilliseconds":1200.4}"#),
        Some(Duration::from_millis(1201))
    );
    // 响应体无提示时退到 Retry-After（秒）
    assert_eq!(
        KiroProvider::upstream_retry_after(&h, "{}"),
        Some(Duration::from_secs(9))
    );

    // 0 与无法解析视为未给出
    let mut h = HeaderMap::new();
    h.insert(
        "x-amzn-kiro-ratelimit-retry-after",
        HeaderValue::from_static("0"),
    );
    h.insert("retry-after", HeaderValue::from_static("soon"));
    assert_eq!(
        KiroProvider::upstream_retry_after(&h, r#"{"retryAfterMilliseconds":0}"#),
        None
    );
    assert_eq!(
        KiroProvider::upstream_retry_after(&HeaderMap::new(), "not-json"),
        None
    );
}

#[test]
fn test_account_throttle_delay_doubles_with_jitter_and_cap() {
    use std::time::Duration;
    let within = |d: Duration, lo: u64, hi: u64| {
        d >= Duration::from_millis(lo) && d <= Duration::from_millis(hi)
    };
    for _ in 0..50 {
        let d0 = KiroProvider::account_throttle_delay(0);
        assert!(within(d0, 800, 1200), "{d0:?}");
        let d1 = KiroProvider::account_throttle_delay(1);
        assert!(within(d1, 1600, 2400), "{d1:?}");
        let big = KiroProvider::account_throttle_delay(30);
        assert!(within(big, 16_000, 24_000), "{big:?}");
    }
}

#[test]
fn test_throttle_action_branches() {
    use crate::kiro::provider::errors::ThrottleAction;
    use std::time::Duration;

    let act = KiroProvider::throttle_action;
    // 单账号池：上游提示 ≤ 20s 照等，> 20s 放弃
    assert_eq!(
        act(true, true, Some(Duration::from_secs(5)), 0),
        ThrottleAction::Retry(Duration::from_secs(5))
    );
    assert_eq!(
        act(true, false, Some(Duration::from_secs(20)), 0),
        ThrottleAction::Retry(Duration::from_secs(20))
    );
    assert_eq!(
        act(true, true, Some(Duration::from_secs(21)), 0),
        ThrottleAction::GiveUp
    );
    // 单账号池无提示：账号级走 1s 起退避，其余沿用原 2s 起退避
    match act(true, true, None, 0) {
        ThrottleAction::Retry(d) => assert!(d <= Duration::from_millis(1200), "{d:?}"),
        other => panic!("{other:?}"),
    }
    match act(true, false, None, 0) {
        ThrottleAction::Retry(d) => assert!(d >= Duration::from_millis(2000), "{d:?}"),
        other => panic!("{other:?}"),
    }
    // 多账号池：不因等待提示放弃，继续切换账号
    match act(false, true, Some(Duration::from_secs(60)), 0) {
        ThrottleAction::Retry(d) => assert!(d >= Duration::from_millis(2000), "{d:?}"),
        other => panic!("{other:?}"),
    }
}

fn cli_cred() -> KiroCredentials {
    let mut cred = KiroCredentials::default();
    cred.cli_protocol = true;
    cred.refresh_token = Some("a".repeat(150));
    cred
}

const CLI_BODY: &str = r#"{"conversationState":{"agentContinuationId":"c-1","currentMessage":{"userInputMessage":{"content":"hi","modelId":"claude-sonnet-4-6","origin":"AI_EDITOR","userInputMessageContext":{"toolResults":[{"content":[{"text":"AI_EDITOR"}]}]}}},"history":[{"userInputMessage":{"content":"q","modelId":"claude-sonnet-4-6","origin":"AI_EDITOR"}},{"assistantResponseMessage":{"content":"a"}}]}}"#;

#[test]
fn test_cli_protocol_rewrites_body() {
    let result = KiroProvider::rewrite_request_body(CLI_BODY, &cli_cred(), false);
    let v: serde_json::Value = serde_json::from_str(&result).unwrap();
    let state = &v["conversationState"];
    assert_eq!(state["agentContinuationId"], "c-1");
    let current = &state["currentMessage"]["userInputMessage"];
    assert_eq!(current["origin"], "KIRO_CLI");
    assert_eq!(current["modelId"], "claude-sonnet-4-6");
    // 工具结果正文里的同名字面量不得被改写
    assert_eq!(
        current["userInputMessageContext"]["toolResults"][0]["content"][0]["text"],
        "AI_EDITOR"
    );
    let h0 = &state["history"][0]["userInputMessage"];
    assert_eq!(h0["origin"], "KIRO_CLI");
    assert!(h0.get("modelId").is_none());
    assert_eq!(
        state["history"][1]["assistantResponseMessage"]["content"],
        "a"
    );
}

#[test]
fn test_cli_protocol_off_keeps_body_form() {
    let result = KiroProvider::rewrite_request_body(CLI_BODY, &KiroCredentials::default(), false);
    let v: serde_json::Value = serde_json::from_str(&result).unwrap();
    let state = &v["conversationState"];
    assert_eq!(state["agentContinuationId"], "c-1");
    assert_eq!(
        state["currentMessage"]["userInputMessage"]["origin"],
        "AI_EDITOR"
    );
    assert_eq!(
        state["history"][0]["userInputMessage"]["modelId"],
        "claude-sonnet-4-6"
    );
}

#[test]
fn test_base_url_for_cli_protocol_uses_root_path() {
    let provider = create_test_provider(Config::default(), KiroCredentials::default());
    let endpoint = Endpoint::by_name(EndpointName::Runtime, "us-east-1");
    assert_eq!(
        provider.base_url_for(&KiroCredentials::default(), &endpoint),
        "https://runtime.us-east-1.kiro.dev/generateAssistantResponse"
    );
    assert_eq!(
        provider.base_url_for(&cli_cred(), &endpoint),
        "https://runtime.us-east-1.kiro.dev/"
    );
}

#[test]
fn test_build_headers_cli_protocol() {
    let mut config = Config::default();
    config.region = "us-east-1".to_string();
    config.kiro_version = "0.8.0".to_string();
    config.ide_identity = true; // cli 优先：IDE 专属头不应出现
    let creds = cli_cred();
    let provider = create_test_provider(config, creds.clone());
    let ctx = CallContext {
        id: 1,
        credentials: creds,
        token: "tok".to_string(),
    };
    // amazonq 端点自带 SendMessage target，cli 形态必须覆盖
    let endpoint = Endpoint::by_name(EndpointName::Amazonq, "us-east-1");
    let headers = provider
        .build_headers(&ctx, "{}", 0, &endpoint, None)
        .unwrap();

    assert_eq!(
        headers.get(CONTENT_TYPE).unwrap(),
        "application/x-amz-json-1.0"
    );
    assert_eq!(
        headers.get("x-amz-target").unwrap(),
        "AmazonCodeWhispererStreamingService.GenerateAssistantResponse"
    );
    assert_eq!(headers.get("x-amzn-codewhisperer-optout").unwrap(), "true");
    assert!(headers.get("x-amzn-kiro-agent-mode").is_none());
    assert!(headers.get("x-amzn-kiro-client-attribution").is_none());
    assert!(headers.get("TokenType").is_none());
    let ua = headers
        .get(reqwest::header::USER_AGENT)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(ua.starts_with("aws-sdk-rust/"), "{ua}");
    // appVersion 用 kiro-cli 自身版本，不能取 IDE 的 kiro_version（会被上游判为过旧客户端）
    assert!(ua.contains("md/appVersion-2.37.1"), "{ua}");
    assert!(!ua.contains("appVersion-0.8.0"), "{ua}");
    assert!(ua.ends_with("app/AmazonQ-For-CLI"), "{ua}");
    assert!(!ua.contains("KiroIDE"), "{ua}");
    let x_ua = headers.get("x-amz-user-agent").unwrap().to_str().unwrap();
    assert!(
        x_ua.contains(" m/F ") && x_ua.ends_with("app/AmazonQ-For-CLI"),
        "{x_ua}"
    );

    // 账号内第 8 次尝试也不超过 max=3（与 aws-sdk-rust 一致）
    let headers = provider
        .build_headers(&ctx, "{}", 7, &endpoint, None)
        .unwrap();
    assert_eq!(headers.get("amz-sdk-request").unwrap(), "attempt=3; max=3");
}
