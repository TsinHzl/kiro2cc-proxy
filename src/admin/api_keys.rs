// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Admin API Key 管理端点：服务器信息查询、子 Key 的列表/创建/更新/删除。

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Serialize;

use super::{
    middleware::AdminState,
    types::{
        AdminErrorResponse, AdminModelsResponse, CreateApiKeyRequest, SuccessResponse,
        UpdateApiKeyRequest,
    },
};
use crate::common::download::csv_attachment;
use crate::model::usage::{ExportAudience, ExportScope, UsageFilter};

/// GET /api/admin/server-info
/// 获取服务器信息
pub async fn get_server_info(State(_state): State<AdminState>) -> impl IntoResponse {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct ServerInfo {
        version: String,
    }
    Json(ServerInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
    })
}

/// GET /api/admin/api-keys
/// 列出所有 API Key
pub async fn list_api_keys(State(state): State<AdminState>) -> impl IntoResponse {
    match &state.api_key_manager {
        Some(manager) => Json(manager.list()).into_response(),
        None => {
            let error = AdminErrorResponse::internal_error("API Key 管理未启用");
            (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response()
        }
    }
}

/// POST /api/admin/api-keys
/// 创建新 API Key
pub async fn create_api_key(
    State(state): State<AdminState>,
    Json(payload): Json<CreateApiKeyRequest>,
) -> impl IntoResponse {
    let Some(manager) = &state.api_key_manager else {
        let error = AdminErrorResponse::internal_error("API Key 管理未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };

    let manager = manager.clone();
    match tokio::task::spawn_blocking(move || {
        manager.create(
            payload.name,
            payload.expires_at,
            payload.spending_limit,
            payload.limit_unit,
            payload.duration_days,
            payload.bound_credential_ids,
        )
    })
    .await
    {
        Ok(Ok(api_key)) => (StatusCode::CREATED, Json(api_key)).into_response(),
        Ok(Err(e)) if e.is::<crate::model::api_key::InvalidKeyParameters>() => {
            bad_request(&e.to_string())
        }
        Ok(Err(e)) => {
            let error = AdminErrorResponse::internal_error(e.to_string());
            (StatusCode::INTERNAL_SERVER_ERROR, Json(error)).into_response()
        }
        Err(e) => {
            let error = AdminErrorResponse::internal_error(e.to_string());
            (StatusCode::INTERNAL_SERVER_ERROR, Json(error)).into_response()
        }
    }
}

/// PUT /api/admin/api-keys/:id
/// 更新 API Key
pub async fn update_api_key(
    State(state): State<AdminState>,
    Path(id): Path<u32>,
    Json(payload): Json<UpdateApiKeyRequest>,
) -> impl IntoResponse {
    let Some(manager) = &state.api_key_manager else {
        let error = AdminErrorResponse::internal_error("API Key 管理未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };

    let manager = manager.clone();
    match tokio::task::spawn_blocking(move || {
        manager.update(
            id,
            payload.name,
            payload.enabled,
            payload.expires_at,
            payload.spending_limit,
            payload.limit_unit,
            payload.duration_days,
            payload.bound_credential_ids,
        )
    })
    .await
    {
        Ok(Ok(Some(api_key))) => Json(api_key).into_response(),
        Ok(Ok(None)) => {
            let error = AdminErrorResponse::not_found(format!("API Key #{} 不存在", id));
            (StatusCode::NOT_FOUND, Json(error)).into_response()
        }
        Ok(Err(e)) if e.is::<crate::model::api_key::InvalidKeyParameters>() => {
            bad_request(&e.to_string())
        }
        Ok(Err(e)) => {
            let error = AdminErrorResponse::internal_error(e.to_string());
            (StatusCode::INTERNAL_SERVER_ERROR, Json(error)).into_response()
        }
        Err(e) => {
            let error = AdminErrorResponse::internal_error(e.to_string());
            (StatusCode::INTERNAL_SERVER_ERROR, Json(error)).into_response()
        }
    }
}

/// DELETE /api/admin/api-keys/:id
/// 删除 API Key
pub async fn delete_api_key(
    State(state): State<AdminState>,
    Path(id): Path<u32>,
) -> impl IntoResponse {
    let Some(manager) = &state.api_key_manager else {
        let error = AdminErrorResponse::internal_error("API Key 管理未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };

    let manager = manager.clone();
    match tokio::task::spawn_blocking(move || manager.delete(id)).await {
        Ok(Ok(true)) => {
            Json(SuccessResponse::new(format!("API Key #{} 已删除", id))).into_response()
        }
        Ok(Ok(false)) => {
            let error = AdminErrorResponse::not_found(format!("API Key #{} 不存在", id));
            (StatusCode::NOT_FOUND, Json(error)).into_response()
        }
        Ok(Err(e)) => {
            let error = AdminErrorResponse::internal_error(e.to_string());
            (StatusCode::INTERNAL_SERVER_ERROR, Json(error)).into_response()
        }
        Err(e) => {
            let error = AdminErrorResponse::internal_error(e.to_string());
            (StatusCode::INTERNAL_SERVER_ERROR, Json(error)).into_response()
        }
    }
}

/// GET /api/admin/api-keys/usage
/// 获取所有 API Key 的用量概览
pub async fn get_all_usage(State(state): State<AdminState>) -> impl IntoResponse {
    let Some(tracker) = &state.usage_tracker else {
        let error = AdminErrorResponse::internal_error("用量追踪未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    Json(tracker.get_all_summaries()).into_response()
}

/// GET /api/admin/api-keys/:id/usage
/// 获取单个 API Key 的用量汇总
pub async fn get_key_usage(
    State(state): State<AdminState>,
    Path(id): Path<u32>,
) -> impl IntoResponse {
    let Some(tracker) = &state.usage_tracker else {
        let error = AdminErrorResponse::internal_error("用量追踪未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    Json(tracker.get_summary(id)).into_response()
}

/// GET /api/admin/api-keys/:id/usage/range?days=30
/// 按 CST 自然日聚合单个 API Key 最近 N 天（含今日）的用量
///
/// `days` 缺省 30，取值夹取到 1..=366；非数字返回 400。
pub async fn get_key_usage_range(
    State(state): State<AdminState>,
    Path(id): Path<u32>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    let Some(tracker) = &state.usage_tracker else {
        let error = AdminErrorResponse::internal_error("用量追踪未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    let days = match params.get("days").map(|s| s.trim()) {
        None | Some("") => 30,
        Some(v) => match v.parse::<u64>() {
            Ok(d) => d.min(u64::from(u32::MAX)) as u32,
            Err(_) => return bad_request("days 须为非负整数"),
        },
    };
    Json(tracker.get_range_summary_for_key(id, days)).into_response()
}

/// DELETE /api/admin/api-keys/:id/usage
/// 重置单个 API Key 的用量记录
pub async fn reset_key_usage(
    State(state): State<AdminState>,
    Path(id): Path<u32>,
) -> impl IntoResponse {
    let Some(tracker) = &state.usage_tracker else {
        let error = AdminErrorResponse::internal_error("用量追踪未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    match tracker.reset(id) {
        Ok(()) => Json(SuccessResponse::new(format!("API Key #{} 用量已重置", id))).into_response(),
        Err(e) => {
            let error = AdminErrorResponse::internal_error(e.to_string());
            (StatusCode::INTERNAL_SERVER_ERROR, Json(error)).into_response()
        }
    }
}

/// GET /api/admin/api-keys/:id/usage/records?page=1&page_size=50
/// 分页获取单个 API Key 的原始请求记录
pub async fn get_key_usage_records(
    State(state): State<AdminState>,
    Path(id): Path<u32>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    let Some(tracker) = &state.usage_tracker else {
        let error = AdminErrorResponse::internal_error("用量追踪未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    let page = params
        .get("page")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1);
    let page_size = params
        .get("page_size")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(50)
        .min(500);
    let tracker = std::sync::Arc::clone(tracker);
    let service = std::sync::Arc::clone(&state.service);
    match tokio::task::spawn_blocking(move || {
        let labels = service.credential_labels();
        tracker.get_records_paged(id, page, page_size, &labels)
    })
    .await
    {
        Ok(paged) => Json(paged).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(AdminErrorResponse::internal_error(format!(
                "查询用量记录失败: {}",
                e
            ))),
        )
            .into_response(),
    }
}

/// GET /api/admin/credentials/:id/usage/records?page=1&page_size=50
/// 分页获取单个账号的原始请求记录
pub async fn get_credential_usage_records(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    let Some(tracker) = &state.usage_tracker else {
        let error = AdminErrorResponse::internal_error("用量追踪未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    let page = params
        .get("page")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1);
    let page_size = params
        .get("page_size")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(50)
        .min(500);
    let tracker = std::sync::Arc::clone(tracker);
    let service = std::sync::Arc::clone(&state.service);
    match tokio::task::spawn_blocking(move || {
        let labels = service.credential_labels();
        tracker.get_records_paged_by_credential(id, page, page_size, &labels)
    })
    .await
    {
        Ok(paged) => Json(paged).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(AdminErrorResponse::internal_error(format!(
                "查询账号用量记录失败: {}",
                e
            ))),
        )
            .into_response(),
    }
}

/// GET /api/admin/credentials/:id/usage/stats?days=N
/// 获取单个账号的用量详情统计（区间汇总 / 今日 / 最高日 / 历史 / 模型 / Key / 质量）。
/// `days` 缺省 30，`0` 表示全部，非零钳制到 1..=366，非法返回 400。
pub async fn get_credential_usage_stats(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    let Some(tracker) = &state.usage_tracker else {
        let error = AdminErrorResponse::internal_error("用量追踪未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    let days = match params.get("days").map(|s| s.trim()) {
        None | Some("") => 30,
        Some(v) => match v.parse::<u64>() {
            Ok(d) => d.min(u64::from(u32::MAX)) as u32,
            Err(_) => return bad_request("days 须为非负整数"),
        },
    };
    let tracker = std::sync::Arc::clone(tracker);
    match tokio::task::spawn_blocking(move || tracker.get_usage_stats_for_credential(id, days))
        .await
    {
        Ok(mut stats) => {
            // 补齐 API Key 名称与脱敏串；apiKeyId=0（主密钥）或查不到时保持 None
            let keys: std::collections::HashMap<u32, (String, String)> = state
                .api_key_manager
                .as_ref()
                .map(|manager| {
                    manager
                        .list()
                        .into_iter()
                        .map(|k| (k.id, (k.name, mask_api_key_for_stats(&k.key))))
                        .collect()
                })
                .unwrap_or_default();
            for item in &mut stats.by_api_key {
                if item.api_key_id == 0 {
                    continue;
                }
                if let Some((name, masked)) = keys.get(&item.api_key_id) {
                    item.api_key_name = Some(name.clone());
                    item.api_key_masked = Some(masked.clone());
                }
            }
            Json(stats).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(AdminErrorResponse::internal_error(format!(
                "查询账号用量统计失败: {}",
                e
            ))),
        )
            .into_response(),
    }
}

/// 与前端 `formatMaskedApiKey` 同口径：长度 ≤ 14 原样返回，否则前 7 位 + `...` + 末 4 位。
/// 按字符截取以避免切断多字节字符。
fn mask_api_key_for_stats(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() <= 14 {
        return key.to_string();
    }
    let head: String = chars.iter().take(7).collect();
    let tail: String = chars.iter().skip(chars.len() - 4).collect();
    format!("{head}...{tail}")
}

/// GET /api/admin/credentials/:id/usage/summary
/// 获取单个账号全部留存记录的用量汇总（不限日期）
pub async fn get_credential_usage_summary(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
) -> impl IntoResponse {
    let Some(tracker) = &state.usage_tracker else {
        let error = AdminErrorResponse::internal_error("用量追踪未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    Json(tracker.get_summary_for_credential(id)).into_response()
}

/// GET /api/admin/credentials/:id/usage/today
/// 获取单个账号在 CST 今日的用量汇总
pub async fn get_credential_today_summary(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
) -> impl IntoResponse {
    let Some(tracker) = &state.usage_tracker else {
        let error = AdminErrorResponse::internal_error("用量追踪未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    Json(tracker.get_today_summary_for_credential(id)).into_response()
}

/// GET /api/admin/credentials/:id/usage/7days
/// 获取单个账号在 CST 最近 7 天（含今日）的用量汇总
pub async fn get_credential_7days_summary(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
) -> impl IntoResponse {
    let Some(tracker) = &state.usage_tracker else {
        let error = AdminErrorResponse::internal_error("用量追踪未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    Json(tracker.get_range_summary_for_credential(id, 7)).into_response()
}

/// GET /api/admin/credentials/:id/usage/30days
/// 获取单个账号在 CST 最近 30 天（含今日）的用量汇总
pub async fn get_credential_30days_summary(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
) -> impl IntoResponse {
    let Some(tracker) = &state.usage_tracker else {
        let error = AdminErrorResponse::internal_error("用量追踪未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    Json(tracker.get_range_summary_for_credential(id, 30)).into_response()
}

/// GET /api/admin/models
/// 获取当前代理支持的完整模型列表（admin 鉴权），直接来源于上游 ListAvailableModels
/// 实时响应；上游调用失败时回退到本地静态模型表
pub async fn get_admin_models(State(state): State<AdminState>) -> impl IntoResponse {
    Json(AdminModelsResponse {
        object: "list".to_string(),
        data: state.service.list_admin_models().await,
    })
}

/// GET /api/admin/credentials/:id/models
/// 获取指定账号支持的模型列表（admin 鉴权）
///
/// 与 /api/admin/models（取任意可用账号）不同，此接口按 id 指定账号实时查询上游
/// ListAvailableModels，失败时直接返回错误（不回退静态表）。
pub async fn get_credential_models(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
) -> impl IntoResponse {
    match state.service.list_admin_models_for(id).await {
        Ok(response) => Json(response).into_response(),
        Err(e) => (e.status_code(), Json(e.into_response())).into_response(),
    }
}

/// GET /api/admin/rpm
/// 获取实时 RPM 数据（含 sticky cache 命中/未命中统计）
pub async fn get_rpm(State(state): State<AdminState>) -> impl IntoResponse {
    let Some(rpm_tracker) = &state.rpm_tracker else {
        let error = AdminErrorResponse::internal_error("RPM 监控未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    let (sticky_hits, sticky_misses) = state.service.sticky_metrics();
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct RpmAndCacheSnapshot {
        #[serde(flatten)]
        rpm: crate::model::rpm::RpmSnapshot,
        sticky_hits: u64,
        sticky_misses: u64,
    }
    Json(RpmAndCacheSnapshot {
        rpm: rpm_tracker.snapshot(),
        sticky_hits,
        sticky_misses,
    })
    .into_response()
}

/// GET /api/admin/usage/daily?api_key_id=1&credential_id=2
/// 获取所有日期的用量汇总（按日期降序，可选按 API Key / 账号过滤）
pub async fn get_daily_usage(
    State(state): State<AdminState>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    let Some(tracker) = &state.usage_tracker else {
        let error = AdminErrorResponse::internal_error("用量追踪未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    let filter = match parse_usage_filter(&params) {
        Ok(f) => f,
        Err(message) => return bad_request(message),
    };
    Json(tracker.get_daily_summaries_filtered(filter)).into_response()
}

/// GET /api/admin/usage/daily/{date}/records?page=1&page_size=50&api_key_id=1&credential_id=2
/// 分页获取指定日期的原始请求记录（最多 2000 条，可选按 API Key / 账号过滤）
pub async fn get_daily_usage_records(
    State(state): State<AdminState>,
    Path(date): Path<String>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    let Some(tracker) = &state.usage_tracker else {
        let error = AdminErrorResponse::internal_error("用量追踪未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    if !is_valid_date(&date) {
        return bad_request("date 须为 YYYY-MM-DD 格式");
    }
    let filter = match parse_usage_filter(&params) {
        Ok(f) => f,
        Err(message) => return bad_request(message),
    };
    let page = params
        .get("page")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1);
    let page_size = params
        .get("page_size")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(50);
    let tracker = std::sync::Arc::clone(tracker);
    let service = std::sync::Arc::clone(&state.service);
    match tokio::task::spawn_blocking(move || {
        let labels = service.credential_labels();
        tracker.get_records_paged_by_date_filtered(&date, page, page_size, &labels, filter)
    })
    .await
    {
        Ok(paged) => Json(paged).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(AdminErrorResponse::internal_error(format!(
                "查询日用量记录失败: {}",
                e
            ))),
        )
            .into_response(),
    }
}

/// GET /api/admin/usage/records?from=YYYY-MM-DD&to=YYYY-MM-DD&page=1&page_size=50&api_key_id=1&credential_id=2
/// 分页获取 CST 闭区间 [from, to] 的原始请求记录（降序保留最新 10000 条，可选按 API Key / 账号过滤）
pub async fn get_usage_records(
    State(state): State<AdminState>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    let Some(tracker) = &state.usage_tracker else {
        let error = AdminErrorResponse::internal_error("用量追踪未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    let (from, to) = match parse_cst_date_range(&params) {
        Ok(range) => (range.0.to_string(), range.1.to_string()),
        Err(message) => return bad_request(message),
    };
    let filter = match parse_usage_filter(&params) {
        Ok(f) => f,
        Err(message) => return bad_request(message),
    };
    let page = params
        .get("page")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1);
    let page_size = params
        .get("page_size")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(50);
    let tracker = std::sync::Arc::clone(tracker);
    let service = std::sync::Arc::clone(&state.service);
    match tokio::task::spawn_blocking(move || {
        let labels = service.credential_labels();
        tracker
            .get_records_paged_by_date_range_filtered(&from, &to, page, page_size, &labels, filter)
    })
    .await
    {
        Ok(paged) => Json(paged).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(AdminErrorResponse::internal_error(format!(
                "查询区间用量记录失败: {}",
                e
            ))),
        )
            .into_response(),
    }
}

/// GET /api/admin/usage/by-model?from=YYYY-MM-DD&to=YYYY-MM-DD&api_key_id=1&credential_id=2
/// 按模型聚合的全量用量（日汇总口径）。from/to 须同时给出或同时省略（省略即不限日期）
pub async fn get_usage_by_model(
    State(state): State<AdminState>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    let Some(tracker) = &state.usage_tracker else {
        let error = AdminErrorResponse::internal_error("用量追踪未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    let range = if params.contains_key("from") || params.contains_key("to") {
        match parse_cst_date_range(&params) {
            Ok(r) => Some(r),
            Err(message) => return bad_request(message),
        }
    } else {
        None
    };
    let filter = match parse_usage_filter(&params) {
        Ok(f) => f,
        Err(message) => return bad_request(message),
    };
    Json(tracker.get_model_summaries_filtered(range, filter)).into_response()
}

/// 400 响应（invalid_request）
fn bad_request(message: &str) -> Response {
    let error = AdminErrorResponse::invalid_request(message);
    (StatusCode::BAD_REQUEST, Json(error)).into_response()
}

/// 解析可选的 `api_key_id` 与 `credential_id` 过滤参数（空串视为未传，非法数值返回 400 错误文案）
fn parse_usage_filter(
    params: &std::collections::HashMap<String, String>,
) -> Result<UsageFilter, &'static str> {
    let api_key_id = match params.get("api_key_id").map(|s| s.trim()) {
        None | Some("") => None,
        Some(v) => Some(v.parse::<u32>().map_err(|_| "api_key_id 须为非负整数")?),
    };
    let credential_id = match params.get("credential_id").map(|s| s.trim()) {
        None | Some("") => None,
        Some(v) => Some(v.parse::<u64>().map_err(|_| "credential_id 须为非负整数")?),
    };
    Ok(UsageFilter {
        api_key_id,
        credential_id,
    })
}

fn is_valid_date(s: &str) -> bool {
    s.len() == 10
        && s.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        })
        && chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok()
}

/// 解析并校验 `from` / `to` 查询参数：严格 YYYY-MM-DD（零填充、合法日期）且 from <= to。
/// 失败时返回对应的错误文案（调用方转 400）。
fn parse_cst_date_range(
    params: &std::collections::HashMap<String, String>,
) -> Result<(&str, &str), &'static str> {
    let Some(from) = params.get("from") else {
        return Err("缺少 from 参数");
    };
    let Some(to) = params.get("to") else {
        return Err("缺少 to 参数");
    };
    if !is_valid_date(from) || !is_valid_date(to) {
        return Err("from/to 须为 YYYY-MM-DD 格式");
    }
    if from > to {
        return Err("from 不能晚于 to");
    }
    Ok((from.as_str(), to.as_str()))
}

/// 导出文件名里的时间戳
fn export_timestamp() -> String {
    chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string()
}

/// GET /api/admin/usage/records/download?from=YYYY-MM-DD&to=YYYY-MM-DD&api_key_id=1&credential_id=2
/// 下载 CST 闭区间 [from, to] 内请求记录（CSV，不分页、不截断，可选按 API Key / 账号过滤）
pub async fn download_usage_records(
    State(state): State<AdminState>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Response {
    let Some(tracker) = &state.usage_tracker else {
        let error = AdminErrorResponse::internal_error("用量追踪未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    let (from, to) = match parse_cst_date_range(&params) {
        Ok(range) => (range.0.to_string(), range.1.to_string()),
        Err(message) => return bad_request(message),
    };
    let filter = match parse_usage_filter(&params) {
        Ok(f) => f,
        Err(message) => return bad_request(message),
    };
    let filename = format!("usage-logs-{from}_{to}-{}.csv", export_timestamp());
    let tracker = std::sync::Arc::clone(tracker);
    let service = std::sync::Arc::clone(&state.service);
    match tokio::task::spawn_blocking(move || {
        let emails = service.credential_emails();
        tracker.export_records_csv(
            ExportScope::DateRange {
                from: &from,
                to: &to,
                filter,
            },
            ExportAudience::Admin,
            &emails,
        )
    })
    .await
    {
        Ok(csv) => csv_attachment(&filename, csv),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(AdminErrorResponse::internal_error(format!(
                "导出用量记录失败: {}",
                e
            ))),
        )
            .into_response(),
    }
}

/// GET /api/admin/credentials/:id/usage/records/download
/// 下载单个账号全部留存的请求记录（CSV）
pub async fn download_credential_usage_records(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
) -> Response {
    let Some(tracker) = &state.usage_tracker else {
        let error = AdminErrorResponse::internal_error("用量追踪未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    let filename = format!("usage-logs-credential-{id}-{}.csv", export_timestamp());
    let tracker = std::sync::Arc::clone(tracker);
    let service = std::sync::Arc::clone(&state.service);
    match tokio::task::spawn_blocking(move || {
        let emails = service.credential_emails();
        tracker.export_records_csv(ExportScope::Credential(id), ExportAudience::Admin, &emails)
    })
    .await
    {
        Ok(csv) => csv_attachment(&filename, csv),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(AdminErrorResponse::internal_error(format!(
                "导出账号用量记录失败: {}",
                e
            ))),
        )
            .into_response(),
    }
}

/// GET /api/admin/api-keys/:id/usage/records/download
/// 下载单个 API Key 全部留存的请求记录（CSV）
pub async fn download_key_usage_records(
    State(state): State<AdminState>,
    Path(id): Path<u32>,
) -> Response {
    let Some(tracker) = &state.usage_tracker else {
        let error = AdminErrorResponse::internal_error("用量追踪未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    let filename = format!("usage-logs-key-{id}-{}.csv", export_timestamp());
    let tracker = std::sync::Arc::clone(tracker);
    let service = std::sync::Arc::clone(&state.service);
    match tokio::task::spawn_blocking(move || {
        let emails = service.credential_emails();
        tracker.export_records_csv(ExportScope::ApiKey(id), ExportAudience::Admin, &emails)
    })
    .await
    {
        Ok(csv) => csv_attachment(&filename, csv),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(AdminErrorResponse::internal_error(format!(
                "导出 API Key 用量记录失败: {}",
                e
            ))),
        )
            .into_response(),
    }
}

/// GET /api/admin/credentials/:id/failure-logs?page=1&page_size=50
/// 分页获取指定账号的失败日志
pub async fn get_failure_logs(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    let Some(store) = &state.failure_log_store else {
        let error = AdminErrorResponse::internal_error("失败日志未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    let page = params
        .get("page")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1);
    let page_size = params
        .get("page_size")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(50)
        .min(500);
    Json(store.get_paged(id, page, page_size)).into_response()
}

/// GET /api/admin/credentials/:id/throttle-logs?page=1&page_size=50
/// 分页获取指定账号的限流日志
pub async fn get_throttle_logs(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    let Some(store) = &state.throttle_log_store else {
        let error = AdminErrorResponse::internal_error("限流日志未启用");
        return (StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    let page = params
        .get("page")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1);
    let page_size = params
        .get("page_size")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(50)
        .min(500);
    Json(store.get_paged(id, page, page_size)).into_response()
}

#[cfg(test)]
mod tests {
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

    #[tokio::test]
    async fn invalid_api_key_changes_are_400_and_failed_renewal_is_atomic() {
        use crate::model::api_key::{ApiKey, ApiKeyAuthResult, ApiKeyManager};
        let guard = TempDirGuard::new();
        let path = guard.0.join("keys.json");
        let mut original = ApiKey::new(1, "old".into(), None, None, "usd".into(), Some(1.0), None);
        // ApiKey::new 创建即激活会按有效期重算到期时间，这里显式改写为极限值以触发续期溢出
        original.activated_at = Some(chrono::Utc::now());
        original.expires_at = Some(chrono::DateTime::<chrono::Utc>::MAX_UTC);
        let bytes = serde_json::to_vec(&[&original]).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let manager = Arc::new(ApiKeyManager::load(path.clone()).unwrap());
        let state = empty_admin_state().with_api_key_manager(manager.clone());
        for (field, value) in [
            ("durationDays", serde_json::json!(-1.0)),
            ("spendingLimit", serde_json::json!(-2)),
            ("limitUnit", serde_json::json!("eur")),
        ] {
            let payload = serde_json::json!({"name":"changed", field: value});
            let create = create_api_key(
                State(state.clone()),
                Json(serde_json::from_value(payload.clone()).unwrap()),
            )
            .await;
            assert_eq!(create.into_response().status(), StatusCode::BAD_REQUEST);
            let update = update_api_key(
                State(state.clone()),
                Path(1),
                Json(serde_json::from_value(payload).unwrap()),
            )
            .await;
            assert_eq!(update.into_response().status(), StatusCode::BAD_REQUEST);
        }
        let payload = serde_json::json!({"name":"changed", "durationDays":1});
        let update = update_api_key(
            State(state),
            Path(1),
            Json(serde_json::from_value(payload).unwrap()),
        )
        .await;
        assert_eq!(update.into_response().status(), StatusCode::BAD_REQUEST);
        assert_eq!(manager.get_by_id(1).unwrap().name, "old");
        assert!(
            matches!(manager.authenticate(&original.key), ApiKeyAuthResult::Valid {name,..} if &*name == "old")
        );
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }

    #[tokio::test]
    async fn single_day_rejects_noncanonical_and_unrepresentable_dates() {
        let (state, _tracker, _guard) = admin_state_with_usage_tracker();
        for date in ["2026-2-01", "2026-02-29", "-262143-01-01", " 026-01-01"] {
            let response = get_daily_usage_records(
                State(state.clone()),
                Path(date.into()),
                axum::extract::Query(Default::default()),
            )
            .await
            .into_response();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{date}");
        }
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
            protocol: None,
        });
    }

    fn utc_at(s: &str) -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::parse_from_rfc3339(s)
            .unwrap()
            .with_timezone(&chrono::Utc)
    }

    fn parse_test_query(query: &str) -> std::collections::HashMap<String, String> {
        query
            .split('&')
            .filter(|kv| !kv.is_empty())
            .map(|kv| {
                let (k, v) = kv.split_once('=').expect("查询串须为 k=v 形式");
                (k.to_string(), v.to_string())
            })
            .collect()
    }

    async fn call_usage_records(
        state: AdminState,
        query: &str,
    ) -> (axum::http::StatusCode, serde_json::Value) {
        let params = parse_test_query(query);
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
        let (status, body) =
            call_usage_records(state.clone(), "from=2026-10-02&to=2026-10-02").await;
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
        let params = parse_test_query(query);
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
        let params = parse_test_query(query);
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
        let (_, status, _) =
            call_download(empty_admin_state(), "from=2026-10-01&to=2026-10-07").await;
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
                protocol: None,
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

    async fn call_credential_usage_stats(
        state: AdminState,
        id: u64,
        query: &str,
    ) -> (axum::http::StatusCode, serde_json::Value) {
        let params = parse_test_query(query);
        let response =
            get_credential_usage_stats(State(state), Path(id), axum::extract::Query(params))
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
        let manager = Arc::new(ApiKeyManager::load(keys_path).unwrap());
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
        // 短 Key（≤ 14）原样返回
        assert_eq!(by_id(2)["apiKeyName"], "短 Key");
        assert_eq!(by_id(2)["apiKeyMasked"], "sk-short");
        // 已删除 Key：名称与脱敏均为 null
        assert!(by_id(99)["apiKeyName"].is_null());
        assert!(by_id(99)["apiKeyMasked"].is_null());
    }
}
