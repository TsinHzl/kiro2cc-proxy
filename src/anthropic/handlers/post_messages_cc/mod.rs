// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! /cc/v1/messages 端点：在标准 /v1/messages 之上附加 300s 全局 deadline，超时强制终止上游并返回错误。

use crate::kiro::model::requests::kiro::KiroRequest;
use crate::token;
use axum::{
    Extension,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Json, Response},
};
use bytes::Bytes;
use std::time::Duration;

use super::bridge::build_bridge_context;
use crate::anthropic::converter::ConversionError;
use crate::anthropic::middleware::{ApiKeyContext, AppState};
use crate::anthropic::types::{ApiProtocol, ErrorResponse};

use super::error::parse_messages_request;
use super::helpers::{
    apply_explicit_session_header, extract_client_ip, extract_user_agent,
    is_suggestion_mode_request, log_small_request_fingerprint, override_thinking_from_model_name,
    resolve_thinking_enabled, suggestion_mode_response,
};
use super::nonstream::handle_non_stream_request;
use super::stream::{before_deadline, deadline_response, handle_stream_request};
use crate::anthropic::websearch;

/// /cc/v1/messages 流式响应全局 deadline（秒），防止上游挂起导致请求永不结束
const CC_STREAM_DEADLINE_SECS: u64 = 300;
/// prompt cache 模拟：读命中比例
const CC_CACHE_READ_RATIO: f64 = 0.85;
/// prompt cache 模拟：creation 创建比例
const CC_CACHE_CREATION_RATIO: f64 = 0.1;

/// POST /cc/v1/messages
///
/// Claude Code 兼容端点，与 /v1/messages 的区别在于：
/// - 流式响应带 300s 全局 deadline，防止上游挂起导致请求永不结束（/v1 无此限制）
///
/// 其余行为与 /v1/messages 完全一致：同为实时转发，`message_start` 先给估算
/// `input_tokens`，末尾 `message_delta` 给出终值。
pub async fn post_messages_cc(
    State(state): State<AppState>,
    identity: Option<Extension<ApiKeyContext>>,
    axum::extract::ConnectInfo(addr): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> Response {
    match crate::codex::route(&state, identity.as_deref(), &body, ApiProtocol::Anthropic) {
        Err(resp) => return *resp,
        Ok(Some(svc)) => {
            let caller =
                crate::codex::Caller::new(state, svc, identity.map(|e| e.0), &headers, &addr);
            return crate::codex::handlers::messages(caller, &headers, &body).await;
        }
        Ok(None) => {}
    }
    if identity.as_ref().is_some_and(|ext| ext.0.codex_only()) {
        return crate::anthropic::middleware::codex_only_key_rejection();
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(CC_STREAM_DEADLINE_SECS);
    let mut payload = match parse_messages_request(&body) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    apply_explicit_session_header(&mut payload, &headers);

    // 拦截 Claude Code 输入建议请求（Suggestion Mode）：不转发 Kiro，直接返回空响应。
    // forward_suggestion_mode=true 时放行（设置页可运行时热切换），正常转发上游。
    if !state
        .forward_suggestion_mode
        .load(std::sync::atomic::Ordering::Relaxed)
        && is_suggestion_mode_request(&payload)
    {
        tracing::info!(
            message_count = %payload.messages.len(),
            "拦截 Suggestion Mode 输入建议请求，返回空响应（不转发上游）"
        );
        return suggestion_mode_response(payload.stream, &payload.model);
    }

    tracing::info!(
        model = %payload.model,
        max_tokens = %payload.max_tokens,
        stream = %payload.stream,
        message_count = %payload.messages.len(),
        "Received POST /cc/v1/messages request"
    );
    // 补齐 RPM 记录（与 /v1/messages 口径一致，避免 /cc 流量从全局/per-key RPM 中遗漏）
    if let Some(rpm_tracker) = &state.rpm_tracker {
        let api_key_id = identity.as_ref().map(|ext| ext.0.id);
        rpm_tracker.record_request(api_key_id);
    }

    if let Err(e) = super::helpers::apply_preset(&mut payload.system, &mut payload.messages) {
        return e.into_response();
    }
    let redact_scope = match super::helpers::apply_redaction(&mut payload) {
        Ok(scope) => scope,
        Err(resp) => return *resp,
    };
    log_small_request_fingerprint(&payload, &headers);

    // 检查 KiroProvider 是否可用
    let provider = match &state.kiro_provider {
        Some(p) => p.clone(),
        None => {
            tracing::error!("KiroProvider 未配置");
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(ErrorResponse::new(
                    "service_unavailable",
                    "Kiro API provider not configured",
                )),
            )
                .into_response();
        }
    };

    // 检测模型名是否包含 "thinking" 后缀，若包含则覆写 thinking 配置
    override_thinking_from_model_name(&mut payload);
    tracing::info!(
        thinking_type = ?payload.thinking.as_ref().map(|t| t.thinking_type.as_str()),
        budget_tokens = ?payload.thinking.as_ref().map(|t| t.budget_tokens),
        "[thinking] 配置"
    );

    let bound_ids: Vec<u64> = identity
        .as_ref()
        .and_then(|ext| ext.0.bound_credential_ids.clone())
        .unwrap_or_default();

    // 检查是否为 WebSearch 请求
    if websearch::has_web_search_tool(&payload) && !websearch::wants_model_driven_search(&headers) {
        tracing::info!("检测到 WebSearch 工具，路由到 WebSearch 处理");

        // 估算输入 tokens
        let input_tokens = token::count_all_tokens(
            payload.model.clone(),
            payload.system.clone(),
            payload.messages.clone(),
            payload.tools.clone(),
        ) as i32;

        let search =
            websearch::handle_websearch_request(provider, &payload, input_tokens, &bound_ids);
        return before_deadline(Some(deadline), search)
            .await
            .unwrap_or_else(deadline_response);
    }

    // 转换请求
    let conversion_result = match super::helpers::convert_messages(&payload) {
        Ok(result) => result,
        Err(e) => {
            let (error_type, message) = match &e {
                ConversionError::UnsupportedModel(model) => {
                    ("invalid_request_error", format!("模型不支持: {}", model))
                }
                ConversionError::EmptyMessages => {
                    ("invalid_request_error", "消息列表为空".to_string())
                }
                ConversionError::MissingUserMessage
                | ConversionError::UnsupportedRole { .. }
                | ConversionError::InvalidSystemContent { .. } => {
                    ("invalid_request_error", e.to_string())
                }
            };
            tracing::warn!("请求转换失败: {}", e);
            return (
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse::new(error_type, message)),
            )
                .into_response();
        }
    };

    // 是否为 Claude Code /compact 压缩请求（决定上游超时：普通 180s / 压缩 1000s）
    let is_compact_request = conversion_result.is_compact_request;
    // 客户端是否请求了 thinking adaptive（与账号级开关在 provider 侧共同决定注入）
    let thinking_adaptive_requested = conversion_result.thinking_adaptive_requested;
    let prefix_cached = conversion_result.prefix_cached;

    // web_search server tool 桥接上下文（D5/D7：未携带时为 None，零行为变化）
    // 必须在 KiroRequest 构建（conversation_state 被 move）前构造
    let bridge_ctx = build_bridge_context(
        &conversion_result,
        state.profile_arn.clone(),
        bound_ids.clone(),
    );

    // 会话 conversationId（cache-miss 诊断用）；须在 conversation_state move 前取出
    let conversation_id = Some(conversion_result.conversation_state.conversation_id.clone());

    // 构建 Kiro 请求
    let kiro_request = KiroRequest {
        conversation_state: conversion_result.conversation_state,
        profile_arn: state.profile_arn.clone(),
        additional_model_request_fields: conversion_result.additional_model_request_fields,
    };

    let request_body = match serde_json::to_string(&kiro_request) {
        Ok(body) => body,
        Err(e) => {
            tracing::error!("序列化请求失败: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse::new(
                    "internal_error",
                    format!("序列化请求失败: {}", e),
                )),
            )
                .into_response();
        }
    };

    // 请求体可能包含 API Key 与敏感上下文，禁止整包入日志（cr-result C4）

    // 构造 fingerprint profile（cc 端点同样接入指纹追踪）
    // 断点缓存记账：按原始 body 的 cache_control 断点 plan（类型化 payload 已丢弃 cache_control）
    // 缓存按 API Key 隔离（无 Key 上下文时归入同一匿名域）；模型取映射后的 Kiro ID，
    // 同一模型的不同写法（claude-opus-4-6 / claude-opus-4.6）共享缓存
    let cache_accounting = match state.breakpoint_cache.as_ref() {
        Some(cache) => {
            let tenant = identity
                .as_ref()
                .map_or_else(|| "anon".to_string(), |ext| format!("key:{}", ext.0.id));
            let kiro_model = crate::anthropic::converter::map_model(&payload.model)
                .unwrap_or_else(|| payload.model.clone());
            let plan = crate::cache::breakpoint::CacheAccounting::from_request(
                cache,
                body.clone(),
                tenant,
                kiro_model,
                crate::model::system_prompts::active(),
            );
            match before_deadline(payload.stream.then_some(deadline), plan).await {
                Some(accounting) => accounting,
                None => return deadline_response(),
            }
        }
        None => None,
    };

    let fp_tracker = state.fingerprint_tracker.clone();
    // 流式请求完全不消费 fp_profile，避免每请求在异步线程白算一遍全量 BPE + SHA-256
    let fp_profile = if !payload.stream && fp_tracker.as_ref().is_some_and(|t| t.is_enabled()) {
        Some(
            crate::cache::fingerprint::FingerprintTracker::build_profile_with_tools(
                payload.system.as_deref(),
                &payload.messages,
                payload.tools.as_deref(),
            ),
        )
    } else {
        None
    };

    // 估算"缓存前缀" token 数（与 post_messages 共用同一实现，口径与门控见 helpers::estimate_prefix_tokens）
    let (raw_prefix_tokens, prefix_estimated_tokens) =
        super::helpers::estimate_prefix_tokens(&payload, prefix_cached);

    // 估算输入 tokens（复用上方已计算的 prefix_estimated_tokens，避免重复编码历史消息）
    // 先取出 thinking_enabled 判断所需字段，避免 payload.tools 等被移动后无法整体借用
    let thinking_enabled = resolve_thinking_enabled(&payload.model, &payload.thinking);
    // 结构化输出请求（json_schema）：非流式路径据此校验 JSON，credits 汇总行也不能追加
    let json_schema_requested = payload
        .output_config
        .as_ref()
        .and_then(|c| c.format.as_ref())
        .map(|f| f.format_type == "json_schema")
        .unwrap_or(false);
    // credits 汇总行：须在 payload.messages / payload.tools 被 count_all_tokens 消费前判定
    let credits_footer = crate::anthropic::stream::credits_footer_request(
        &headers,
        &payload.messages,
        payload.tools.as_ref().is_some_and(|t| !t.is_empty()),
        json_schema_requested,
    );
    let input_tokens = token::count_all_tokens_with_prefix(
        payload.model.clone(),
        payload.system,
        payload.messages,
        payload.tools,
        raw_prefix_tokens,
    ) as i32;

    // 提取用量追踪信息
    let api_key_id = identity.map(|ext| ext.0.id);
    let usage_tracker = state.usage_tracker.clone();
    let client_ip = extract_client_ip(&headers, Some(&addr));
    let user_agent = extract_user_agent(&headers);

    // 计算 prompt cache 模拟 usage
    let prompt_cache_usage = crate::cache::PromptCacheUsage::from_ratio_config(
        input_tokens,
        crate::cache::CacheSimulationRatioConfig::fixed(CC_CACHE_READ_RATIO),
        CC_CACHE_CREATION_RATIO,
    );

    // effort 级别（output_config 整体存在时取 effort 字符串，否则 None）
    let effort = payload.output_config.as_ref().map(|c| c.effort.clone());

    // 思考文本化仅对 Claude Code 客户端生效
    let thinking_as_text = crate::anthropic::stream::thinking_as_text_enabled()
        .then(|| crate::anthropic::stream::thinking_text_style(&headers))
        .flatten();

    if payload.stream {
        handle_stream_request(
            provider,
            &request_body,
            &payload.model,
            input_tokens,
            prefix_estimated_tokens,
            thinking_enabled,
            usage_tracker.clone(),
            api_key_id,
            prompt_cache_usage,
            bound_ids,
            client_ip,
            Some(deadline),
            is_compact_request,
            thinking_adaptive_requested,
            bridge_ctx,
            effort,
            thinking_as_text,
            user_agent,
            cache_accounting,
            conversation_id,
            credits_footer,
            ApiProtocol::Anthropic,
            redact_scope,
        )
        .await
    } else {
        // 非流式响应（复用现有逻辑，已经使用正确的 input_tokens）
        handle_non_stream_request(
            provider,
            &request_body,
            &payload.model,
            input_tokens,
            prefix_estimated_tokens,
            usage_tracker,
            api_key_id,
            prompt_cache_usage,
            bound_ids,
            client_ip,
            json_schema_requested,
            fp_tracker,
            fp_profile,
            is_compact_request,
            thinking_adaptive_requested,
            bridge_ctx,
            effort,
            thinking_enabled,
            user_agent,
            cache_accounting,
            conversation_id,
            ApiProtocol::Anthropic,
            redact_scope,
        )
        .await
    }
}
