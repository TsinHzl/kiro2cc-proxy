//! 账号维度用量接口按模型过滤的 handler 测试（自 `api_keys.rs` 的 `mod tests` 外移）。

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;

use super::download_credential_usage_records;
use super::get_credential_today_summary;
use super::get_credential_usage_records;
use super::get_credential_usage_summary;
use super::tests::{admin_state_with_usage_tracker, parse_test_query, utc_at};

/// 为账号 7 播种「今日 opus / 今日 sonnet / 昨日 sonnet」三条记录
fn state_with_credential_7_mixed_models() -> (
    crate::admin::middleware::AdminState,
    std::sync::Arc<crate::model::usage::UsageTracker>,
    super::tests::TempDirGuard,
) {
    let (state, tracker, guard) = admin_state_with_usage_tracker();
    let insert = |model: &str, at: &str, cost: f64| {
        let rec = crate::model::usage::UsageRecord {
            api_key_id: 1,
            credential_id: Some(7),
            codex_account_label: None,
            codex: None,
            model: model.to_string(),
            input_tokens: 100,
            output_tokens: 20,
            estimated_cost: cost,
            credits_used: Some(cost * 2.0),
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
    };
    let cst = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
    let today = chrono::Utc::now().with_timezone(&cst).date_naive();
    let today_iso = format!("{today}T02:00:00+08:00");
    let yesterday_iso = format!("{}T02:00:00+08:00", today - chrono::Duration::days(1));
    insert("claude-opus-4.6", &today_iso, 1.0);
    insert("claude-sonnet-4.5", &today_iso, 2.0);
    insert("claude-sonnet-4.5", &yesterday_iso, 4.0);
    (state, tracker, guard)
}

#[tokio::test]
async fn credential_usage_records_filter_by_model() {
    let (state, _tracker, _guard) = state_with_credential_7_mixed_models();
    let params = parse_test_query("model=claude-opus-4-6&page=1&page_size=50");
    let response =
        get_credential_usage_records(State(state), Path(7), axum::extract::Query(params))
            .await
            .into_response();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["total"], 1);
    assert_eq!(json["records"][0]["model"], "claude-opus-4.6");
}

#[tokio::test]
async fn credential_usage_summary_filter_by_model() {
    let (state, _tracker, _guard) = state_with_credential_7_mixed_models();
    let params = parse_test_query("model=claude-sonnet-4-5");
    let response =
        get_credential_usage_summary(State(state), Path(7), axum::extract::Query(params))
            .await
            .into_response();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["totalRequests"], 2);
    assert!((json["totalCost"].as_f64().unwrap() - 6.0).abs() < 1e-9);
}

#[tokio::test]
async fn credential_today_summary_filter_by_model() {
    let (state, _tracker, _guard) = state_with_credential_7_mixed_models();
    let params = parse_test_query("model=claude-sonnet-4-5");
    let response =
        get_credential_today_summary(State(state), Path(7), axum::extract::Query(params))
            .await
            .into_response();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["totalRequests"], 1);
    assert!((json["totalCost"].as_f64().unwrap() - 2.0).abs() < 1e-9);
}

#[tokio::test]
async fn credential_usage_csv_filter_by_model() {
    let (state, _tracker, _guard) = state_with_credential_7_mixed_models();
    let params = parse_test_query("model=claude-opus-4-6");
    let response =
        download_credential_usage_records(State(state), Path(7), axum::extract::Query(params))
            .await;
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let csv = String::from_utf8(body.to_vec()).unwrap();
    assert_eq!(csv.trim_end().split("\r\n").count(), 2, "表头 + 1 条");
    assert!(csv.contains("claude-opus-4.6"));
    assert!(!csv.contains("claude-sonnet-4.5"));
}
