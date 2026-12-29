// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Admin 凭据管理端点：凭据列表/启停/优先级调整/重置启用/余额查询等 REST 处理函数。

use std::convert::Infallible;

use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderValue, StatusCode, header},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use futures::stream::{self, StreamExt};

use super::{
    middleware::AdminState,
    types::{
        AddCredentialRequest, AdminErrorResponse, SetDisabledRequest, SetLoadBalancingModeRequest,
        SetPriorityRequest, SuccessResponse, TestConnectionEvent, UpdateCredentialRequest,
    },
};
use crate::kiro::provider::ProbeOutcome;
use crate::model::client_token_scale::ClientTokenScale;

/// GET /api/admin/credentials
/// 获取所有账号状态
pub async fn get_all_credentials(State(state): State<AdminState>) -> impl IntoResponse {
    let response = state.service.get_all_credentials();
    Json(response)
}

/// POST /api/admin/credentials/:id/disabled
/// 设置账号禁用状态
pub async fn set_credential_disabled(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
    Json(payload): Json<SetDisabledRequest>,
) -> impl IntoResponse {
    match state
        .service
        .set_disabled(id, payload.disabled, payload.only_if_changed)
        .await
    {
        Ok(false) => StatusCode::NO_CONTENT.into_response(),
        Ok(true) => {
            let action = if payload.disabled { "禁用" } else { "启用" };
            Json(SuccessResponse::new(format!("账号 #{} 已{}", id, action))).into_response()
        }
        Err(e) => (e.status_code(), Json(e.into_response())).into_response(),
    }
}

/// POST /api/admin/credentials/:id/priority
/// 设置账号优先级
pub async fn set_credential_priority(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
    Json(payload): Json<SetPriorityRequest>,
) -> impl IntoResponse {
    match state.service.set_priority(id, payload.priority) {
        Ok(_) => Json(SuccessResponse::new(format!(
            "账号 #{} 优先级已设置为 {}",
            id, payload.priority
        )))
        .into_response(),
        Err(e) => (e.status_code(), Json(e.into_response())).into_response(),
    }
}

/// POST /api/admin/credentials/:id/reset
/// 重置失败计数并重新启用
pub async fn reset_failure_count(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
) -> impl IntoResponse {
    match state.service.reset_and_enable(id).await {
        Ok(_) => Json(SuccessResponse::new(format!(
            "账号 #{} 失败计数已重置并重新启用",
            id
        )))
        .into_response(),
        Err(e) => (e.status_code(), Json(e.into_response())).into_response(),
    }
}

/// GET /api/admin/credentials/:id/balance
/// 获取指定账号的余额
pub async fn get_credential_balance(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
) -> impl IntoResponse {
    match state.service.get_balance(id).await {
        Ok(response) => Json(response).into_response(),
        Err(e) => (e.status_code(), Json(e.into_response())).into_response(),
    }
}

/// 测试连接未指定模型时的默认模型（与 OpenAI 层默认 GPT 模型无关，这里用 Claude 主力档）
const DEFAULT_TEST_CONNECTION_MODEL: &str = "claude-sonnet-4.5";

/// 把事件负载序列化成 SSE `Event`
fn sse_event(name: &str, payload: &TestConnectionEvent) -> Event {
    // 结构体只含 Option 字段，序列化不会失败；失败时退化为空对象并留痕，避免中断流
    let data = serde_json::to_string(payload).unwrap_or_else(|e| {
        tracing::error!(error = %e, "test-connection 事件序列化失败");
        "{}".to_string()
    });
    Event::default().event(name).data(data)
}

/// 探针启动前失败（模型无法映射 / provider 未接线）的 SSE 响应
fn error_response(message: String) -> Response {
    let event = TestConnectionEvent {
        text: Some(message),
        ..Default::default()
    };
    let stream = stream::once(async move { Ok::<_, Infallible>(sse_event("error", &event)) });
    Sse::new(stream).into_response()
}

/// GET /api/admin/credentials/:id/test-connection?model=...
///
/// SSE 事件顺序：`start`（回显实际模型）→ `delta`（增量文本，可多次）→
/// `usage`（credits，可多次）→ `done`；任何失败以 `error` 收尾。
///
/// 探针只发往被点账号，不写用量、不累加失败次数、不改账号健康状态。
pub async fn test_connection(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
    Query(params): Query<std::collections::HashMap<String, String>>,
) -> Response {
    let model = params
        .get("model")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_TEST_CONNECTION_MODEL.to_string());

    let (kiro_model, body) = match state.service.build_test_connection_body(&model) {
        Ok(value) => value,
        Err(e) => return error_response(e.to_string()),
    };
    let probe = match state.service.probe_connection(id, body) {
        Ok(probe) => probe,
        Err(e) => return error_response(e.to_string()),
    };

    let start_event = TestConnectionEvent {
        model: Some(kiro_model),
        ..Default::default()
    };
    let head = stream::once(async move { Ok::<_, Infallible>(sse_event("start", &start_event)) });

    let crate::kiro::provider::TestConnectionProbe { receiver, stats } = probe;
    let body_stream = stream::unfold(receiver, |mut receiver| async move {
        match receiver.recv().await {
            Some(ProbeOutcome::Delta(text)) => {
                let event = TestConnectionEvent {
                    text: Some(text),
                    ..Default::default()
                };
                Some((Ok::<_, Infallible>(sse_event("delta", &event)), receiver))
            }
            Some(ProbeOutcome::Credits(credits)) => {
                let event = TestConnectionEvent {
                    credits: Some(credits),
                    ..Default::default()
                };
                Some((Ok::<_, Infallible>(sse_event("usage", &event)), receiver))
            }
            Some(ProbeOutcome::Failed(message)) => {
                let event = TestConnectionEvent {
                    text: Some(message),
                    ..Default::default()
                };
                Some((Ok::<_, Infallible>(sse_event("error", &event)), receiver))
            }
            None => None,
        }
    });

    // 通道关闭即后台任务结束：无论成功或失败都补一条 done 携带耗时统计
    let tail = stream::once(async move {
        let stats = match stats.await {
            Ok(stats) => stats,
            Err(e) => {
                tracing::warn!(error = %e, "test-connection 探针任务异常结束");
                Default::default()
            }
        };
        let event = TestConnectionEvent {
            duration_ms: Some(stats.duration_ms),
            first_token_ms: stats.first_token_ms,
            credits: stats.credits,
            ok: Some(stats.ok),
            ..Default::default()
        };
        Ok::<_, Infallible>(sse_event("done", &event))
    });

    Sse::new(head.chain(body_stream).chain(tail))
        .keep_alive(KeepAlive::default())
        .into_response()
}

/// POST /api/admin/credentials
/// 添加新账号
pub async fn add_credential(
    State(state): State<AdminState>,
    Json(payload): Json<AddCredentialRequest>,
) -> impl IntoResponse {
    match state.service.add_credential(payload).await {
        Ok(response) => Json(response).into_response(),
        Err(e) => (e.status_code(), Json(e.into_response())).into_response(),
    }
}

/// DELETE /api/admin/credentials/:id
/// 删除账号
pub async fn delete_credential(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
) -> impl IntoResponse {
    match state.service.delete_credential(id).await {
        Ok(_) => Json(SuccessResponse::new(format!("账号 #{} 已删除", id))).into_response(),
        Err(e) => (e.status_code(), Json(e.into_response())).into_response(),
    }
}

/// PUT /api/admin/credentials/:id
/// 更新账号配置
pub async fn update_credential(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
    Json(payload): Json<UpdateCredentialRequest>,
) -> impl IntoResponse {
    match state.service.update_credential(id, payload).await {
        Ok(_) => Json(SuccessResponse::new(format!("账号 #{} 已更新", id))).into_response(),
        Err(e) => (e.status_code(), Json(e.into_response())).into_response(),
    }
}

/// GET /api/admin/config/load-balancing
/// 获取负载均衡模式
pub async fn get_load_balancing_mode(State(state): State<AdminState>) -> impl IntoResponse {
    let response = state.service.get_load_balancing_mode();
    Json(response)
}

/// PUT /api/admin/config/load-balancing
/// 设置负载均衡模式
pub async fn set_load_balancing_mode(
    State(state): State<AdminState>,
    Json(payload): Json<SetLoadBalancingModeRequest>,
) -> impl IntoResponse {
    match state.service.set_load_balancing_mode(payload) {
        Ok(response) => Json(response).into_response(),
        Err(e) => (e.status_code(), Json(e.into_response())).into_response(),
    }
}

/// POST /api/admin/credentials/model-counts
/// 批量刷新账号模型数缓存（只处理缺失或已过期的账号），返回刷新结果统计
pub async fn refresh_model_counts(State(state): State<AdminState>) -> impl IntoResponse {
    let (updated, failed) = state.service.refresh_stale_model_counts().await;
    Json(serde_json::json!({
        "success": true,
        "updated": updated,
        "failed": failed,
    }))
}

/// GET /api/admin/credentials/export?ids=1,2
/// 导出账号为格式化 KAM JSON；ids 缺省导出全部
pub async fn export_credentials(
    State(state): State<AdminState>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Response {
    let ids = match parse_export_ids(params.get("ids").map(String::as_str)) {
        Ok(ids) => ids,
        Err(message) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(AdminErrorResponse::invalid_request(message)),
            )
                .into_response();
        }
    };
    let body = state.service.export_credentials(ids.as_deref());
    let filename = format!(
        "kiro-account-manager-export-{}.json",
        chrono::Utc::now().format("%Y-%m-%d_%H-%M-%S")
    );
    json_attachment_response(body, &filename)
}

/// 解析 `ids` 查询参数：缺省 → 导出全部；存在但为空或含非法值 → 错误
fn parse_export_ids(raw: Option<&str>) -> Result<Option<Vec<u64>>, String> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("ids 不能为空（缺省表示导出全部）".to_string());
    }
    let mut ids = Vec::new();
    for item in raw.split(',') {
        let item = item.trim();
        let id = item
            .parse::<u64>()
            .map_err(|_| format!("ids 只能包含正整数账号 ID：{item}"))?;
        if id == 0 {
            return Err(format!("ids 只能包含正整数账号 ID：{item}"));
        }
        ids.push(id);
    }
    Ok(Some(ids))
}

/// 敏感数据下载响应：不缓存 + 不嗅探，文件名固定 ASCII 时间戳
fn json_attachment_response(body: String, filename: &str) -> Response {
    let mut response = body.into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!("attachment; filename=\"{filename}\""))
            .unwrap_or_else(|_| HeaderValue::from_static("attachment")),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, max-age=0"),
    );
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

/// 将管理密码/API Key 脱敏显示（短密文全掩，长密文至多展示首尾各 2 个字符）
fn mask_key(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() < 8 {
        return "***".to_string();
    }
    let prefix: String = chars.iter().take(2).collect();
    let suffix: String = chars.iter().skip(chars.len() - 2).collect();
    format!("{prefix}***{suffix}")
}

/// GET /api/admin/config/auth-keys
/// 获取当前认证密钥（脱敏显示）
pub async fn get_auth_keys(State(state): State<AdminState>) -> impl IntoResponse {
    let admin_psw = mask_key(&state.admin_psw.read());

    Json(super::types::AuthKeysResponse { admin_psw })
}

/// PUT /api/admin/config/auth-keys
/// 修改认证密钥（运行时生效并持久化到 config.json）
pub async fn set_auth_keys(
    State(state): State<AdminState>,
    Json(payload): Json<super::types::SetAuthKeysRequest>,
) -> impl IntoResponse {
    // 验证输入
    if let Some(ref key) = payload.admin_psw
        && key.trim().is_empty()
    {
        let error = super::types::AdminErrorResponse::invalid_request(
            "adminPsw 不能为空（Admin Password）",
        );
        return (
            axum::http::StatusCode::BAD_REQUEST,
            Json(serde_json::json!(error)),
        )
            .into_response();
    }

    let result = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let _guard = state.persist_lock.lock();
        if let Some(config_path) = &state.config_path {
            persist_auth_keys(config_path, &payload.admin_psw)?;
        }
        if let Some(new_password) = payload.admin_psw {
            *state.admin_psw.write() = new_password;
        }
        Ok(())
    })
    .await
    .map_err(anyhow::Error::from)
    .and_then(|saved| saved);
    if let Err(error) = result {
        tracing::error!("持久化认证密钥失败: {}", error);
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(AdminErrorResponse::internal_error("保存认证密钥失败")),
        )
            .into_response();
    }

    Json(SuccessResponse::new("认证密钥已更新")).into_response()
}

/// GET /api/admin/config/suggestion-mode
/// 获取 Suggestion Mode 输入建议请求放行开关
pub async fn get_suggestion_mode(State(state): State<AdminState>) -> impl IntoResponse {
    let enabled = state
        .suggestion_mode
        .as_ref()
        .map(|f| f.load(std::sync::atomic::Ordering::Relaxed))
        .unwrap_or(false);
    Json(super::types::SuggestionModeResponse { enabled })
}

/// PUT /api/admin/config/suggestion-mode
/// 设置 Suggestion Mode 输入建议请求放行开关（运行时热切换并持久化到 config.json）
pub async fn set_suggestion_mode(
    State(state): State<AdminState>,
    Json(payload): Json<super::types::SetSuggestionModeRequest>,
) -> impl IntoResponse {
    let Some(flag) = &state.suggestion_mode else {
        let error = super::types::AdminErrorResponse::internal_error("Suggestion Mode 开关未启用");
        return (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!(error)),
        )
            .into_response();
    };

    // 持久化到 config.json（重启后保持；persist_lock 防止与其他 PUT 并发覆盖）。
    // 热更新在锁内执行：保证「内存顺序与磁盘顺序一致」，避免并发请求出现
    // 内存为后值、磁盘为先值 → 重启后设置回退。
    let _guard = state.persist_lock.lock();
    if let Some(ref config_path) = state.config_path
        && let Err(e) = persist_suggestion_mode(config_path, payload.enabled)
    {
        tracing::error!("持久化 Suggestion Mode 开关失败: {}", e);
        let error = super::types::AdminErrorResponse::internal_error("配置保存失败");
        return (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!(error)),
        )
            .into_response();
    }
    flag.store(payload.enabled, std::sync::atomic::Ordering::Relaxed);

    Json(SuccessResponse::new(if payload.enabled {
        "Suggestion Mode 已放行"
    } else {
        "Suggestion Mode 已拦截"
    }))
    .into_response()
}

/// GET /api/admin/config/client-token-passthrough
/// 获取客户端 Token 上报比例。
pub async fn get_client_token_passthrough() -> impl IntoResponse {
    let scale = ClientTokenScale::current();
    Json(super::types::ClientTokenPassthroughResponse {
        enabled: scale == ClientTokenScale::ONE,
        scale,
    })
}

/// PUT /api/admin/config/client-token-passthrough
/// 持久化后对新请求生效。
pub async fn set_client_token_passthrough(
    State(state): State<AdminState>,
    Json(payload): Json<super::types::SetClientTokenPassthroughRequest>,
) -> impl IntoResponse {
    use super::types::SetClientTokenPassthroughRequest as Request;
    let scale = match payload {
        Request::Scale { scale } => scale,
        Request::Legacy { enabled } => enabled.into(),
    };
    // 持久化到 config.json（重启后保持；persist_lock 防止与其他 PUT 并发覆盖）。
    // 热更新在锁内执行，保证内存与磁盘写入顺序一致（见 set_suggestion_mode 注释）。
    let _guard = state.persist_lock.lock();
    if let Some(ref config_path) = state.config_path
        && let Err(e) = persist_client_token_scale(config_path, scale)
    {
        tracing::error!("持久化客户端 Token 上报比例失败: {}", e);
        let error = super::types::AdminErrorResponse::internal_error("配置保存失败");
        return (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!(error)),
        )
            .into_response();
    }
    scale.activate();
    Json(SuccessResponse::new("客户端 Token 上报比例已保存")).into_response()
}

/// GET /api/admin/config/thinking-as-text
/// 获取思考文本化开关
pub async fn get_thinking_as_text() -> impl IntoResponse {
    Json(super::types::ThinkingAsTextResponse {
        enabled: crate::anthropic::thinking_as_text_enabled(),
    })
}

/// PUT /api/admin/config/thinking-as-text
/// 设置思考文本化开关（运行时热切换并持久化到 config.json；仅影响之后的新请求）
pub async fn set_thinking_as_text(
    State(state): State<AdminState>,
    Json(payload): Json<super::types::SetThinkingAsTextRequest>,
) -> impl IntoResponse {
    // 热更新在锁内执行，保证内存与磁盘写入顺序一致（见 set_suggestion_mode 注释）
    let _guard = state.persist_lock.lock();
    if let Some(ref config_path) = state.config_path
        && let Err(e) = persist_thinking_as_text(config_path, payload.enabled)
    {
        tracing::error!("持久化思考文本化开关失败: {}", e);
        let error = super::types::AdminErrorResponse::internal_error("配置保存失败");
        return (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!(error)),
        )
            .into_response();
    }
    crate::anthropic::set_thinking_as_text(payload.enabled);

    Json(SuccessResponse::new(if payload.enabled {
        "思考文本化已开启"
    } else {
        "思考文本化已关闭"
    }))
    .into_response()
}

/// 将思考文本化开关写回 config.json
fn persist_thinking_as_text(config_path: &std::path::Path, enabled: bool) -> anyhow::Result<()> {
    persist_config_field(config_path, |json| {
        json["thinkingAsText"] = serde_json::Value::Bool(enabled);
    })
}

/// GET /api/admin/config/thinking-collapse
/// 获取思考折叠开关
pub async fn get_thinking_collapse() -> impl IntoResponse {
    Json(super::types::ThinkingCollapseResponse {
        enabled: crate::anthropic::thinking_collapse_enabled(),
    })
}

/// PUT /api/admin/config/thinking-collapse
/// 设置思考折叠开关（运行时热切换并持久化到 config.json；仅影响之后的新请求）
pub async fn set_thinking_collapse(
    State(state): State<AdminState>,
    Json(payload): Json<super::types::SetThinkingCollapseRequest>,
) -> impl IntoResponse {
    // 热更新在锁内执行，保证内存与磁盘写入顺序一致（见 set_suggestion_mode 注释）
    let _guard = state.persist_lock.lock();
    if let Some(ref config_path) = state.config_path
        && let Err(e) = persist_thinking_collapse(config_path, payload.enabled)
    {
        tracing::error!("持久化思考折叠开关失败: {}", e);
        let error = super::types::AdminErrorResponse::internal_error("配置保存失败");
        return (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!(error)),
        )
            .into_response();
    }
    crate::anthropic::set_thinking_collapse(payload.enabled);

    Json(SuccessResponse::new(if payload.enabled {
        "思考折叠已开启"
    } else {
        "思考折叠已关闭"
    }))
    .into_response()
}

/// 将思考折叠开关写回 config.json
fn persist_thinking_collapse(config_path: &std::path::Path, enabled: bool) -> anyhow::Result<()> {
    persist_config_field(config_path, |json| {
        json["thinkingCollapse"] = serde_json::Value::Bool(enabled);
    })
}

/// GET /api/admin/config/show-session-credits
/// 获取会话 credits 汇总行开关
pub async fn get_show_session_credits() -> impl IntoResponse {
    Json(super::types::ShowSessionCreditsResponse {
        enabled: crate::anthropic::show_session_credits_enabled(),
    })
}

/// PUT /api/admin/config/show-session-credits
/// 设置会话 credits 汇总行开关（运行时热切换并持久化到 config.json；仅影响之后的新请求）
pub async fn set_show_session_credits(
    State(state): State<AdminState>,
    Json(payload): Json<super::types::SetShowSessionCreditsRequest>,
) -> impl IntoResponse {
    // 热更新在锁内执行，保证内存与磁盘写入顺序一致（见 set_suggestion_mode 注释）
    let _guard = state.persist_lock.lock();
    if let Some(ref config_path) = state.config_path
        && let Err(e) = persist_show_session_credits(config_path, payload.enabled)
    {
        tracing::error!("持久化会话 credits 汇总行开关失败: {}", e);
        let error = super::types::AdminErrorResponse::internal_error("配置保存失败");
        return (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!(error)),
        )
            .into_response();
    }
    crate::anthropic::set_show_session_credits(payload.enabled);

    Json(SuccessResponse::new(if payload.enabled {
        "会话 credits 汇总行已开启"
    } else {
        "会话 credits 汇总行已关闭"
    }))
    .into_response()
}

/// 将会话 credits 汇总行开关写回 config.json
fn persist_show_session_credits(
    config_path: &std::path::Path,
    enabled: bool,
) -> anyhow::Result<()> {
    persist_config_field(config_path, |json| {
        json["showSessionCredits"] = serde_json::Value::Bool(enabled);
    })
}

/// GET /api/admin/config/redact-secrets
pub async fn get_redact_secrets() -> impl IntoResponse {
    Json(super::types::RedactSwitchResponse {
        enabled: crate::redact::Scope::current().secrets,
    })
}

/// PUT /api/admin/config/redact-secrets（热切换并持久化；仅影响之后的新请求）
pub async fn set_redact_secrets(
    State(state): State<AdminState>,
    Json(payload): Json<super::types::SetRedactSwitchRequest>,
) -> impl IntoResponse {
    set_redact_switch(
        state,
        payload.enabled,
        "redactSecrets",
        crate::redact::set_redact_secrets,
        "密钥脱敏",
    )
}

/// GET /api/admin/config/redact-personal
pub async fn get_redact_personal() -> impl IntoResponse {
    Json(super::types::RedactSwitchResponse {
        enabled: crate::redact::Scope::current().personal,
    })
}

/// PUT /api/admin/config/redact-personal（热切换并持久化；仅影响之后的新请求）
pub async fn set_redact_personal(
    State(state): State<AdminState>,
    Json(payload): Json<super::types::SetRedactSwitchRequest>,
) -> impl IntoResponse {
    set_redact_switch(
        state,
        payload.enabled,
        "redactPersonal",
        crate::redact::set_redact_personal,
        "个人信息脱敏",
    )
}

/// 两个脱敏开关共用：引擎不可用时拒绝开启（否则开关显示已开启、请求全部 503），
/// 持久化后热切换
fn set_redact_switch(
    state: AdminState,
    enabled: bool,
    field: &'static str,
    apply: fn(bool),
    label: &'static str,
) -> axum::response::Response {
    if enabled && crate::redact::engine().is_none() {
        let error = super::types::AdminErrorResponse::internal_error("脱敏引擎未初始化，无法开启");
        return (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!(error)),
        )
            .into_response();
    }
    let _guard = state.persist_lock.lock();
    if let Some(ref config_path) = state.config_path
        && let Err(e) = persist_redact_field(config_path, field, enabled)
    {
        tracing::error!("持久化{label}开关失败: {}", e);
        let error = super::types::AdminErrorResponse::internal_error("配置保存失败");
        return (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!(error)),
        )
            .into_response();
    }
    apply(enabled);

    let message = if enabled {
        format!("{label}已开启")
    } else {
        format!("{label}已关闭")
    };
    Json(SuccessResponse::new(message)).into_response()
}

/// 将脱敏开关写回 config.json
fn persist_redact_field(
    config_path: &std::path::Path,
    field: &str,
    enabled: bool,
) -> anyhow::Result<()> {
    persist_config_field(config_path, |json| {
        json[field] = serde_json::Value::Bool(enabled);
    })
}

/// GET /api/admin/config/cli-protocol
/// 获取全局 kiro-cli 请求形态开关
pub async fn get_cli_protocol(State(state): State<AdminState>) -> impl IntoResponse {
    Json(super::types::CliProtocolResponse {
        enabled: state.service.cli_protocol(),
    })
}

/// PUT /api/admin/config/cli-protocol
/// 设置全局 kiro-cli 请求形态开关（运行时热切换并持久化到 config.json；仅影响之后的新请求）
pub async fn set_cli_protocol(
    State(state): State<AdminState>,
    Json(payload): Json<super::types::SetCliProtocolRequest>,
) -> impl IntoResponse {
    // 热更新在锁内执行，保证内存与磁盘写入顺序一致（见 set_suggestion_mode 注释）
    let _guard = state.persist_lock.lock();
    if let Some(ref config_path) = state.config_path
        && let Err(e) = persist_cli_protocol(config_path, payload.enabled)
    {
        tracing::error!("持久化 kiro-cli 请求形态开关失败: {}", e);
        let error = super::types::AdminErrorResponse::internal_error("配置保存失败");
        return (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!(error)),
        )
            .into_response();
    }
    state.service.set_cli_protocol(payload.enabled);

    Json(SuccessResponse::new(if payload.enabled {
        "kiro-cli 请求形态已开启"
    } else {
        "kiro-cli 请求形态已关闭"
    }))
    .into_response()
}

/// 将全局 kiro-cli 请求形态开关写回 config.json
fn persist_cli_protocol(config_path: &std::path::Path, enabled: bool) -> anyhow::Result<()> {
    persist_config_field(config_path, |json| {
        json["cliProtocol"] = serde_json::Value::Bool(enabled);
    })
}

/// GET /api/admin/config/dump-kiro-body
/// 获取 Kiro 请求体落盘取证开关
pub async fn get_dump_kiro_body() -> impl IntoResponse {
    Json(super::types::DumpKiroBodyResponse {
        enabled: crate::anthropic::kiro_body_dump_enabled(),
    })
}

/// PUT /api/admin/config/dump-kiro-body
/// 设置 Kiro 请求体落盘取证开关（运行时热切换并持久化到 config.json；仅影响之后的新请求）
pub async fn set_dump_kiro_body(
    State(state): State<AdminState>,
    Json(payload): Json<super::types::SetDumpKiroBodyRequest>,
) -> impl IntoResponse {
    // 热更新在锁内执行，保证内存与磁盘写入顺序一致（见 set_suggestion_mode 注释）
    let _guard = state.persist_lock.lock();
    if let Some(ref config_path) = state.config_path
        && let Err(e) = persist_dump_kiro_body(config_path, payload.enabled)
    {
        tracing::error!("持久化 Kiro 请求体落盘开关失败: {}", e);
        let error = serde_json::json!({
            "success": false,
            "message": "配置保存失败",
            "runtimeEnabled": crate::anthropic::kiro_body_dump_enabled(),
            "persisted": false,
        });
        return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, Json(error)).into_response();
    }
    crate::anthropic::set_kiro_body_dump_enabled(payload.enabled);
    if payload.enabled {
        // 与 main.rs 启动时开启的告警保持一致：落盘含完整请求内容（可能含敏感信息），定位后应关闭
        tracing::warn!(
            "已开启 Kiro 请求体落盘取证（热切换）：请求体将写入 app/config/kiro-body-dump/，包含完整对话内容与凭据信息，定位问题后请及时关闭"
        );
    }

    Json(SuccessResponse::new(if payload.enabled {
        "Kiro 请求体落盘已开启"
    } else {
        "Kiro 请求体落盘已关闭"
    }))
    .into_response()
}

/// 将 Kiro 请求体落盘取证开关写回 config.json
fn persist_dump_kiro_body(config_path: &std::path::Path, enabled: bool) -> anyhow::Result<()> {
    persist_config_field(config_path, |json| {
        json["dumpKiroBody"] = serde_json::Value::Bool(enabled);
    })
}

/// 将 Suggestion Mode 开关写回 config.json
fn persist_suggestion_mode(config_path: &std::path::Path, enabled: bool) -> anyhow::Result<()> {
    persist_config_field(config_path, |json| {
        json["forwardSuggestionMode"] = serde_json::Value::Bool(enabled);
    })
}

/// GET /api/admin/config/debug-logs
/// 获取 DEBUG 日志开关
pub async fn get_debug_logs() -> impl IntoResponse {
    Json(super::types::DebugLogsResponse {
        enabled: crate::logging::debug_logs_enabled(),
    })
}

/// PUT /api/admin/config/debug-logs
/// 设置 DEBUG 日志开关（全局过滤器热切换并持久化到 config.json）
pub async fn set_debug_logs(
    State(state): State<AdminState>,
    Json(payload): Json<super::types::SetDebugLogsRequest>,
) -> impl IntoResponse {
    // 热更新在锁内执行，保证内存与磁盘写入顺序一致（见 set_suggestion_mode 注释）
    let _guard = state.persist_lock.lock();
    if let Some(ref config_path) = state.config_path
        && let Err(e) = persist_debug_logs(config_path, payload.enabled)
    {
        tracing::error!("持久化 DEBUG 日志开关失败: {}", e);
        let error = super::types::AdminErrorResponse::internal_error("配置保存失败");
        return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, Json(error)).into_response();
    }
    if let Err(msg) = crate::logging::set_debug_enabled(payload.enabled) {
        tracing::error!("热切换 DEBUG 日志开关失败: {}", msg);
        let error = super::types::AdminErrorResponse::internal_error(&msg);
        return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, Json(error)).into_response();
    }

    Json(SuccessResponse::new(if payload.enabled {
        "DEBUG 日志已开启（热生效，控制台 / 日志文件 / 日志页一致）"
    } else {
        "DEBUG 日志已关闭（热生效，已捕获的 DEBUG 记录保留）"
    }))
    .into_response()
}

/// 将 DEBUG 日志开关写回 config.json
fn persist_debug_logs(config_path: &std::path::Path, enabled: bool) -> anyhow::Result<()> {
    persist_config_field(config_path, |json| {
        json["debugLogs"] = serde_json::Value::Bool(enabled);
    })
}

/// 读取 config.json 持久化的 port / proxyUrl
///
/// 这两项无运行时热值概念；文件缺失、解析失败或字段缺失时回退默认值
/// （port → 8080，proxyUrl → None，与 Config serde default 一致）。
fn read_persisted_port_and_proxy(config_path: Option<&std::path::Path>) -> (u16, Option<String>) {
    let (mut port, mut proxy_url) = (0u16, None);
    if let Some(config_path) = config_path
        && let Ok(content) = std::fs::read_to_string(config_path)
        && let Ok(json) = serde_json::from_str::<serde_json::Value>(&content)
    {
        port = json["port"].as_u64().unwrap_or(8080) as u16;
        proxy_url = json["proxyUrl"].as_str().map(str::to_string);
    }
    if port == 0 {
        port = 8080;
    }
    (port, proxy_url)
}

/// GET /api/admin/config/runtime
/// 获取运行时配置（port / proxyUrl / writeChunkingMaxLines）
pub async fn get_runtime_config(State(state): State<AdminState>) -> impl IntoResponse {
    let (port, proxy_url) = read_persisted_port_and_proxy(state.config_path.as_deref());

    Json(super::types::RuntimeConfigResponse {
        port,
        proxy_url,
        write_chunking_max_lines: crate::anthropic::write_chunking_max_lines(),
    })
}

/// 校验上游代理地址：空 = 清除，或 http/https/socks5 URL（须可解析且含主机）
fn validate_proxy_url(url: &str) -> Result<(), String> {
    if url.is_empty() {
        return Ok(());
    }
    let parsed = reqwest::Url::parse(url).map_err(|_| {
        "proxyUrl 必须是有效的 URL（支持 http://、https://、socks5://，空串表示清除）".to_string()
    })?;
    if !matches!(parsed.scheme(), "http" | "https" | "socks5") || parsed.host_str().is_none() {
        return Err("proxyUrl 必须使用 http/https/socks5 协议且包含主机名".to_string());
    }
    Ok(())
}

/// PUT /api/admin/config/runtime
/// 设置运行时配置：writeChunkingMaxLines 热切换 + 各字段写回 config.json（port/proxyUrl 重启后生效）
pub async fn set_runtime_config(
    State(state): State<AdminState>,
    Json(payload): Json<super::types::SetRuntimeConfigRequest>,
) -> impl IntoResponse {
    // 输入校验（先于任何状态修改）
    if let Some(port) = payload.port
        && port == 0
    {
        let error = super::types::AdminErrorResponse::invalid_request("port 必须在 1–65535 范围内");
        return (axum::http::StatusCode::BAD_REQUEST, Json(error)).into_response();
    }
    if let Some(ref url) = payload.proxy_url
        && let Err(msg) = validate_proxy_url(url)
    {
        let error = super::types::AdminErrorResponse::invalid_request(msg);
        return (axum::http::StatusCode::BAD_REQUEST, Json(error)).into_response();
    }

    // 持久化写回 config.json（重启后保持；persist_lock 防止与其他 PUT 并发覆盖）。
    // writeChunkingMaxLines 热切换同样在锁内执行，保证内存与磁盘写入顺序一致。
    let _guard = state.persist_lock.lock();
    if let Some(ref config_path) = state.config_path {
        let result = persist_config_field(config_path, |json| {
            if let Some(lines) = payload.write_chunking_max_lines {
                json["writeChunkingMaxLines"] = serde_json::json!(lines);
            }
            if let Some(port) = payload.port {
                json["port"] = serde_json::json!(port);
            }
            if let Some(ref url) = payload.proxy_url {
                if url.is_empty() {
                    if let Some(map) = json.as_object_mut() {
                        map.remove("proxyUrl");
                    }
                } else {
                    json["proxyUrl"] = serde_json::Value::String(url.clone());
                }
            }
        });
        if let Err(e) = result {
            tracing::error!("持久化运行时配置失败: {}", e);
            let error = super::types::AdminErrorResponse::internal_error("配置保存失败");
            return (axum::http::StatusCode::INTERNAL_SERVER_ERROR, Json(error)).into_response();
        }
    }
    if let Some(lines) = payload.write_chunking_max_lines {
        crate::anthropic::set_write_chunking_max_lines(lines);
    }

    // 响应消息按字段区分生效方式
    let mut parts = Vec::new();
    if payload.write_chunking_max_lines.is_some() {
        parts.push("writeChunkingMaxLines 已热生效（仅影响之后的新请求）");
    }
    if payload.port.is_some() {
        parts.push("port 已保存（重启后生效）");
    }
    if payload.proxy_url.is_some() {
        parts.push("proxyUrl 已保存（重启后生效）");
    }
    Json(SuccessResponse::new(parts.join("，"))).into_response()
}

/// 启动迁移完成后移除 config.json 中已弃用的全局 maxRpmPerCredential
pub fn remove_legacy_max_rpm_key(config_path: &std::path::Path) -> anyhow::Result<()> {
    persist_config_field(config_path, |json| {
        if let Some(map) = json.as_object_mut() {
            map.remove("maxRpmPerCredential");
        }
    })
}

/// 只持久化数字，避免冲突的旧配置。
fn persist_client_token_scale(
    config_path: &std::path::Path,
    scale: ClientTokenScale,
) -> anyhow::Result<()> {
    persist_config_field(config_path, |json| {
        json["clientTokenScale"] = serde_json::json!(scale);
        if let Some(fields) = json.as_object_mut() {
            fields.remove("clientTokenPassthrough");
        }
    })
}

/// config.json 通用读改写：修改字段后经临时文件 + rename 原子替换，
/// 避免进程在写入中途崩溃产生半截文件。调用方须先持有 `AdminState.persist_lock`。
pub(crate) fn persist_config_field(
    config_path: &std::path::Path,
    mutate: impl FnOnce(&mut serde_json::Value),
) -> anyhow::Result<()> {
    let content = std::fs::read_to_string(config_path)?;
    let mut json: serde_json::Value = serde_json::from_str(&content)?;
    mutate(&mut json);

    let output = serde_json::to_string_pretty(&json)?;
    crate::common::fs::atomic_write(config_path, output.as_bytes())?;
    Ok(())
}

/// 将修改后的密钥写回 config.json
fn persist_auth_keys(
    config_path: &std::path::Path,
    new_admin_psw: &Option<String>,
) -> anyhow::Result<()> {
    persist_config_field(config_path, |json| {
        if let Some(key) = new_admin_psw {
            json["adminPsw"] = serde_json::Value::String(key.clone());
            if let Some(map) = json.as_object_mut() {
                map.remove("adminApiKey");
            }
        }
    })
}

/// 单批次最多允许查询的 IP 数量
const MAX_GEO_BATCH_IPS: usize = 200;

/// GET /api/admin/geo/batch?ips=ip1,ip2,...
/// 批量查询 IP 归属地
pub async fn get_geo_batch(
    State(state): State<AdminState>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    let Some(resolver) = &state.geo_resolver else {
        let error = super::types::AdminErrorResponse::internal_error("归属地解析未启用");
        return (axum::http::StatusCode::SERVICE_UNAVAILABLE, Json(error)).into_response();
    };
    let ips: Vec<&str> = params
        .get("ips")
        .map(|v| v.split(',').filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    if ips.len() > MAX_GEO_BATCH_IPS {
        let error = super::types::AdminErrorResponse::invalid_request(format!(
            "单批次最多查询 {MAX_GEO_BATCH_IPS} 个 IP"
        ));
        return (axum::http::StatusCode::BAD_REQUEST, Json(error)).into_response();
    }
    let (result, updating) = resolver.query(ips);
    let headers = [
        ("cache-control", "no-store"),
        ("x-geo-updating", if updating { "1" } else { "0" }),
    ];
    (headers, Json(result)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每个测试用独立子目录，避免并行测试共享同一 temp 目录互删
    fn temp_config_dir(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("kiro-admin-test-{}-{}", tag, std::process::id()))
    }

    #[tokio::test]
    async fn conditional_disable_preserves_quota_and_single_account_behavior() {
        use crate::admin::AdminService;
        use crate::kiro::model::credentials::KiroCredentials;
        use crate::kiro::token_manager::{DisabledReason, MultiTokenManager};
        use std::sync::Arc;

        let cred = KiroCredentials {
            subscription_title: Some("KIRO PRO".into()),
            ..Default::default()
        };
        let manager =
            MultiTokenManager::new(Default::default(), vec![cred], None, None, false).unwrap();
        let state = AdminState::new(
            Default::default(),
            AdminService::new(Arc::new(manager.clone())),
        );
        let send = |json: &str| {
            let payload = serde_json::from_str(json).unwrap();
            set_credential_disabled(State(state.clone()), Path(1), Json(payload))
        };
        let disable = r#"{"disabled":true,"onlyIfChanged":true}"#;
        let enable = r#"{"disabled":false,"onlyIfChanged":true}"#;
        manager.report_quota_exhausted(1);
        assert_eq!(
            send(disable).await.into_response().status(),
            StatusCode::NO_CONTENT
        );
        let reason = || manager.snapshot().entries[0].disabled_reason;
        assert_eq!(reason(), Some(DisabledReason::QuotaExceeded));
        let single = send(r#"{"disabled":true}"#).await.into_response();
        assert_eq!(single.status(), StatusCode::OK);
        assert_eq!(reason(), Some(DisabledReason::Manual));
        assert_eq!(send(enable).await.into_response().status(), StatusCode::OK);
        manager.report_failure(1);
        assert_eq!(
            send(enable).await.into_response().status(),
            StatusCode::NO_CONTENT
        );
        assert_eq!(manager.snapshot().entries[0].failure_count, 1);
        assert_eq!(send(disable).await.into_response().status(), StatusCode::OK);
        assert_eq!(reason(), Some(DisabledReason::Manual));
    }

    async fn check_password_persistence() {
        use crate::admin::{service::AdminService, types::SetAuthKeysRequest};
        use crate::kiro::token_manager::MultiTokenManager;
        use parking_lot::RwLock;
        use std::sync::Arc;

        let dir = std::env::temp_dir().join(format!("kiro-auth-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{"adminApiKey":"old-key","port":8080}"#).unwrap();
        let manager =
            MultiTokenManager::new(Default::default(), vec![], None, None, false).unwrap();
        let state = AdminState::new(
            Arc::new(RwLock::new("old-key".into())),
            AdminService::new(Arc::new(manager)),
        )
        .with_config_path(path.clone());
        let change = |password: &str| {
            set_auth_keys(
                State(state.clone()),
                Json(SetAuthKeysRequest {
                    admin_psw: Some(password.into()),
                }),
            )
        };

        assert_eq!(
            change("new-key").await.into_response().status(),
            StatusCode::OK
        );
        let persisted = std::fs::read(&path).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&persisted).unwrap(),
            serde_json::json!({"adminPsw":"new-key","port":8080})
        );
        assert_eq!(&*state.admin_psw.read(), "new-key");

        // Make the configured path inaccessible while retaining the last committed file.
        let moved = dir.with_extension("moved");
        std::fs::rename(&dir, &moved).unwrap();
        assert_eq!(
            change("failed-key").await.into_response().status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
        std::fs::rename(&moved, &dir).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), persisted);
        assert_eq!(&*state.admin_psw.read(), "new-key");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_password_and_load_mode_updates_preserve_both_fields() {
        use crate::{
            admin::AdminService, kiro::token_manager::MultiTokenManager, model::config::Config,
        };
        use std::sync::Arc;

        let dir = temp_config_dir("password-and-mode");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{"adminPsw":"old"}"#).unwrap();
        let config_lock = Arc::default();
        let manager = Arc::new(
            MultiTokenManager::new_with_config_lock(
                Config::load(&path).unwrap(),
                vec![],
                None,
                None,
                true,
                Arc::clone(&config_lock),
            )
            .unwrap(),
        );
        let state = AdminState::new(
            Arc::new(parking_lot::RwLock::new("old".into())),
            AdminService::new(manager.clone()),
        )
        .with_config_lock(config_lock)
        .with_config_path(path.clone());
        let mode_manager = manager.clone();
        let mode = tokio::task::spawn_blocking(move || {
            mode_manager.set_load_balancing_mode("balanced".into())
        });
        let (password, mode) = tokio::join!(
            set_auth_keys(
                State(state.clone()),
                Json(super::super::types::SetAuthKeysRequest {
                    admin_psw: Some("new".into())
                })
            ),
            mode
        );
        assert_eq!(password.into_response().status(), StatusCode::OK);
        mode.unwrap().unwrap();
        let reloaded = Config::load(&path).unwrap();
        assert_eq!(reloaded.admin_psw.as_deref(), Some("new"));
        assert_eq!(reloaded.load_balancing_mode, "balanced");

        std::fs::remove_dir_all(&dir).unwrap();
        assert!(manager.set_load_balancing_mode("priority".into()).is_err());
        assert_eq!(manager.get_load_balancing_mode(), "balanced");
    }

    #[tokio::test]
    async fn password_persistence_current_thread() {
        check_password_persistence().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn password_persistence_multi_thread() {
        check_password_persistence().await;
    }

    #[test]
    fn test_json_attachment_response_sets_download_headers() {
        let response = json_attachment_response("{}".to_string(), "export.json");
        let headers = response.headers();
        assert_eq!(
            headers[header::CONTENT_TYPE],
            "application/json; charset=utf-8"
        );
        assert_eq!(
            headers[header::CONTENT_DISPOSITION],
            "attachment; filename=\"export.json\""
        );
        assert_eq!(headers[header::CACHE_CONTROL], "no-store, max-age=0");
        assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    }

    #[test]
    fn test_parse_export_ids_none_means_all() {
        assert_eq!(parse_export_ids(None), Ok(None));
    }

    #[test]
    fn test_parse_export_ids_accepts_list() {
        assert_eq!(parse_export_ids(Some("1, 2,3")), Ok(Some(vec![1, 2, 3])));
    }

    #[test]
    fn test_parse_export_ids_rejects_invalid() {
        assert!(parse_export_ids(Some("")).is_err());
        assert!(parse_export_ids(Some("1,abc")).is_err());
        assert!(parse_export_ids(Some("0")).is_err());
    }

    #[test]
    fn test_persist_suggestion_mode_roundtrip() {
        let dir = temp_config_dir("sugg");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{"host":"127.0.0.1","port":8080}"#).unwrap();

        persist_suggestion_mode(&path, true).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["forwardSuggestionMode"], serde_json::Value::Bool(true));
        // 原有字段不被破坏
        assert_eq!(json["host"], "127.0.0.1");

        persist_suggestion_mode(&path, false).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            json["forwardSuggestionMode"],
            serde_json::Value::Bool(false)
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn client_token_scale_accepts_legacy_or_scale_only() {
        use crate::admin::types::SetClientTokenPassthroughRequest as Request;
        for raw in [r#"{"enabled":false}"#, r#"{"scale":1.23}"#] {
            assert!(serde_json::from_str::<Request>(raw).is_ok());
        }
        for raw in [
            "{}",
            r#"{"scale":0}"#,
            r#"{"scale":11}"#,
            r#"{"scale":0.00001}"#,
            r#"{"scale":1,"enabled":false}"#,
        ] {
            assert!(serde_json::from_str::<Request>(raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn test_persist_client_token_scale_roundtrip() {
        let dir = temp_config_dir("ctp");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{"host":"127.0.0.1","clientTokenPassthrough":false}"#,
        )
        .unwrap();
        for ratio in [1.25, 0.6657, 1.0] {
            let scale = ClientTokenScale::try_from(ratio).unwrap();
            persist_client_token_scale(&path, scale).unwrap();
            let json: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(json["host"], "127.0.0.1");
            assert!(json.get("clientTokenPassthrough").is_none());
            let config: crate::model::config::Config = serde_json::from_value(json).unwrap();
            assert_eq!(config.effective_client_token_scale(), scale);
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_persist_cli_protocol_roundtrip() {
        let dir = temp_config_dir("cli");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{"host":"127.0.0.1"}"#).unwrap();

        persist_cli_protocol(&path, false).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["cliProtocol"], serde_json::Value::Bool(false));
        assert_eq!(json["host"], "127.0.0.1");

        persist_cli_protocol(&path, true).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["cliProtocol"], serde_json::Value::Bool(true));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_persist_dump_kiro_body_roundtrip() {
        let dir = temp_config_dir("dkb");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{"host":"127.0.0.1"}"#).unwrap();

        persist_dump_kiro_body(&path, true).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["dumpKiroBody"], serde_json::Value::Bool(true));
        assert_eq!(json["host"], "127.0.0.1");

        persist_dump_kiro_body(&path, false).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["dumpKiroBody"], serde_json::Value::Bool(false));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_persist_redact_fields_roundtrip() {
        let dir = temp_config_dir("redact");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{"host":"127.0.0.1"}"#).unwrap();

        persist_redact_field(&path, "redactSecrets", true).unwrap();
        persist_redact_field(&path, "redactPersonal", true).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["redactSecrets"], serde_json::Value::Bool(true));
        assert_eq!(json["redactPersonal"], serde_json::Value::Bool(true));
        assert_eq!(json["host"], "127.0.0.1");

        persist_redact_field(&path, "redactSecrets", false).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["redactSecrets"], serde_json::Value::Bool(false));
        assert_eq!(json["redactPersonal"], serde_json::Value::Bool(true));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_persist_show_session_credits_roundtrip() {
        let dir = temp_config_dir("ssc");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{"host":"127.0.0.1"}"#).unwrap();

        persist_show_session_credits(&path, true).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["showSessionCredits"], serde_json::Value::Bool(true));
        assert_eq!(json["host"], "127.0.0.1");

        persist_show_session_credits(&path, false).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["showSessionCredits"], serde_json::Value::Bool(false));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_persist_thinking_as_text_roundtrip() {
        let dir = temp_config_dir("tat");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{"host":"127.0.0.1"}"#).unwrap();

        persist_thinking_as_text(&path, true).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["thinkingAsText"], serde_json::Value::Bool(true));
        assert_eq!(json["host"], "127.0.0.1");

        persist_thinking_as_text(&path, false).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["thinkingAsText"], serde_json::Value::Bool(false));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_persist_thinking_collapse_roundtrip() {
        let dir = temp_config_dir("tcl");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{"host":"127.0.0.1","thinkingAsText":true}"#).unwrap();

        persist_thinking_collapse(&path, true).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["thinkingCollapse"], serde_json::Value::Bool(true));
        // 不得影响相邻字段
        assert_eq!(json["thinkingAsText"], serde_json::Value::Bool(true));
        assert_eq!(json["host"], "127.0.0.1");

        persist_thinking_collapse(&path, false).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["thinkingCollapse"], serde_json::Value::Bool(false));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_persist_debug_logs_roundtrip() {
        let dir = temp_config_dir("dbg");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{"host":"127.0.0.1"}"#).unwrap();

        persist_debug_logs(&path, true).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["debugLogs"], serde_json::Value::Bool(true));
        assert_eq!(json["host"], "127.0.0.1");

        persist_debug_logs(&path, false).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["debugLogs"], serde_json::Value::Bool(false));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_persist_replaces_tmp_file_atomically() {
        let dir = temp_config_dir("tmp");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{"a":1}"#).unwrap();

        persist_config_field(&path, |json| {
            json["a"] = serde_json::json!(2);
        })
        .unwrap();

        // 原子替换后临时文件应不存在，目标文件内容为新值
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["a"], serde_json::json!(2));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_validate_proxy_url() {
        assert!(validate_proxy_url("").is_ok());
        assert!(validate_proxy_url("http://127.0.0.1:10089").is_ok());
        assert!(validate_proxy_url("https://proxy.example.com").is_ok());
        assert!(validate_proxy_url("socks5://127.0.0.1:1080").is_ok());
        assert!(validate_proxy_url("ftp://x").is_err());
        assert!(validate_proxy_url("127.0.0.1:1080").is_err());
        // 非法端口 / 缺主机 / 空主机均应拒绝（前缀校验无法覆盖的形态）
        assert!(validate_proxy_url("http://proxy.example.com:abc").is_err());
        assert!(validate_proxy_url("http://").is_err());
        assert!(validate_proxy_url("socks5://:1080").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn test_persist_preserves_file_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = temp_config_dir("perm");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{"a":1}"#).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

        persist_config_field(&path, |json| {
            json["a"] = serde_json::json!(2);
        })
        .unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "替换后应保留原文件权限，不得因 umask 扩大");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_persist_runtime_config_roundtrip() {
        let dir = temp_config_dir("runtime");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(
            &path,
            r#"{"host":"127.0.0.1","port":5678,"proxyUrl":"http://127.0.0.1:10089"}"#,
        )
        .unwrap();

        // 修改 writeChunkingMaxLines + port
        persist_config_field(&path, |json| {
            json["writeChunkingMaxLines"] = serde_json::json!(16);
            json["port"] = serde_json::json!(9090);
        })
        .unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["writeChunkingMaxLines"], serde_json::json!(16));
        assert_eq!(json["port"], serde_json::json!(9090));
        // 未触及的 proxyUrl 保持不变
        assert_eq!(json["proxyUrl"], "http://127.0.0.1:10089");

        // 清除 proxyUrl（空串语义）
        persist_config_field(&path, |json| {
            if let Some(map) = json.as_object_mut() {
                map.remove("proxyUrl");
            }
        })
        .unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(json.get("proxyUrl").is_none());
        assert_eq!(json["port"], serde_json::json!(9090));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_remove_legacy_max_rpm_key_keeps_other_fields() {
        let dir = temp_config_dir("legacy-rpm");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{"maxRpmPerCredential":16,"port":9090}"#).unwrap();

        remove_legacy_max_rpm_key(&path).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(json.get("maxRpmPerCredential").is_none());
        assert_eq!(json["port"], serde_json::json!(9090));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn test_read_persisted_port_and_proxy_fallback_defaults() {
        let dir = temp_config_dir("runtime-fallback");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");

        // 字段缺失：port → 8080，proxyUrl → None
        std::fs::write(&path, r#"{"host":"127.0.0.1"}"#).unwrap();
        assert_eq!(read_persisted_port_and_proxy(Some(&path)), (8080, None));

        // port 为 0 视为未配置
        std::fs::write(&path, r#"{"port":0}"#).unwrap();
        assert_eq!(read_persisted_port_and_proxy(Some(&path)), (8080, None));

        // 字段齐全：原样返回
        std::fs::write(&path, r#"{"port":9090,"proxyUrl":"http://127.0.0.1:7890"}"#).unwrap();
        assert_eq!(
            read_persisted_port_and_proxy(Some(&path)),
            (9090, Some("http://127.0.0.1:7890".to_string()))
        );

        // JSON 损坏 / 文件不存在 / 未配置路径：均回退默认值
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(read_persisted_port_and_proxy(Some(&path)), (8080, None));
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(read_persisted_port_and_proxy(Some(&path)), (8080, None));
        assert_eq!(read_persisted_port_and_proxy(None), (8080, None));
    }
}
