// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! User API 端点：子 Key 登录换取会话、个人用量概览与分页用量记录查询。

use axum::{
    Extension, Json,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use super::middleware::{UserContext, UserErrorResponse, UserState};
use crate::common::download::csv_attachment;
use crate::model::api_key::ApiKeyAuthResult;
use crate::model::usage::{ExportAudience, ExportScope};

/// POST /api/user/login
/// 验证 API Key，返回 key 基本信息
pub async fn login(
    State(state): State<UserState>,
    Json(payload): Json<LoginRequest>,
) -> impl IntoResponse {
    match state
        .api_key_manager
        .authenticate_readonly(&payload.api_key)
    {
        ApiKeyAuthResult::Valid {
            id,
            name,
            spending_limit,
            limit_unit,
            ..
        } => {
            // 查询用量
            let summary = state.usage_tracker.get_summary(id);
            // O(1) 查询当前 key 详情（不克隆其他用户的明文密钥）
            let key_info = state.api_key_manager.get_by_id(id);

            let response = LoginResponse {
                id,
                name: name.to_string(),
                spending_limit,
                limit_unit: limit_unit.to_string(),
                total_cost: summary.total_cost,
                total_credits: summary.total_credits,
                expires_at: key_info
                    .as_ref()
                    .and_then(|k| k.expires_at.map(|t| t.to_rfc3339())),
                duration_days: key_info.as_ref().and_then(|k| k.duration_days),
                activated_at: key_info
                    .as_ref()
                    .and_then(|k| k.activated_at.map(|t| t.to_rfc3339())),
            };
            (StatusCode::OK, Json(response)).into_response()
        }
        ApiKeyAuthResult::Disabled => (
            StatusCode::FORBIDDEN,
            Json(UserErrorResponse {
                error: "API Key 已被禁用".into(),
            }),
        )
            .into_response(),
        ApiKeyAuthResult::Expired => (
            StatusCode::FORBIDDEN,
            Json(UserErrorResponse {
                error: "API Key 已过期".into(),
            }),
        )
            .into_response(),
        ApiKeyAuthResult::NotFound => (
            StatusCode::UNAUTHORIZED,
            Json(UserErrorResponse {
                error: "无效的 API Key".into(),
            }),
        )
            .into_response(),
    }
}

/// GET /api/user/usage
/// 获取当前用户的用量汇总（需要通过中间件鉴权）
pub async fn get_usage(
    State(state): State<UserState>,
    Extension(ctx): Extension<UserContext>,
) -> impl IntoResponse {
    let summary = state.usage_tracker.get_summary(ctx.key_id);

    // O(1) 查询当前 key 详情（避免克隆全体用户密钥）
    let key_info = state.api_key_manager.get_by_id(ctx.key_id);

    let response = UsageResponse {
        id: ctx.key_id,
        name: ctx.key_name,
        spending_limit: ctx.spending_limit,
        limit_unit: ctx.limit_unit,
        expires_at: key_info
            .as_ref()
            .and_then(|k| k.expires_at.map(|t| t.to_rfc3339())),
        duration_days: key_info.as_ref().and_then(|k| k.duration_days),
        activated_at: key_info
            .as_ref()
            .and_then(|k| k.activated_at.map(|t| t.to_rfc3339())),
        total_requests: summary.total_requests,
        total_input_tokens: summary.total_input_tokens,
        total_output_tokens: summary.total_output_tokens,
        total_cost: summary.total_cost,
        total_credits: summary.total_credits,
        by_model: summary.by_model,
    };
    Json(response)
}

/// GET /api/user/usage/records?page=1&page_size=50
/// 获取当前用户的分页请求日志
pub async fn get_usage_records(
    State(state): State<UserState>,
    Extension(ctx): Extension<UserContext>,
    axum::extract::Query(params): axum::extract::Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let page = params
        .get("page")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1);
    let page_size = params
        .get("page_size")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(50)
        .min(500);
    let tracker = state.usage_tracker.clone();
    let key_id = ctx.key_id;
    let mut page_data = match crate::common::blocking_query("user/usage/records", move || {
        tracker.get_records_paged(key_id, page, page_size, &HashMap::new())
    })
    .await
    {
        Ok(value) => value,
        Err(status) => return status.into_response(),
    };
    // 失败原因可能含上游/账号侧细节，与账号标签一样不向 Key 持有者暴露（只保留 outcome）
    for record in &mut page_data.records {
        record.credential_label = None;
        record.error_message = None;
        record.api_key_name = None;
        record.api_key_masked = None;
    }
    Json(page_data).into_response()
}

#[cfg(test)]
#[tokio::test]
async fn codex_usage_hides_account_from_key_holder() {
    use crate::model::api_key::ApiKeyManager;
    use crate::model::geo::GeoStore;
    use crate::model::usage::{RecordOptions, UsageTracker};
    use std::sync::Arc;

    let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&dir).unwrap();
    let state = UserState {
        api_key_manager: Arc::new(ApiKeyManager::load(dir.join("keys.json")).unwrap()),
        usage_tracker: Arc::new(UsageTracker::load(dir.join("usage.json")).unwrap()),
        geo_resolver: Arc::new(GeoStore::load(&dir).await),
    };
    state.usage_tracker.record(
        7,
        "gpt-5.5".into(),
        1,
        1,
        RecordOptions {
            codex_account_label: Some("Codex #2 · private@example.org".into()),
            ..Default::default()
        },
    );
    state.usage_tracker.flush().await.unwrap();
    let ctx = UserContext {
        key_id: 7,
        key_name: "test".into(),
        spending_limit: None,
        limit_unit: "usd".into(),
    };
    let response = get_usage_records(
        State(state),
        Extension(ctx),
        axum::extract::Query(HashMap::new()),
    )
    .await
    .into_response();
    let bytes = axum::body::to_bytes(response.into_body(), 65536)
        .await
        .unwrap();
    let page: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(page["records"][0]["model"], "gpt-5.5");
    assert!(page["records"][0].get("credentialLabel").is_none());
    assert!(page["records"][0].get("apiKeyName").is_none());
    assert!(page["records"][0].get("apiKeyMasked").is_none());
    assert!(!page.to_string().contains("private@example.org"));
    std::fs::remove_dir_all(dir).unwrap();
}

/// GET /api/user/usage/records/download
/// 下载当前用户全部留存的请求日志（CSV；不含账号标识与失败原因，与页面同口径）
pub async fn download_usage_records(
    State(state): State<UserState>,
    Extension(ctx): Extension<UserContext>,
) -> Response {
    let tracker = state.usage_tracker.clone();
    let key_id = ctx.key_id;
    let csv = match crate::common::blocking_query("user/usage/records/download", move || {
        tracker.export_records_csv(
            ExportScope::ApiKey(key_id),
            ExportAudience::User,
            &HashMap::new(),
        )
    })
    .await
    {
        Ok(value) => value,
        Err(status) => return status.into_response(),
    };
    let timestamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    csv_attachment(&format!("usage-logs-{timestamp}.csv"), csv)
}

/// 单批次最多允许查询的 IP 数量
const MAX_GEO_BATCH_IPS: usize = 200;

/// GET /api/user/geo/batch?ips=ip1,ip2,...
/// 批量查询 IP 归属地
pub async fn get_geo_batch(
    State(state): State<UserState>,
    axum::extract::Query(params): axum::extract::Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let ips: Vec<&str> = params
        .get("ips")
        .map(|v| v.split(',').filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    if ips.len() > MAX_GEO_BATCH_IPS {
        let error = UserErrorResponse {
            error: format!("单批次最多查询 {MAX_GEO_BATCH_IPS} 个 IP"),
        };
        return (StatusCode::BAD_REQUEST, Json(error)).into_response();
    }
    let (result, updating) = state.geo_resolver.query(ips);
    let headers = [
        ("cache-control", "no-store"),
        ("x-geo-updating", if updating { "1" } else { "0" }),
    ];
    (headers, Json(result)).into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginRequest {
    pub api_key: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginResponse {
    pub id: u32,
    pub name: String,
    pub spending_limit: Option<f64>,
    pub limit_unit: String,
    pub total_cost: f64,
    pub total_credits: f64,
    pub expires_at: Option<String>,
    pub duration_days: Option<f64>,
    pub activated_at: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageResponse {
    pub id: u32,
    pub name: String,
    pub spending_limit: Option<f64>,
    pub limit_unit: String,
    pub expires_at: Option<String>,
    pub duration_days: Option<f64>,
    pub activated_at: Option<String>,
    pub total_requests: u64,
    pub total_input_tokens: i64,
    pub total_output_tokens: i64,
    pub total_cost: f64,
    pub total_credits: f64,
    pub by_model: Vec<crate::model::usage::ModelUsage>,
}
