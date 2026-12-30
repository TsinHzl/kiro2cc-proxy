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
async fn codex_today_returns_one_calendar_day() {
    let (state, _tracker, guard) = admin_state_with_usage_tracker();
    let path = guard.0.join("accounts.json");
    let rows = serde_json::json!([{
        "id": 1, "email": "test@example.invalid", "chatgptAccountId": "sample",
        "planType": "free", "accessToken": "sample", "createdAt": "2026-01-01T00:00:00Z"
    }]);
    std::fs::write(&path, rows.to_string()).unwrap();
    let svc = crate::codex::CodexService::new(path, None, Default::default()).unwrap();
    let today = || (chrono::Utc::now() + chrono::Duration::hours(8)).date_naive();
    let before = today();
    let response = super::get_codex_usage_stats(
        State(state.with_codex(svc)),
        Path(1),
        axum::extract::Query(parse_test_query("days=1")),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 65536)
        .await
        .unwrap();
    let data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let after = today();
    let actual = data["fromDate"].as_str().unwrap();
    assert!(actual == before.to_string() || actual == after.to_string());
    assert_eq!(data["fromDate"], data["toDate"]);
    assert_eq!(data["total"]["requests"], 0);
}

#[tokio::test]
async fn codex_account_today_matches_usage_log() {
    use chrono::{Duration, Utc};
    use serde_json::{Value, json};

    let (state, tracker, guard) = admin_state_with_usage_tracker();
    let path = guard.0.join("accounts.json");
    let accounts = [1, 2].map(|id| {
        json!({
            "id": id, "email": "test@example.invalid", "chatgptAccountId": id.to_string(),
            "planType": "free", "accessToken": "sample", "createdAt": "2026-01-01T00:00:00Z"
        })
    });
    std::fs::write(&path, serde_json::to_vec(&accounts).unwrap()).unwrap();
    let svc = crate::codex::CodexService::new(path, None, Default::default()).unwrap();
    let account = svc.store.get(1).unwrap().usage_identity();
    let mut old = account;
    old.created_at -= Duration::days(1);
    let today = (Utc::now() + Duration::hours(8)).date_naive();
    let start = utc_at(&format!("{today}T00:00:00+08:00"));
    let before = start - Duration::seconds(1);
    let utc_midnight = start + Duration::hours(8);
    for (key, identity, at, model, input, output) in [
        (0, account, before, "gpt-6.3-astra", 100, 10),
        (1, account, before, "gpt-6.3-astra", 100, 10),
        (1, account, start, "gpt-6.3-astra", 100, 10),
        (1, account, start, "gpt-5.5", 20, 5),
        (2, account, utc_midnight, "gpt-6.3-astra", 100, 10),
        (1, old, start, "gpt-6.3-astra", 100, 10),
    ] {
        let row = serde_json::from_value(json!({
            "apiKeyId": key, "model": model, "createdAt": at,
            "codex": {"account": identity, "retried": false},
            "inputTokens": input, "outputTokens": output, "cacheReadInputTokens": 10, "estimatedCost": 0.0
        })).unwrap();
        tracker.daily.write().add(&row);
    }
    svc.store.record_success(1, 100, 10);
    svc.store.record_error(2, "test");
    let state = state.with_codex(svc);
    let query = parse_test_query("source=codex&codex_account_id=1");
    let log =
        tracker.get_daily_summaries_filtered(super::parse_log_filter(&state, &query).unwrap());
    assert_eq!(log[0].total_requests, 3);
    assert_eq!(log[0].total_input_tokens + log[0].total_output_tokens, 245);
    let response = crate::codex::admin::list_accounts(State(state)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), 65536)
        .await
        .unwrap();
    let data: Value = serde_json::from_slice(&bytes).unwrap();
    let rows = &data["accounts"];
    assert_eq!(rows[0]["todayRequests"], log[0].total_requests);
    assert_eq!(
        rows[0]["todayTokens"],
        log[0].total_input_tokens + log[0].total_output_tokens
    );
    assert_eq!(rows[1]["todayRequests"], 0);
    assert_eq!(rows[1]["errorRequests"], 1);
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

/// 明细分页接口补齐 apiKeyName / apiKeyMasked 与模型公开定价快照；
/// 未收录公开定价的模型 pricing 省略（None），主密钥（api_key_id=0）无 Key 名。
#[tokio::test]
async fn test_usage_records_fill_api_key_metadata_and_pricing() {
    use crate::model::api_key::ApiKeyManager;
    use crate::model::usage::UsageRecord;

    let guard = TempDirGuard::new();
    let tracker = std::sync::Arc::new(
        crate::model::usage::UsageTracker::load(guard.0.join("api_key_usage.json")).unwrap(),
    );
    let keys_path = guard.0.join("keys.json");
    let long_key = "sk-0123456789abcdefghijklmnop";
    let bytes = serde_json::to_vec(&[
        serde_json::from_value::<crate::model::api_key::ApiKey>(serde_json::json!({
            "id": 1, "key": long_key, "name": "长 Key", "enabled": true,
            "createdAt": "2026-01-01T00:00:00Z"
        }))
        .unwrap(),
        serde_json::from_value::<crate::model::api_key::ApiKey>(serde_json::json!({
            "id": 2, "key": "sk-short", "name": "短 Key", "enabled": true,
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

    for (api_key_id, model, at) in [
        (0u32, "claude-opus-4.6", "2026-10-02T02:00:00Z"),
        (1, "claude-opus-4.6", "2026-10-02T03:00:00Z"),
        (2, "some-unpriced-model", "2026-10-02T04:00:00Z"),
        (1, "gpt-6.3-astra", "2026-10-02T05:00:00Z"),
    ] {
        let rec = UsageRecord {
            api_key_id,
            credential_id: Some(7),
            codex_account_label: None,
            codex: None,
            model: model.to_string(),
            input_tokens: 100,
            output_tokens: 20,
            estimated_cost: 0.01,
            credits_used: Some(0.02),
            cache_read_input_tokens: None,
            cache_creation_input_tokens: None,
            cache_creation_5m_input_tokens: 0,
            cache_creation_1h_input_tokens: 0,
            created_at: utc_at(at),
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

    let params = parse_test_query("from=2026-10-02&to=2026-10-02&page=1&page_size=10");
    let response = super::get_usage_records(State(state), axum::extract::Query(params))
        .await
        .into_response();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let page: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let records = page["records"].as_array().unwrap();
    assert_eq!(records.len(), 4);

    // 落库顺序即升序，newest-first 分页：gpt-6.3-astra（Key 1）→ unpriced → opus（Key 1）→ 主密钥
    assert_eq!(records[0]["model"], "gpt-6.3-astra");
    assert_eq!(records[0]["apiKeyId"], 1);
    assert_eq!(records[0]["apiKeyName"], "长 Key");
    assert_eq!(records[0]["apiKeyMasked"], "sk-0123...mnop");
    assert_eq!(records[0]["pricing"]["input"], 8.0);
    assert_eq!(records[0]["pricing"]["cacheRead"], 0.4);
    assert_eq!(records[0]["pricing"]["output"], 40.0);

    assert_eq!(records[1]["model"], "some-unpriced-model");
    assert!(
        records[1].get("pricing").is_none(),
        "未收录定价的模型省略 pricing"
    );
    assert_eq!(records[1]["apiKeyName"], "短 Key");
    assert_eq!(records[1]["apiKeyMasked"], "****");

    assert_eq!(records[2]["model"], "claude-opus-4.6");
    assert_eq!(records[2]["pricing"]["input"], 5.0);
    assert_eq!(records[2]["pricing"]["cacheRead"], 0.5);
    assert_eq!(records[2]["pricing"]["output"], 25.0);

    // 主密钥（id=0）：无 Key 名称/脱敏
    assert_eq!(records[3]["apiKeyId"], 0);
    assert!(records[3].get("apiKeyName").is_none());
    assert!(records[3].get("apiKeyMasked").is_none());
    assert_eq!(records[3]["pricing"]["input"], 5.0);
}

#[test]
fn usage_filter_treats_blank_codex_account_id_as_unset() {
    let state = super::tests::empty_admin_state();
    for query in [
        "codex_account_id=",
        "codex_account_id= ",
        "api_key_id=&codex_account_id=",
    ] {
        let filter = super::parse_usage_filter(&state, &parse_test_query(query))
            .unwrap_or_else(|e| panic!("{query}: {e}"));
        assert!(filter.codex.is_none(), "{query}");
    }
    // 非空但非法的值仍然报错
    assert!(super::parse_usage_filter(&state, &parse_test_query("codex_account_id=abc")).is_err());
}

#[test]
fn usage_filter_source_accepts_kiro_codex_and_blank() {
    use crate::model::usage::UsageSource;
    let state = super::tests::empty_admin_state();
    for query in ["source=", "source= ", "source=&api_key_id="] {
        let filter = super::parse_usage_filter(&state, &parse_test_query(query))
            .unwrap_or_else(|e| panic!("{query}: {e}"));
        assert!(filter.source.is_none(), "{query}");
    }
    assert_eq!(
        super::parse_usage_filter(&state, &parse_test_query("source=kiro"))
            .unwrap()
            .source,
        Some(UsageSource::Kiro)
    );
    assert_eq!(
        super::parse_usage_filter(&state, &parse_test_query("source=CODEX"))
            .unwrap()
            .source,
        Some(UsageSource::Codex)
    );
    for query in ["source=kiro,codex", "source=openai"] {
        assert!(
            super::parse_usage_filter(&state, &parse_test_query(query)).is_err(),
            "{query}"
        );
    }
    // 来源与账号筛选冲突时返回错误，避免静默返回空数据
    let err = super::parse_usage_filter(&state, &parse_test_query("source=codex&credential_id=7"))
        .expect_err("source=codex + Kiro 账号应被拒绝");
    assert_eq!(err, "source 与账号筛选冲突");
    // 来源与账号属于同一侧时不冲突
    assert!(
        super::parse_usage_filter(&state, &parse_test_query("source=kiro&credential_id=7")).is_ok()
    );
}
