use std::sync::Arc;

use parking_lot::RwLock;

use super::*;
use crate::admin::{middleware::AdminState, service::AdminService};
use crate::anthropic::handlers::build_model_list;
use crate::kiro::token_manager::MultiTokenManager;
use crate::model::config::Config;

fn empty_admin_state() -> AdminState {
    let token_manager =
        MultiTokenManager::new(Config::default(), vec![], None, None, false).unwrap();
    let service = AdminService::new(Arc::new(token_manager));
    AdminState::new(Arc::new(RwLock::new("test-admin-key".to_string())), service)
}

#[tokio::test]
async fn test_get_admin_models_matches_build_model_list() {
    let response = get_admin_models(State(empty_admin_state()))
        .await
        .into_response();
    assert_eq!(response.status(), StatusCode::OK);

    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("读取响应体失败");
    let parsed: AdminModelsResponse = serde_json::from_slice(&body).expect("解析响应体失败");

    assert_eq!(parsed.object, "list");

    let expected_ids: std::collections::HashSet<String> =
        build_model_list().into_iter().map(|m| m.id).collect();
    let actual_ids: std::collections::HashSet<String> = parsed
        .data
        .iter()
        .map(|item| item.model.id.clone())
        .collect();
    assert_eq!(actual_ids, expected_ids);

    for id in [
        "gpt-5.6-sol",
        "gpt-5.6-terra",
        "gpt-5.6-luna",
        "claude-fable-5",
        "claude-sonnet-5",
    ] {
        assert!(actual_ids.contains(id), "模型列表应包含 {id}");
    }

    // 零账号场景下 list_available_models 必然失败，触发回退到本地静态模型表
    assert!(
        parsed
            .data
            .iter()
            .all(|item| item.rate_multiplier.is_none()),
        "无可用账号时所有模型的 rate_multiplier 应为 None"
    );
}

// ============ usage_records（区间明细端点）测试 ============

/// 测试专用临时目录：Drop 时清理，即使中途 assert! panic 也不残留
/// （标准库 unwind 会执行 Drop），避免 CI 机器上堆积垂悬目录。
struct TempDirGuard(std::path::PathBuf);

impl TempDirGuard {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "kiro2cc_admin_usage_records_{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 构造带用量追踪器的 AdminState（临时目录隔离明细与累计文件）
fn admin_state_with_usage_tracker() -> (
    AdminState,
    std::sync::Arc<crate::model::usage::UsageTracker>,
    TempDirGuard,
) {
    let guard = TempDirGuard::new();
    let tracker = std::sync::Arc::new(
        crate::model::usage::UsageTracker::load(guard.0.join("api_key_usage.json")).unwrap(),
    );
    let state = empty_admin_state().with_usage_tracker(tracker.clone());
    (state, tracker, guard)
}

/// 直接注入指定时间戳的记录（绕过 record() 的 Utc::now()，控制 CST 归属日）
fn inject_usage_record(
    tracker: &crate::model::usage::UsageTracker,
    created_at: chrono::DateTime<chrono::Utc>,
    credential_id: Option<u64>,
    user_agent: Option<&str>,
) {
    use crate::model::usage::UsageRecord;
    tracker.records.write().push(UsageRecord {
        api_key_id: 1,
        credential_id,
        model: "claude-opus-4.6".to_string(),
        input_tokens: 100,
        output_tokens: 10,
        estimated_cost: 0.01,
        credits_used: Some(0.02),
        cache_read_input_tokens: None,
        cache_creation_input_tokens: None,
        cache_creation_5m_input_tokens: 0,
        cache_creation_1h_input_tokens: 0,
        created_at,
        client_ip: None,
        effort: None,
        first_token_ms: None,
        duration_ms: None,
        thinking_token_count: None,
        is_stream: None,
        user_agent: user_agent.map(str::to_string),
        outcome: None,
        error_message: None,
    });
}

fn utc_at(s: &str) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::parse_from_rfc3339(s)
        .unwrap()
        .with_timezone(&chrono::Utc)
}

async fn call_usage_records(
    state: AdminState,
    query: &str,
) -> (axum::http::StatusCode, serde_json::Value) {
    let params: std::collections::HashMap<String, String> = query
        .split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').expect("查询串须为 k=v 形式");
            (k.to_string(), v.to_string())
        })
        .collect();
    let response = get_usage_records(State(state), axum::extract::Query(params))
        .await
        .into_response();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("读取响应体失败");
    (
        status,
        serde_json::from_slice(&body).expect("解析响应体失败"),
    )
}

/// usage_records：缺 from / 缺 to / 非法格式 / from > to 均 400，错误信息明确
#[tokio::test]
async fn test_usage_records_invalid_params_rejected() {
    let (state, _tracker, _guard) = admin_state_with_usage_tracker();
    for (query, why) in [
        ("to=2026-10-07", "缺 from"),
        ("from=2026-10-01", "缺 to"),
        ("from=2026-1-1&to=2026-10-07", "非零填充格式"),
        ("from=2026-13-01&to=2026-10-07", "非法日期"),
        ("from=2026-10-08&to=2026-10-07", "from > to"),
    ] {
        let (status, body) = call_usage_records(state.clone(), query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "应拒绝：{why}");
        assert_eq!(body["error"]["type"], "invalid_request", "{why}");
    }
}

/// usage_records：合法闭区间 200，边界日含入、降序排列、
/// credential_label 查表与 user_agent 透传
#[tokio::test]
async fn test_usage_records_range_query_and_transparent_fields() {
    let (state, tracker, _guard) = admin_state_with_usage_tracker();
    inject_usage_record(
        &tracker,
        utc_at("2026-10-01T18:00:00Z"), // CST 10-02 02:00（区间首日）
        Some(7),
        Some("claude-cli/2.1.5 (external, cli)"),
    );
    inject_usage_record(&tracker, utc_at("2026-10-03T18:00:00Z"), None, None); // CST 10-04（区间末日）
    inject_usage_record(&tracker, utc_at("2026-10-05T02:00:00Z"), None, None); // CST 10-05（区间外）

    let (status, body) =
        call_usage_records(state, "from=2026-10-02&to=2026-10-04&page=1&page_size=10").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 2);
    assert_eq!(body["totalPages"], 1);
    let records = body["records"].as_array().expect("records 应为数组");
    assert_eq!(records.len(), 2);
    // 降序：CST 10-04 记录在前
    assert_eq!(records[0]["createdAt"], "2026-10-03T18:00:00Z");
    assert_eq!(records[1]["createdAt"], "2026-10-01T18:00:00Z");
    // credential_label：label 表为空（无账号）→ null；credential_id 透传
    assert_eq!(records[0]["credentialId"], serde_json::Value::Null);
    assert_eq!(records[1]["credentialId"], 7);
    assert_eq!(records[1]["credentialLabel"], serde_json::Value::Null);
    // user_agent 透传
    assert_eq!(records[1]["userAgent"], "claude-cli/2.1.5 (external, cli)");
}

/// usage_records：page/page_size 缺省默认 1/50；越界 page 钳制到末页
#[tokio::test]
async fn test_usage_records_pagination_defaults_and_clamp() {
    let (state, tracker, _guard) = admin_state_with_usage_tracker();
    for i in 0..3 {
        inject_usage_record(
            &tracker,
            utc_at("2026-10-02T02:00:00Z") + chrono::Duration::seconds(i),
            None,
            None,
        );
    }
    let (status, body) = call_usage_records(state.clone(), "from=2026-10-02&to=2026-10-02").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["page"], 1);
    assert_eq!(body["pageSize"], 50); // 缺省默认

    let (status, body) =
        call_usage_records(state, "from=2026-10-02&to=2026-10-02&page=99&page_size=2").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["totalPages"], 2);
    assert_eq!(body["page"], 2); // 越界钳制到末页
    assert_eq!(body["records"].as_array().unwrap().len(), 1); // 末页仅剩最旧 1 条
}

/// usage_records：用量追踪未启用（无 usage_tracker）时 503
#[tokio::test]
async fn test_usage_records_tracker_disabled_503() {
    let (status, body) =
        call_usage_records(empty_admin_state(), "from=2026-10-01&to=2026-10-07").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["type"], "internal_error");
}

async fn call_usage_by_model(
    state: AdminState,
    query: &str,
) -> (axum::http::StatusCode, serde_json::Value) {
    let params: std::collections::HashMap<String, String> = query
        .split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').expect("查询串须为 k=v 形式");
            (k.to_string(), v.to_string())
        })
        .collect();
    let response = get_usage_by_model(State(state), axum::extract::Query(params))
        .await
        .into_response();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("读取响应体失败");
    (
        status,
        serde_json::from_slice(&body).expect("解析响应体失败"),
    )
}

/// usage_by_model：单边日期 / 非法格式 / from > to / 非法过滤参数均 400
#[tokio::test]
async fn test_usage_by_model_invalid_params_rejected() {
    let (state, _tracker, _guard) = admin_state_with_usage_tracker();
    for (query, why) in [
        ("to=2026-10-07", "缺 from"),
        ("from=2026-10-01", "缺 to"),
        ("from=2026-13-01&to=2026-10-07", "非法日期"),
        ("from=2026-10-08&to=2026-10-07", "from > to"),
        ("api_key_id=abc", "非法 api_key_id"),
    ] {
        let (status, body) = call_usage_by_model(state.clone(), query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "应拒绝：{why}");
        assert_eq!(body["error"]["type"], "invalid_request", "{why}");
    }
}

/// usage_by_model：不传 from/to 返回全量；传区间时区间外为空
#[tokio::test]
async fn test_usage_by_model_without_range_returns_all() {
    use crate::model::usage::RecordOptions;
    let (state, tracker, _guard) = admin_state_with_usage_tracker();
    tracker.record(
        1,
        "claude-opus-4.6".to_string(),
        100,
        10,
        RecordOptions {
            credits_used: Some(2.0),
            ..Default::default()
        },
    );
    let (status, body) = call_usage_by_model(state.clone(), "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body[0]["model"], "claude-opus-4.6");
    assert_eq!(body[0]["requests"], 1);
    let (status, body) = call_usage_by_model(state, "from=2000-01-01&to=2000-01-02").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().unwrap().len(), 0);
}

/// usage_by_model：用量追踪未启用时 503
#[tokio::test]
async fn test_usage_by_model_tracker_disabled_503() {
    let (status, body) = call_usage_by_model(empty_admin_state(), "").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["type"], "internal_error");
}

// ============ usage records CSV 下载端点测试 ============

async fn call_download(
    state: AdminState,
    query: &str,
) -> (axum::http::HeaderMap, StatusCode, String) {
    let params: std::collections::HashMap<String, String> = query
        .split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').expect("查询串须为 k=v 形式");
            (k.to_string(), v.to_string())
        })
        .collect();
    let response = download_usage_records(State(state), axum::extract::Query(params)).await;
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("读取响应体失败");
    (headers, status, String::from_utf8(body.to_vec()).unwrap())
}

/// 下载：参数校验与分页接口同口径（共用解析函数）
#[tokio::test]
async fn test_download_usage_records_invalid_params_rejected() {
    let (state, _tracker, _guard) = admin_state_with_usage_tracker();
    for query in [
        "to=2026-10-07",
        "from=2026-10-01",
        "from=2026-1-1&to=2026-10-07",
        "from=2026-10-08&to=2026-10-07",
    ] {
        let (_, status, _) = call_download(state.clone(), query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "应拒绝：{query}");
    }
}

/// 下载：返回 CSV 附件，只含所选 CST 区间内的记录，且不受分页参数影响
#[tokio::test]
async fn test_download_usage_records_returns_csv_for_range() {
    let (state, tracker, _guard) = admin_state_with_usage_tracker();
    inject_usage_record(&tracker, utc_at("2026-10-01T18:00:00Z"), Some(7), None); // CST 10-02
    inject_usage_record(&tracker, utc_at("2026-10-03T18:00:00Z"), None, None); // CST 10-04
    inject_usage_record(&tracker, utc_at("2026-10-05T02:00:00Z"), None, None); // CST 10-05（区间外）

    let (headers, status, body) =
        call_download(state, "from=2026-10-02&to=2026-10-04&page=1&page_size=1").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "text/csv; charset=utf-8");
    let disposition = headers["content-disposition"].to_str().unwrap();
    assert!(
        disposition.starts_with("attachment; filename=\"usage-logs-2026-10-02_2026-10-04-"),
        "文件名应含所选区间：{disposition}"
    );
    assert!(disposition.ends_with(".csv\""));
    // 表头 + 区间内 2 条（忽略 page_size=1）
    assert_eq!(body.trim_end().split("\r\n").count(), 3);
    assert!(body.contains("2026-10-04 02:00:00"));
    assert!(body.contains("2026-10-02 02:00:00"));
    assert!(!body.contains("2026-10-05"));
}

/// 下载：用量追踪未启用时 503
#[tokio::test]
async fn test_download_usage_records_tracker_disabled_503() {
    let (_, status, _) = call_download(empty_admin_state(), "from=2026-10-01&to=2026-10-07").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

/// 账号 / Key 下载只含各自的记录，文件名带 ID
#[tokio::test]
async fn test_download_credential_and_key_scopes() {
    let (state, tracker, _guard) = admin_state_with_usage_tracker();
    inject_usage_record(&tracker, utc_at("2026-10-01T00:00:00Z"), Some(7), None);
    inject_usage_record(&tracker, utc_at("2026-10-02T00:00:00Z"), Some(8), None);

    let response = download_credential_usage_records(State(state.clone()), Path(7)).await;
    let disposition = response.headers()["content-disposition"]
        .to_str()
        .unwrap()
        .to_string();
    assert!(
        disposition.contains("usage-logs-credential-7-"),
        "{disposition}"
    );
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let body = String::from_utf8(body.to_vec()).unwrap();
    assert_eq!(
        body.trim_end().split("\r\n").count(),
        2,
        "表头 + 账号 7 的 1 条"
    );
    assert!(body.contains("2026-10-01 08:00:00"));

    // inject_usage_record 固定 api_key_id=1
    let response = download_key_usage_records(State(state.clone()), Path(1)).await;
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8(body.to_vec())
            .unwrap()
            .trim_end()
            .split("\r\n")
            .count(),
        3
    );

    let response = download_key_usage_records(State(state), Path(99)).await;
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8(body.to_vec())
            .unwrap()
            .trim_end()
            .split("\r\n")
            .count(),
        1,
        "无记录的 Key 只有表头"
    );
}

#[tokio::test]
async fn test_usage_endpoints_filter_by_api_key_and_credential() {
    let (state, tracker, _guard) = admin_state_with_usage_tracker();
    let insert = |api_key_id: u32, credential_id: Option<u64>, at: &str, cost: f64| {
        let rec = crate::model::usage::UsageRecord {
            api_key_id,
            credential_id,
            model: "claude-opus-4.6".to_string(),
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
        };
        tracker.daily.write().add(&rec);
        tracker.records.write().push(rec);
    };
    insert(1, Some(7), "2026-10-02T02:00:00Z", 1.0);
    insert(1, Some(8), "2026-10-02T03:00:00Z", 2.0);
    insert(2, Some(7), "2026-10-02T04:00:00Z", 4.0);

    // 1. /usage/records 按 api_key_id / credential_id 单独及组合过滤
    let (status, body) =
        call_usage_records(state.clone(), "from=2026-10-02&to=2026-10-02&api_key_id=1").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 2);

    let (status, body) = call_usage_records(
        state.clone(),
        "from=2026-10-02&to=2026-10-02&credential_id=7",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 2);

    let (status, body) = call_usage_records(
        state.clone(),
        "from=2026-10-02&to=2026-10-02&api_key_id=1&credential_id=7",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total"], 1);

    // 非法过滤参数应返回 400
    let (status, _) = call_usage_records(
        state.clone(),
        "from=2026-10-02&to=2026-10-02&api_key_id=abc",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = call_usage_records(
        state.clone(),
        "from=2026-10-02&to=2026-10-02&credential_id=-1",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 2. /usage/daily 按 api_key_id + credential_id 过滤汇总
    let daily_params = std::collections::HashMap::from([
        ("api_key_id".to_string(), "1".to_string()),
        ("credential_id".to_string(), "8".to_string()),
    ]);
    let daily_resp = get_daily_usage(State(state.clone()), axum::extract::Query(daily_params))
        .await
        .into_response();
    assert_eq!(daily_resp.status(), StatusCode::OK);
    let daily_bytes = axum::body::to_bytes(daily_resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let daily_json: serde_json::Value = serde_json::from_slice(&daily_bytes).unwrap();
    let days = daily_json.as_array().unwrap();
    assert_eq!(days.len(), 1);
    assert_eq!(days[0]["totalRequests"], 1);
    assert!((days[0]["totalCost"].as_f64().unwrap() - 2.0).abs() < 1e-9);

    // 3. /usage/daily/{date}/records 按 credential_id 过滤
    let day_rec_params =
        std::collections::HashMap::from([("credential_id".to_string(), "8".to_string())]);
    let day_rec_resp = get_daily_usage_records(
        State(state.clone()),
        Path("2026-10-02".to_string()),
        axum::extract::Query(day_rec_params),
    )
    .await
    .into_response();
    assert_eq!(day_rec_resp.status(), StatusCode::OK);
    let day_rec_bytes = axum::body::to_bytes(day_rec_resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let day_rec_json: serde_json::Value = serde_json::from_slice(&day_rec_bytes).unwrap();
    assert_eq!(day_rec_json["total"], 1);

    // 4. /usage/records/download 按 api_key_id + credential_id 过滤导出
    let (_, status, csv) = call_download(
        state,
        "from=2026-10-02&to=2026-10-02&api_key_id=2&credential_id=7",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        csv.trim_end().split("\r\n").count(),
        2,
        "表头 + 匹配的 1 条"
    );
}
