// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! DTO 序列化契约与上游响应解析测试：锁定 camelCase 字段名与解析兼容性。

use crate::admin::kiro_login::social::parse_social_token_response;
use serde_json::json;

#[test]
fn social_token_response_accepts_camel_case() {
    let data = json!({
        "accessToken": "at",
        "refreshToken": "rt",
        "profileArn": "arn:aws:codewhisperer:us-east-1:1:profile/P",
        "expiresIn": 3600
    });
    let parsed = parse_social_token_response(&data.to_string()).expect("camelCase 应可解析");
    assert_eq!(parsed.access_token.as_deref(), Some("at"));
    assert_eq!(parsed.refresh_token.as_deref(), Some("rt"));
    assert_eq!(parsed.expires_in, Some(3600));
    assert!(parsed.profile_arn.is_some());
}

#[test]
fn social_token_response_accepts_snake_case() {
    let data = json!({
        "access_token": "at",
        "refresh_token": "rt",
        "profile_arn": "arn:aws:codewhisperer:us-east-1:1:profile/P",
        "expires_in": 1800
    });
    let parsed = parse_social_token_response(&data.to_string()).expect("snake_case 应可解析");
    assert_eq!(parsed.access_token.as_deref(), Some("at"));
    assert_eq!(parsed.expires_in, Some(1800));
}

#[test]
fn device_poll_response_serializes_camel_case() {
    use crate::admin::types::{KiroDevicePollResponse, KiroDevicePollStatus};
    let resp = KiroDevicePollResponse {
        status: KiroDevicePollStatus::Pending,
        interval: 5,
        slow_down: true,
        credential_id: None,
        message: None,
    };
    let value = serde_json::to_value(&resp).unwrap();
    assert_eq!(value["status"], "pending");
    assert_eq!(value["interval"], 5);
    assert_eq!(value["slowDown"], true);
    // None 字段必须省略
    assert!(value.get("credentialId").is_none());
    assert!(value.get("message").is_none());
}

#[test]
fn device_poll_response_completed_serializes_camel_case() {
    use crate::admin::types::{KiroDevicePollResponse, KiroDevicePollStatus};
    let resp = KiroDevicePollResponse {
        status: KiroDevicePollStatus::Completed,
        interval: 5,
        slow_down: false,
        credential_id: Some(7),
        message: Some("ok".to_string()),
    };
    let value = serde_json::to_value(&resp).unwrap();
    assert_eq!(value["status"], "completed");
    assert_eq!(value["credentialId"], 7);
    assert_eq!(value["message"], "ok");
}

#[test]
fn device_start_response_serializes_camel_case() {
    use crate::admin::types::StartKiroDeviceLoginResponse;
    let resp = StartKiroDeviceLoginResponse {
        session: "s".to_string(),
        user_code: "ABCD-EFGH".to_string(),
        verification_uri_complete: "https://example".to_string(),
        interval: 5,
        expires_at: "600".to_string(),
    };
    let value = serde_json::to_value(&resp).unwrap();
    assert_eq!(value["userCode"], "ABCD-EFGH");
    assert_eq!(value["verificationUriComplete"], "https://example");
    assert_eq!(value["expiresAt"], "600");
}

#[test]
fn social_start_response_serializes_camel_case() {
    use crate::admin::types::StartKiroSocialLoginResponse;
    let resp = StartKiroSocialLoginResponse {
        auth_url: "https://app.kiro.dev/signin?x=1".to_string(),
        session: "st".to_string(),
        redirect_uri: "http://127.0.0.1:3128".to_string(),
    };
    let value = serde_json::to_value(&resp).unwrap();
    assert_eq!(value["authUrl"], "https://app.kiro.dev/signin?x=1");
    assert_eq!(value["redirectUri"], "http://127.0.0.1:3128");
}
