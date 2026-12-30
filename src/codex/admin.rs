// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Codex 账号管理端点（/api/admin/codex/*）与功能开关（/api/admin/config/codex-enabled）。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};

use super::account::{CodexAccount, CodexUsage};
use super::{enabled, models, set_enabled};
use crate::admin::AdminState;
use crate::admin::types::{AdminErrorResponse, SuccessResponse};

fn failure(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(AdminErrorResponse::api_error(message.into()))).into_response()
}

fn service(state: &AdminState) -> Result<&std::sync::Arc<super::CodexService>, Box<Response>> {
    state.codex.as_ref().ok_or_else(|| {
        Box::new(failure(
            StatusCode::SERVICE_UNAVAILABLE,
            "Codex 账号池未初始化",
        ))
    })
}

/// 返回给前端的账号视图：不含任何令牌
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AccountView {
    id: u64,
    email: String,
    plan_type: String,
    chatgpt_account_id: String,
    status: &'static str,
    error_message: Option<String>,
    at_only: bool,
    disabled: bool,
    cooldown_until: Option<DateTime<Utc>>,
    usage: CodexUsage,
    /// 当日累计使用的周额度百分比，含重置前已观测的增量
    today_percent_7d: Option<f64>,
    /// 剩余「主动重置次数」
    rate_limit_reset_credits: Option<u32>,
    /// 当下「可应用」的重置次数（未触限时为 0）
    applicable_reset_credits: Option<u32>,
    today_requests: u64,
    today_tokens: u64,
    success_requests: u64,
    error_requests: u64,
    rate_limit_hits: u64,
    input_tokens: u64,
    output_tokens: u64,
    last_used_at: Option<DateTime<Utc>>,
    last_refresh_at: Option<DateTime<Utc>>,
    expires_at: Option<DateTime<Utc>>,
    /// 订阅到期/续费时间
    subscription_expires_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}

type TodayTotals = std::collections::BTreeMap<crate::model::usage::CodexIdentity, (u64, u64)>;

async fn today_totals(state: &AdminState) -> Result<TodayTotals, StatusCode> {
    let tracker = state
        .usage_tracker
        .clone()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    crate::common::blocking_query("codex/accounts", move || tracker.codex_today_totals()).await
}

impl AccountView {
    fn new(a: CodexAccount, totals: &TodayTotals) -> Self {
        let (today_requests, today_tokens) =
            totals.get(&a.usage_identity()).copied().unwrap_or_default();
        let today = Local::now().format("%Y-%m-%d").to_string();
        let today_percent_7d = a.usage.today_used_percent_7d(&today);
        let status = a.status();
        let at_only = a.at_only();
        let usage = CodexUsage {
            pre_reset_used_7d: None,
            ..a.usage
        };
        Self {
            status,
            at_only,
            id: a.id,
            email: a.email,
            plan_type: a.plan_type,
            chatgpt_account_id: a.chatgpt_account_id,
            error_message: a.last_error,
            disabled: a.disabled,
            cooldown_until: a.cooldown_until,
            rate_limit_reset_credits: usage.rate_limit_reset_credits,
            applicable_reset_credits: usage.applicable_reset_credits,
            usage,
            today_percent_7d,
            today_requests,
            today_tokens,
            success_requests: a.stats.success_requests,
            error_requests: a.stats.error_requests,
            rate_limit_hits: a.stats.rate_limit_hits,
            input_tokens: a.stats.input_tokens,
            output_tokens: a.stats.output_tokens,
            last_used_at: a.last_used_at,
            last_refresh_at: a.last_refresh_at,
            expires_at: a.expires_at,
            subscription_expires_at: a.subscription_expires_at,
            created_at: a.created_at,
        }
    }
}

#[derive(Serialize)]
struct AccountsResponse {
    accounts: Vec<AccountView>,
    total: usize,
}

/// GET /api/admin/codex/accounts
pub async fn list_accounts(State(state): State<AdminState>) -> Response {
    let svc = match service(&state) {
        Ok(svc) => svc,
        Err(resp) => return *resp,
    };
    let totals = match today_totals(&state).await {
        Ok(totals) => totals,
        Err(status) => return status.into_response(),
    };
    let accounts: Vec<_> = svc
        .store
        .list()
        .into_iter()
        .map(|a| AccountView::new(a, &totals))
        .collect();
    Json(AccountsResponse {
        total: accounts.len(),
        accounts,
    })
    .into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Json,
    Txt,
}

#[derive(Deserialize)]
pub struct ExportRequest {
    ids: Vec<u64>,
    healthy: bool,
    format: ExportFormat,
}

/// 仅返回 CPA 迁移字段，不序列化内部账号状态。
fn export_entry(a: &CodexAccount) -> serde_json::Value {
    serde_json::json!({
        "type": "codex",
        "email": a.email,
        "account_id": a.chatgpt_account_id,
        "plan_type": a.plan_type,
        "access_token": a.access_token,
        "refresh_token": a.refresh_token.as_deref().unwrap_or_default(),
        "expired": a.expires_at.map(|d| d.to_rfc3339()).unwrap_or_default(),
        "last_refresh": a.last_refresh_at.map(|d| d.to_rfc3339()).unwrap_or_default(),
    })
}

/// POST /api/admin/codex/accounts/export；任何范围都必须显式指定 ID。
pub async fn export_accounts(
    State(state): State<AdminState>,
    Json(req): Json<ExportRequest>,
) -> Response {
    let svc = match service(&state) {
        Ok(svc) => svc,
        Err(resp) => return *resp,
    };
    if req.ids.is_empty() || req.ids.contains(&0) {
        return failure(StatusCode::BAD_REQUEST, "请选择要导出的账号");
    }
    let ids: std::collections::HashSet<_> = req.ids.into_iter().collect();
    let accounts = svc.store.list();
    let rows = accounts
        .iter()
        .filter(|a| ids.contains(&a.id) && (!req.healthy || a.status() == "active"));
    let (mut res, count) = match req.format {
        ExportFormat::Json => {
            let mut items: Vec<_> = rows.map(export_entry).collect();
            let count = items.len();
            let body = if count == 1 {
                items.remove(0)
            } else {
                items.into()
            };
            (Json(body).into_response(), count)
        }
        ExportFormat::Txt => {
            let tokens: Vec<_> = rows
                .filter_map(|a| a.refresh_token.as_deref())
                .filter(|s| !s.is_empty() && !s.contains(char::is_whitespace))
                .collect();
            (tokens.join("\n").into_response(), tokens.len())
        }
    };
    let headers = res.headers_mut();
    headers.insert("cache-control", "no-store".parse().unwrap());
    headers.insert("content-disposition", "attachment".parse().unwrap());
    headers.insert("x-content-type-options", "nosniff".parse().unwrap());
    headers.insert("x-export-count", count.into());
    res
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRequest {
    /// `refresh_token` 或 `access_token`
    kind: String,
    tokens: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ImportResult {
    ok: bool,
    email: Option<String>,
    error: Option<String>,
}

/// POST /api/admin/codex/accounts/import
pub async fn import_accounts(
    State(state): State<AdminState>,
    Json(req): Json<ImportRequest>,
) -> Response {
    let svc = match service(&state) {
        Ok(svc) => svc,
        Err(resp) => return *resp,
    };
    if !matches!(req.kind.as_str(), "refresh_token" | "access_token") {
        return failure(
            StatusCode::BAD_REQUEST,
            "kind 只能是 refresh_token 或 access_token",
        );
    }
    let mut results = Vec::new();
    for token in req
        .tokens
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
    {
        let added = if req.kind == "refresh_token" {
            svc.add_by_refresh_token(token).await
        } else {
            svc.add_by_access_token(token)
        };
        results.push(match added {
            Ok(account) => ImportResult {
                ok: true,
                email: Some(account.email),
                error: None,
            },
            Err(error) => ImportResult {
                ok: false,
                email: None,
                error: Some(error),
            },
        });
    }
    Json(serde_json::json!({ "results": results })).into_response()
}

/// POST /api/admin/codex/oauth/auth-url
pub async fn start_login(State(state): State<AdminState>) -> Response {
    let svc = match service(&state) {
        Ok(svc) => svc,
        Err(resp) => return *resp,
    };
    let (session_id, auth_url) = svc.start_login();
    Json(serde_json::json!({ "sessionId": session_id, "authUrl": auth_url })).into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FinishLoginRequest {
    session_id: String,
    callback_url: String,
}

/// POST /api/admin/codex/oauth/exchange
pub async fn finish_login(
    State(state): State<AdminState>,
    Json(req): Json<FinishLoginRequest>,
) -> Response {
    let svc = match service(&state) {
        Ok(svc) => svc,
        Err(resp) => return *resp,
    };
    match svc.finish_login(&req.session_id, &req.callback_url).await {
        Ok(account) => Json(SuccessResponse::new(format!(
            "已添加账号 {}",
            account.email
        )))
        .into_response(),
        Err(message) => failure(StatusCode::BAD_REQUEST, message),
    }
}

/// DELETE /api/admin/codex/accounts/{id}
pub async fn delete_account(State(state): State<AdminState>, Path(id): Path<u64>) -> Response {
    let svc = match service(&state) {
        Ok(svc) => svc,
        Err(resp) => return *resp,
    };
    if svc.store.remove(id) {
        Json(SuccessResponse::new("账号已删除")).into_response()
    } else {
        failure(StatusCode::NOT_FOUND, "账号不存在")
    }
}

#[derive(Deserialize)]
pub struct DisabledRequest {
    disabled: bool,
}

/// POST /api/admin/codex/accounts/{id}/disabled
pub async fn set_disabled(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
    Json(req): Json<DisabledRequest>,
) -> Response {
    let svc = match service(&state) {
        Ok(svc) => svc,
        Err(resp) => return *resp,
    };
    match svc.store.update(id, |a| a.disabled = req.disabled) {
        Some(()) => Json(SuccessResponse::new(if req.disabled {
            "账号已禁用"
        } else {
            "账号已启用"
        }))
        .into_response(),
        None => failure(StatusCode::NOT_FOUND, "账号不存在"),
    }
}

/// POST /api/admin/codex/accounts/{id}/reset
pub async fn reset_account(State(state): State<AdminState>, Path(id): Path<u64>) -> Response {
    let svc = match service(&state) {
        Ok(svc) => svc,
        Err(resp) => return *resp,
    };
    match svc.reset_account(id) {
        Some(_) => Json(SuccessResponse::new("账号状态已恢复")).into_response(),
        None => failure(StatusCode::NOT_FOUND, "账号不存在"),
    }
}

/// GET /api/admin/codex/accounts/{id}/reset-credits
/// 查询账号「主动重置次数」明细（每张券的发放/过期时间）与权威剩余次数
pub async fn get_reset_credits(State(state): State<AdminState>, Path(id): Path<u64>) -> Response {
    let svc = match service(&state) {
        Ok(svc) => svc,
        Err(resp) => return *resp,
    };
    match svc.get_reset_credits(id).await {
        Ok(detail) => Json(detail).into_response(),
        Err(e) => failure(e.status, e.message),
    }
}

/// POST /api/admin/codex/accounts/{id}/reset-credits
/// 消耗 1 次「主动重置次数」立即重置账号限流额度
pub async fn reset_credits(State(state): State<AdminState>, Path(id): Path<u64>) -> Response {
    let svc = match service(&state) {
        Ok(svc) => svc,
        Err(resp) => return *resp,
    };
    match svc.reset_credits(id).await {
        Ok(outcome) => Json(outcome).into_response(),
        Err(e) => failure(e.status, e.message),
    }
}

/// POST /api/admin/codex/accounts/{id}/refresh：刷新令牌，随后拉取最新额度
pub async fn refresh_account(State(state): State<AdminState>, Path(id): Path<u64>) -> Response {
    let svc = match service(&state) {
        Ok(svc) => svc,
        Err(resp) => return *resp,
    };
    if let Err(message) = svc.refresh_account(id, true).await {
        return failure(StatusCode::BAD_GATEWAY, message);
    }
    refresh_usage(State(state), Path(id)).await
}

/// POST /api/admin/codex/accounts/{id}/usage：只拉取额度
pub async fn refresh_usage(State(state): State<AdminState>, Path(id): Path<u64>) -> Response {
    let svc = match service(&state) {
        Ok(svc) => svc,
        Err(resp) => return *resp,
    };
    let account = match svc.refresh_usage(id).await {
        Ok(account) => account,
        Err(message) => return failure(StatusCode::BAD_GATEWAY, message),
    };
    match today_totals(&state).await {
        Ok(totals) => Json(AccountView::new(account, &totals)).into_response(),
        Err(status) => status.into_response(),
    }
}

#[derive(Deserialize)]
pub struct TestRequest {
    model: Option<String>,
}

/// POST /api/admin/codex/accounts/{id}/test
pub async fn test_account(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
    Json(req): Json<TestRequest>,
) -> Response {
    let svc = match service(&state) {
        Ok(svc) => svc,
        Err(resp) => return *resp,
    };
    let model = req
        .model
        .and_then(|m| {
            models::MODELS
                .iter()
                .find(|k| k.eq_ignore_ascii_case(m.trim()))
                .map(|k| (*k).to_string())
        })
        .unwrap_or_else(|| models::DEFAULT_TEST_MODEL.to_string());
    match svc.test_account(id, &model).await {
        Ok(outcome) => Json(serde_json::json!({
            "success": outcome.success,
            "message": outcome.message,
            "latencyMs": outcome.latency_ms,
            "model": model,
        }))
        .into_response(),
        Err(message) => failure(StatusCode::NOT_FOUND, message),
    }
}

/// GET /api/admin/codex/accounts/{id}/models
/// 查询指定账号支持且可路由的 Codex 模型（测试连接弹窗模型选择用）
pub async fn account_supported_models(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
) -> Response {
    let svc = match service(&state) {
        Ok(svc) => svc,
        Err(resp) => return *resp,
    };
    match svc.account_supported_models(id).await {
        Ok(Some(result)) => Json(result).into_response(),
        Ok(None) => failure(StatusCode::NOT_FOUND, "账号不存在"),
        Err(message) => failure(StatusCode::BAD_GATEWAY, message),
    }
}

#[derive(Deserialize)]
pub struct OfficialQuery {
    days: u32,
}

/// 仅管理员主动查看时查询账号的工作区历史；不透传上游错误正文。
pub async fn official_usage(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
    Query(query): Query<OfficialQuery>,
) -> Response {
    if !enabled() {
        return failure(StatusCode::FORBIDDEN, "Codex 代理未开启");
    }
    if !matches!(query.days, 0 | 7 | 30 | 90) {
        return failure(StatusCode::BAD_REQUEST, "不支持的时间范围");
    }
    let svc = match service(&state) {
        Ok(svc) => svc,
        Err(resp) => return *resp,
    };
    match svc.official_usage(id, query.days).await {
        Ok(data) => Json(data).into_response(),
        Err(status) => failure(status, "暂时无法读取此账号的官方统计"),
    }
}

#[derive(Deserialize)]
pub struct AccountModelsQuery {
    api_key_id: Option<u32>,
}

/// GET /api/admin/codex/account-models；对话页按所选 Key 限定账号。
pub async fn account_models(
    State(state): State<AdminState>,
    Query(query): Query<AccountModelsQuery>,
) -> Response {
    if !enabled() {
        return failure(StatusCode::FORBIDDEN, "Codex 代理未开启");
    }
    let svc = match service(&state) {
        Ok(svc) => svc,
        Err(resp) => return *resp,
    };
    let allowed = if let Some(id) = query.api_key_id {
        let Some(key) = state.api_key_manager.as_ref().and_then(|m| m.get_by_id(id)) else {
            return failure(StatusCode::NOT_FOUND, "API Key 不存在");
        };
        if !key.enabled || key.bound_credential_ids.is_some_and(|ids| !ids.is_empty()) {
            return failure(StatusCode::FORBIDDEN, "请使用已启用的 Codex 专用 Key");
        }
        let Some(ids) = key.bound_codex_ids.filter(|ids| !ids.is_empty()) else {
            return failure(StatusCode::FORBIDDEN, "API Key 未绑定 Codex 账号");
        };
        Some(ids)
    } else {
        None
    };
    let result = svc.account_models(allowed.as_deref()).await;
    if result.succeeded == 0 && result.failed > 0 {
        return failure(StatusCode::BAD_GATEWAY, "所有 Codex 账号的模型查询均失败");
    }
    Json(result).into_response()
}

/// GET /api/admin/codex/models
pub async fn list_models() -> Json<Vec<&'static str>> {
    Json(models::MODELS.to_vec())
}

#[derive(Serialize)]
pub struct EnabledResponse {
    enabled: bool,
}

#[derive(Deserialize)]
pub struct SetEnabledRequest {
    enabled: bool,
}

/// GET /api/admin/config/codex-enabled
pub async fn get_enabled() -> Json<EnabledResponse> {
    Json(EnabledResponse { enabled: enabled() })
}

/// PUT /api/admin/config/codex-enabled（热切换并持久化）
pub async fn put_enabled(
    State(state): State<AdminState>,
    Json(req): Json<SetEnabledRequest>,
) -> Response {
    let _guard = state.persist_lock.lock();
    if let Some(path) = &state.config_path
        && let Err(e) = crate::admin::persist_config_field(path, |json| {
            json["codexEnabled"] = serde_json::Value::Bool(req.enabled);
        })
    {
        tracing::error!("持久化 Codex 开关失败: {}", e);
        return failure(StatusCode::INTERNAL_SERVER_ERROR, "配置保存失败");
    }
    set_enabled(req.enabled);
    Json(SuccessResponse::new(if req.enabled {
        "Codex 代理已开启"
    } else {
        "Codex 代理已关闭"
    }))
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex::account::{AccountState, CodexStats};

    #[test]
    fn account_view_exposes_today_percent_7d_from_daily_history() {
        let now = Utc::now();
        let date = now.with_timezone(&Local).date_naive();
        let today = date.to_string();
        let yesterday = date.pred_opt().expect("Local 日期存在前一日").to_string();
        let mut usage = CodexUsage::default();
        usage.daily_percent_7d.insert(yesterday.clone(), 20.0);
        usage.record_daily_percent_7d(26.0, now);
        assert!(usage.daily_percent_7d.contains_key(&yesterday));
        assert!(usage.daily_percent_7d.contains_key(&today));
        let account = CodexAccount {
            id: 1,
            email: "a@x.com".into(),
            chatgpt_account_id: "acct-1".into(),
            plan_type: "plus".into(),
            access_token: "at".into(),
            refresh_token: None,
            expires_at: None,
            subscription_expires_at: None,
            disabled: false,
            state: AccountState::Active,
            last_error: None,
            cooldown_until: None,
            created_at: now,
            last_used_at: None,
            last_refresh_at: None,
            usage,
            stats: CodexStats::default(),
        };
        let totals = TodayTotals::new();
        let view = serde_json::to_value(AccountView::new(account.clone(), &totals)).unwrap();
        assert!((view["todayPercent7d"].as_f64().unwrap() - 6.0).abs() < 1e-9);

        let mut usage = account.usage;
        usage.percent_7d = Some(26.0);
        crate::codex::upstream::apply_wham_usage(
            &mut usage,
            &serde_json::json!({"rate_limit": {"primary_window": {
                "used_percent": 2.0, "limit_window_seconds": 604800
            }}}),
        );
        let view =
            serde_json::to_value(AccountView::new(CodexAccount { usage, ..account }, &totals))
                .unwrap();
        assert_eq!(view["todayPercent7d"], 8.0);
        assert!(view["usage"].get("preResetUsed7d").is_none());
    }
}
