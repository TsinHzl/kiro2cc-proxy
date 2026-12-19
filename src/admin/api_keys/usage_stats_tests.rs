//! 「使用详情」用量统计端点的 handler 测试（自 `api_keys.rs` 的 `mod tests` 外移）。

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;

use super::get_credential_usage_stats;
use super::tests::{
    TempDirGuard, admin_state_with_usage_tracker, empty_admin_state, parse_test_query, utc_at,
};

async fn call_credential_usage_stats(
    state: crate::admin::middleware::AdminState,
    id: u64,
    query: &str,
) -> (StatusCode, serde_json::Value) {
    let params = parse_test_query(query);
    let response = get_credential_usage_stats(State(state), Path(id), axum::extract::Query(params))
        .await
        .into_response();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("读取响应体失败");
    (
        status,
        serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null),
    )
}

#[tokio::test]
async fn test_credential_usage_stats_days_validation_and_503() {
    let (state, tracker, _guard) = admin_state_with_usage_tracker();
    let rec = crate::model::usage::UsageRecord {
        api_key_id: 1,
        credential_id: Some(7),
        codex_account_label: None,
        codex: None,
        model: "claude-opus-4.6".to_string(),
        input_tokens: 100,
        output_tokens: 20,
        estimated_cost: 1.0,
        credits_used: Some(1.0),
        cache_read_input_tokens: None,
        cache_creation_input_tokens: None,
        cache_creation_5m_input_tokens: 0,
        cache_creation_1h_input_tokens: 0,
        created_at: utc_at("2026-10-01T02:00:00Z"),
        client_ip: None,
        effort: None,
        first_token_ms: None,
        duration_ms: None,
        thinking_token_count: None,
        is_stream: Some(true),
        user_agent: None,
        outcome: None,
        error_message: None,
        protocol: None,
    };
    tracker.daily.write().add(&rec);
    tracker.records.write().push(rec);

    // 非法 days → 400
    let (status, _) = call_credential_usage_stats(state.clone(), 7, "days=-1").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = call_credential_usage_stats(state.clone(), 7, "days=abc").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 缺省 days=30
    let (status, body) = call_credential_usage_stats(state.clone(), 7, "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["periodDays"], 30);
    assert_eq!(body["credentialId"], 7);
    assert!(body["quality"].is_object());
    assert!(body["history"].is_array());
    assert!(body["models"].is_array());
    assert!(body["byApiKey"].is_array());

    // days=0 全部
    let (status, body) = call_credential_usage_stats(state.clone(), 7, "days=0").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["periodDays"], 0);
    assert_eq!(body["fromDate"], "2026-10-01");

    // days=999 钳制 366
    let (status, body) = call_credential_usage_stats(state.clone(), 7, "days=999").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["periodDays"], 366);

    // 未启用用量追踪 → 503
    let response = get_credential_usage_stats(
        State(empty_admin_state()),
        Path(7),
        axum::extract::Query(std::collections::HashMap::new()),
    )
    .await
    .into_response();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn test_credential_usage_stats_fills_api_key_name_and_masking() {
    use crate::model::api_key::ApiKeyManager;
    use crate::model::usage::UsageRecord;

    let guard = TempDirGuard::new();
    let tracker = std::sync::Arc::new(
        crate::model::usage::UsageTracker::load(guard.0.join("api_key_usage.json")).unwrap(),
    );
    let keys_path = guard.0.join("keys.json");
    let long_key = "sk-0123456789abcdefghijklmnop";
    let short_key = "sk-short";
    let bytes = serde_json::to_vec(&[
        serde_json::from_value::<crate::model::api_key::ApiKey>(serde_json::json!({
            "id": 1, "key": long_key, "name": "长 Key", "enabled": true,
            "createdAt": "2026-01-01T00:00:00Z"
        }))
        .unwrap(),
        serde_json::from_value::<crate::model::api_key::ApiKey>(serde_json::json!({
            "id": 2, "key": short_key, "name": "短 Key", "enabled": true,
            "createdAt": "2026-01-01T00:00:00Z"
        }))
        .unwrap(),
    ])
    .unwrap();
    std::fs::write(&keys_path, &bytes).unwrap();
    let manager = std::sync::Arc::new(ApiKeyManager::load(keys_path).unwrap());
    let state = empty_admin_state()
        .with_usage_tracker(tracker.clone())
        .with_api_key_manager(manager);

    for (api_key_id, created_at) in [
        (0u32, "2026-10-02T02:00:00Z"),
        (1, "2026-10-02T03:00:00Z"),
        (2, "2026-10-02T04:00:00Z"),
        (99, "2026-10-02T05:00:00Z"),
    ] {
        let rec = UsageRecord {
            api_key_id,
            credential_id: Some(7),
            codex_account_label: None,
            codex: None,
            model: "claude-opus-4.6".to_string(),
            input_tokens: 100,
            output_tokens: 20,
            estimated_cost: 1.0,
            credits_used: Some(1.0),
            cache_read_input_tokens: None,
            cache_creation_input_tokens: None,
            cache_creation_5m_input_tokens: 0,
            cache_creation_1h_input_tokens: 0,
            created_at: utc_at(created_at),
            client_ip: None,
            effort: None,
            first_token_ms: None,
            duration_ms: None,
            thinking_token_count: None,
            is_stream: Some(true),
            user_agent: None,
            outcome: None,
            error_message: None,
            protocol: None,
        };
        tracker.daily.write().add(&rec);
        tracker.records.write().push(rec);
    }

    let (status, body) = call_credential_usage_stats(state, 7, "days=0").await;
    assert_eq!(status, StatusCode::OK);
    let keys = body["byApiKey"].as_array().unwrap();
    assert_eq!(keys.len(), 4);
    let by_id = |id: u64| {
        keys.iter()
            .find(|k| k["apiKeyId"] == id)
            .unwrap_or_else(|| panic!("缺少 apiKeyId={id}"))
    };
    // 主密钥：名称为 null
    assert!(by_id(0)["apiKeyName"].is_null());
    assert!(by_id(0)["apiKeyMasked"].is_null());
    // 长 Key：名称 + 前 7 + ... + 末 4
    assert_eq!(by_id(1)["apiKeyName"], "长 Key");
    assert_eq!(by_id(1)["apiKeyMasked"], "sk-0123...mnop");
    // 短 Key（≤ 14）一律掩码，不原样展示
    assert_eq!(by_id(2)["apiKeyName"], "短 Key");
    assert_eq!(by_id(2)["apiKeyMasked"], "****");
    // 已删除 Key：名称与脱敏均为 null
    assert!(by_id(99)["apiKeyName"].is_null());
    assert!(by_id(99)["apiKeyMasked"].is_null());
}
