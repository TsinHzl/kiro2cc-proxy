// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 非流式响应构建：将 Kiro 事件聚合为完整 Anthropic message 响应（含 thinking 块 flush），用于非流式请求。

use crate::anthropic::types::ErrorResponse;

use crate::kiro::model::events::{Event, ReasoningContentEvent};
use crate::kiro::model::requests::conversation::ConversationState;
use crate::kiro::parser::decoder::EventStreamDecoder;
use crate::kiro::parser::error::ParseError;
use crate::token;
use axum::{
    http::StatusCode,
    response::{IntoResponse, Json, Response},
};
use serde_json::json;
use std::collections::{HashMap, HashSet, VecDeque};
use uuid::Uuid;

use super::super::websearch;
use super::bridge::{BridgeContext, PendingSearch, parse_bridge_query};
use super::bridge::{
    build_continuation_request, build_search_tool_result, build_web_search_result_block,
    flush_unpaired_search_blocks,
};
use super::error::map_provider_error_with_context;
use super::helpers::strip_json_fences;

/// 组装非流式响应的 content 数组
///
/// 块顺序与流式路径一致：thinking → text → tool_use。
///
/// 返回 `(content, thinking_only)`。`thinking_only` 为 true 表示整段响应只有
/// thinking、既无可见文本也无工具调用 —— 此时补一个占位空格 text 块，避免客户端
/// 把 content 判定为空响应而卡住（流式路径在 `generate_final_events` 里有等价
/// 兜底）。调用方需据此把 `stop_reason` 调整为 `max_tokens`。
pub(crate) fn build_non_stream_content(
    thinking_content: &str,
    text_content: &str,
    tool_uses: Vec<serde_json::Value>,
) -> (Vec<serde_json::Value>, bool) {
    let thinking_only =
        !thinking_content.is_empty() && text_content.is_empty() && tool_uses.is_empty();

    let mut content: Vec<serde_json::Value> = Vec::new();

    // 旧文本标签路径没有真实签名，保留原有兼容实现。
    if !thinking_content.is_empty() {
        content.push(json!({
            "type": "thinking",
            "thinking": thinking_content,
            "signature": super::super::stream::generate_fake_signature()
        }));
    }

    let visible = if thinking_only { " " } else { text_content };
    if !visible.is_empty() {
        content.push(json!({
            "type": "text",
            "text": visible
        }));
    }

    content.extend(tool_uses);
    (content, thinking_only)
}

/// 剔除响应内容中的 thinking 块（账号关闭 thinking 时调用，须在构建内容之后）
fn drop_thinking_blocks(content: &mut Vec<serde_json::Value>) {
    content.retain(|b| b["type"] != "thinking");
}

/// 统计传入内容中的 thinking 块 token（BPE 口径）。
/// 计费统计传入剔除前内容；落库观测统计传入剔除后内容。
/// 无 thinking 块或仅有 0 token 空块
/// （signature-only）时返回 None（未产生有效思考，与流式落库语义一致）。
fn count_thinking_tokens(content: &[serde_json::Value]) -> Option<i32> {
    let mut total = 0i32;
    for block in content {
        if block["type"] == "thinking"
            && let Some(text) = block["thinking"].as_str()
        {
            total += token::count_tokens(text) as i32;
        }
    }
    // 与流式 `(tokens > 0).then_some(tokens)` 对齐：signature-only 空块（0 token）落 None
    (total > 0).then_some(total)
}

/// 分离客户端输出、计费输出与存留 thinking 观测值。
fn finalize_non_stream_output_usage(
    mut content: Vec<serde_json::Value>,
    thinking_suppressed: bool,
    intercepted_input: &str,
    include_thinking: bool,
) -> (Vec<serde_json::Value>, i32, i32, Option<i32>) {
    let billed_thinking_tokens = count_thinking_tokens(&content).unwrap_or(0);
    if thinking_suppressed {
        drop_thinking_blocks(&mut content);
    }
    let thinking_token_count = count_thinking_tokens(&content);
    // BPE 真值，与流式 output_full_text 同口径；空串计 0
    let intercepted_output_tokens = token::count_tokens(intercepted_input) as i32;
    let visible_output_tokens = token::estimate_output_tokens(&content) + intercepted_output_tokens;
    let billed_output_tokens = visible_output_tokens + billed_thinking_tokens;
    let output_tokens = if include_thinking {
        visible_output_tokens + thinking_token_count.unwrap_or(0)
    } else {
        visible_output_tokens
    };
    (
        content,
        output_tokens,
        billed_output_tokens,
        thinking_token_count,
    )
}

fn flush_native_reasoning(
    pending: &mut ReasoningContentEvent,
    blocks: &mut Vec<serde_json::Value>,
) {
    if pending.text.is_empty() && pending.signature.is_empty() {
        return;
    }
    let reasoning = std::mem::take(pending);
    blocks.push(json!({
        "type": "thinking",
        "thinking": reasoning.text,
        "signature": reasoning.signature
    }));
}

fn collect_native_reasoning(
    event: &Event,
    pending: &mut ReasoningContentEvent,
    blocks: &mut Vec<serde_json::Value>,
) {
    match event {
        Event::ReasoningContent(reasoning) => {
            pending.text.push_str(&reasoning.text);
            pending.signature.push_str(&reasoning.signature);
        }
        Event::AssistantResponse(response) if !response.content.is_empty() => {
            flush_native_reasoning(pending, blocks);
        }
        Event::ToolUse(_) => flush_native_reasoning(pending, blocks),
        _ => {}
    }
}

fn split_non_stream_thinking(text_content: &str, has_native_thinking: bool) -> (String, String) {
    if has_native_thinking {
        (String::new(), text_content.to_string())
    } else {
        super::super::stream::split_thinking_and_visible(text_content)
    }
}

fn build_non_stream_content_with_native(
    mut native_blocks: Vec<serde_json::Value>,
    thinking_content: &str,
    text_content: &str,
    tool_uses: Vec<serde_json::Value>,
) -> (Vec<serde_json::Value>, bool) {
    let native_only = !native_blocks.is_empty() && text_content.is_empty() && tool_uses.is_empty();
    let (mut content, thinking_only) =
        build_non_stream_content(thinking_content, text_content, tool_uses);
    if native_only && content.is_empty() {
        content.push(json!({"type": "text", "text": " "}));
    }
    native_blocks.append(&mut content);
    (native_blocks, thinking_only || native_only)
}

/// 非流式桥接的单步状态转移（D4 非流式段）
///
/// 与流式 `bridge_handle_event` 的语义对齐，返回 `(intercepted, completed)`：
/// - `intercepted = true`：该 toolUse 被桥接截获，调用方不得再按普通 tool_use 处理
///   （不置 has_tool_use、不 push tool_uses，避免 stop_reason 误覆盖）
/// - `completed = Some(PendingSearch)`：本次 toolUse.stop 使截获完成，query 已解析，
///   调用方在事件循环读取完毕后统一执行 MCP → 续请求
///
/// `rounds_used >= max_rounds`（轮次耗尽）或 `max_rounds == 0`（非桥接请求）时
/// 不截获，web_search toolUse 按普通路径透传（D8）。
pub(crate) fn non_stream_bridge_step(
    collecting: &mut Option<(String, String)>,
    rounds_used: usize,
    max_rounds: usize,
    tu: &crate::kiro::model::events::ToolUseEvent,
) -> (bool, Option<PendingSearch>) {
    // 已在聚合中：继续累积（无论是否 web_search 名称，按 tool_use_id 归属判定）
    if let Some((id, buffer)) = collecting.as_mut() {
        if tu.tool_use_id == *id {
            buffer.push_str(&tu.input);
            if tu.stop {
                let (id, buf) = collecting.take().expect("collecting 已判定存在");
                let query = parse_bridge_query(&buf);
                return (
                    true,
                    Some(PendingSearch {
                        tool_use_id: id,
                        query,
                    }),
                );
            }
            return (true, None);
        }
        // 其他工具的事件不干扰当前聚合
        return (false, None);
    }

    // 新的 web_search toolUse 且轮次未达上限 → 开始截获
    if tu.name == "web_search" && rounds_used < max_rounds {
        if tu.stop {
            // 单事件完整调用，直接完成截获
            let query = parse_bridge_query(&tu.input);
            return (
                true,
                Some(PendingSearch {
                    tool_use_id: tu.tool_use_id.clone(),
                    query,
                }),
            );
        }
        *collecting = Some((tu.tool_use_id.clone(), tu.input.clone()));
        return (true, None);
    }

    (false, None)
}

/// 解析拼接完成的工具参数；空串视为无参数，非法 JSON 返回错误
fn parse_tool_input(buffer: &str) -> Result<serde_json::Value, serde_json::Error> {
    if buffer.is_empty() {
        return Ok(serde_json::json!({}));
    }
    serde_json::from_str(buffer)
}

/// 一轮中的所有工具和帧均已闭合后，调用方才可派发下一轮搜索或提交记账。
fn collect_non_stream_round(
    mut decoder: EventStreamDecoder,
    body: &[u8],
    mut guard: Option<&mut crate::model::usage::RequestGuard>,
    mut on_event: impl FnMut(&Event, &mut HashMap<String, String>),
) -> Result<(), (StatusCode, Json<ErrorResponse>)> {
    let mut fail = |reason: String| {
        tracing::warn!(%reason, "上游 EventStream 请求失败");
        if let Some(guard) = guard.as_deref_mut() {
            guard.fail(&reason);
        }
        (
            StatusCode::BAD_GATEWAY,
            Json(ErrorResponse::new(
                "api_error",
                "Upstream response interrupted. Please retry your request.",
            )),
        )
    };
    // 普通工具的待拼接 JSON 直接保存在未闭合集合中。桥接自行聚合，只在此登记 ID。
    let mut open_tools = HashMap::new();
    let mut closed_tools = HashSet::new();
    for result in decoder.decode_chunk(body) {
        let event = match result.and_then(Event::from_frame) {
            Ok(event) => event,
            Err(e @ (ParseError::TooManyErrors { .. } | ParseError::BufferOverflow { .. })) => {
                return Err(fail(format!("Upstream EventStream decoder failed: {e}")));
            }
            Err(e) => {
                tracing::warn!("解码事件失败: {}", e);
                continue;
            }
        };
        if let Some(message) = event.failure_message() {
            return Err(fail(message));
        }
        if let Event::ToolUse(tool) = &event
            && closed_tools.contains(&tool.tool_use_id)
        {
            continue;
        }
        on_event(&event, &mut open_tools);
        if let Event::ToolUse(tool) = event {
            if tool.stop {
                open_tools.remove(&tool.tool_use_id);
                closed_tools.insert(tool.tool_use_id);
            } else {
                open_tools.entry(tool.tool_use_id).or_default();
            }
        }
    }
    decoder
        .finish_eof()
        .map_err(|e| fail(format!("Upstream EventStream EOF: {e}")))?;
    if !open_tools.is_empty() {
        return Err(fail(
            "Upstream response ended with unfinished tools".to_string(),
        ));
    }
    Ok(())
}

/// 处理非流式请求
#[allow(clippy::too_many_arguments)]
pub(crate) async fn handle_non_stream_request(
    provider: std::sync::Arc<crate::kiro::provider::KiroProvider>,
    request_body: &str,
    model: &str,
    input_tokens: i32,
    prefix_estimated_tokens: i32,
    usage_tracker: Option<std::sync::Arc<crate::model::usage::UsageTracker>>,
    api_key_id: Option<u32>,
    prompt_cache_usage: crate::cache::PromptCacheUsage,
    bound_ids: Vec<u64>,
    client_ip: Option<String>,
    json_schema_requested: bool,
    fp_tracker: Option<std::sync::Arc<crate::cache::fingerprint::FingerprintTracker>>,
    fp_profile: Option<Vec<crate::cache::fingerprint::ContentSegment>>,
    // 是否为 Claude Code /compact 压缩请求（决定上游超时：普通 180s / 压缩 1000s）
    is_compact_request: bool,
    // 客户端是否请求了 thinking adaptive（与账号级开关在 provider 侧共同决定注入）
    thinking_adaptive_requested: bool,
    // web_search server tool 桥接上下文（None = 非桥接请求，零行为变化）
    bridge_ctx: Option<BridgeContext>,
    // 请求的 effort 级别（output_config 存在时取值，否则 None），随 usage 记录入库
    effort: Option<String>,
    // 客户端侧 thinking 请求状态（resolve_thinking_enabled 的结果，与流式分支同源）；
    // 与账号开关在下方合成最终裁决，供 effort 入库口径与流式路径保持一致
    thinking_client_enabled: bool,
    // 客户端 User-Agent（随 usage 记录入库）
    user_agent: Option<String>,
    // 断点缓存记账（promptCacheAccounting 开启时为 Some）
    cache_accounting: Option<crate::cache::breakpoint::CacheAccounting>,
    // 会话 conversationId（cache-miss 诊断按会话计算结算间隔与凭据变化）
    conversation_id: Option<String>,
    // 客户端入口协议（Anthropic / OpenAI），仅随用量记录入库
    protocol: crate::anthropic::types::ApiProtocol,
    // 请求入口脱敏时的 Scope 快照（决定响应还原是否执行；关闭时为零）
    redact_scope: crate::redact::Scope,
) -> Response {
    // 总耗时起点：进入 handler 即计时（到 record 落库前，口径见 proposal）
    let request_started_at = std::time::Instant::now();
    let scale = crate::model::client_token_scale::ClientTokenScale::current();

    // 结果守卫：非流式请求的 handler future 在客户端断开时会被直接丢弃，
    // 守卫在 Drop 中记为客户端取消；已知失败显式 fail，成功落库后 settle
    let mut request_guard = crate::model::usage::RequestGuard::new(
        usage_tracker.as_ref(),
        api_key_id,
        model,
        false,
        request_started_at,
        client_ip.clone(),
        user_agent.clone(),
    );
    // 入口协议在请求入口即可确定（guard 覆盖失败 / 客户端取消的落库路径）
    if let Some(guard) = request_guard.as_mut() {
        guard.set_protocol(protocol.as_str());
    }

    // 调用 Kiro API（支持多账号故障转移），同时带回选中账号瞬间的 identity_version
    let (response, credential_id, credential_identity_version) = match provider
        .call_api(
            request_body,
            is_compact_request,
            thinking_adaptive_requested,
            &bound_ids,
        )
        .await
    {
        Ok(resp) => resp,
        Err(e) => {
            if let Some(guard) = request_guard.as_mut() {
                guard.fail(&e.to_string());
            }
            return map_provider_error_with_context(e, model, input_tokens);
        }
    };

    // 账号级 thinking 开关关闭 = 禁止思考：上游若仍返回推理内容，响应侧丢弃
    // （开启时非流式本就无条件输出推理块，无需额外处理）
    let thinking_suppressed =
        provider.token_manager().thinking_adaptive_of(credential_id) == Some(false);
    // 与流式路径同口径：账号开关 + 客户端请求 + 模型支持度合成最终裁决
    let thinking_enabled = super::helpers::effective_thinking_enabled(
        &provider,
        credential_id,
        model,
        thinking_client_enabled,
    );

    // effort 入库口径与 thinking 裁决联动（口径说明见 resolve_recorded_effort 文档）
    let effort = super::helpers::resolve_recorded_effort(thinking_enabled, effort);
    if let Some(guard) = request_guard.as_mut() {
        guard.set_credential_id(credential_id);
        guard.set_effort(effort.clone());
    }

    // 读取响应体
    let body_bytes = match response.bytes().await {
        Ok(bytes) => bytes,
        Err(e) => {
            tracing::error!("读取响应体失败: {}", e);
            if let Some(guard) = request_guard.as_mut() {
                guard.fail(&format!("Failed to read upstream response body: {e}"));
            }
            return (
                StatusCode::BAD_GATEWAY,
                Json(ErrorResponse::new(
                    "api_error",
                    format!("读取响应失败: {}", e),
                )),
            )
                .into_response();
        }
    };

    // ---- 事件收集状态（首次请求与每轮续请求共用）----
    let mut text_content = String::new();
    let mut native_reasoning = ReasoningContentEvent::default();
    let mut native_thinking_blocks = Vec::new();
    let mut tool_uses: Vec<serde_json::Value> = Vec::new();
    let mut stop_reason = "end_turn".to_string();
    let mut metering_cache_read_tokens: Option<i32> = None;
    let mut metering_cache_creation_tokens: Option<i32> = None;
    let mut round_metering_usage: Option<f64> = None;
    let mut metering_usage: Option<f64> = None;
    // 每轮续请求可能故障转移到不同账号，直接沿用 provider 选号瞬间捕获的 (credential_id, identity_version)，
    // 防止在途更换同 ID 凭据后把旧响应扣给新身份
    let mut current_round_credential_id = credential_id;
    let mut current_round_identity_version = Some(credential_identity_version);

    // ---- web_search 非流式桥接状态（D4 非流式段 / D5）----
    // 多轮上限 min(max_uses, 5)（D8）；bridge_ctx 为 None 时 max_rounds = 0，
    // 截获分支短路，非桥接请求零行为变化
    let max_rounds = bridge_ctx
        .as_ref()
        .map(|ctx| ctx.max_uses.unwrap_or(5).clamp(0, 5) as usize)
        .unwrap_or(0);
    let mut rounds_used: usize = 0;
    let mut has_continuation = false;
    // 已截获完成、待执行的搜索队列（每轮事件读取完毕后按截获顺序逐个执行
    // MCP → 续请求；Collecting 期间上游连发多次 web_search 时不丢失）
    let mut pending_search: VecDeque<PendingSearch> = VecDeque::new();
    // 正在聚合 input 分片的 web_search toolUse（(tool_use_id, buffer)）
    let mut collecting: Option<(String, String)> = None;
    // 多轮桥接的演进基底（D3：每轮续请求基于上一轮续请求所用状态演进）
    let mut evolution_base: Option<ConversationState> = None;
    // 客户端可见性块（D5 非流式顺序：server_tool_use → web_search_tool_result
    // 逐轮交错，前置于 thinking/text/tool_use，无裸 tool_use 块）
    let mut visibility_blocks: Vec<serde_json::Value> = Vec::new();
    // 截获的 web_search input 全文累计（S2 计费口径对齐流式 bridge_handle_event：
    // 上游已生成分片即已计费；每轮所有 intercepted 事件的 input 均属截获调用）
    let mut intercepted_input_text = String::new();

    let mut body_bytes = body_bytes;
    let mut invalid_tool_input = false;
    'rounds: loop {
        // 解析事件流（首次请求与每轮续请求共用同一套收集逻辑）
        let round_result = collect_non_stream_round(
            EventStreamDecoder::new(),
            &body_bytes,
            request_guard.as_mut(),
            |event, tool_json_buffers| {
                collect_native_reasoning(event, &mut native_reasoning, &mut native_thinking_blocks);
                match event {
                    Event::AssistantResponse(resp) => {
                        text_content.push_str(&resp.content);
                    }
                    Event::ToolUse(tool_use) => {
                        // 桥接截获（D4 非流式段）：轮次未达上限的
                        // web_search toolUse 聚合分片，不解析为普通
                        // tool_use 块（不置 has_tool_use，避免
                        // stop_reason 误覆盖）；轮次耗尽按普通路径透传
                        let (intercepted, completed) = non_stream_bridge_step(
                            &mut collecting,
                            rounds_used,
                            max_rounds,
                            tool_use,
                        );
                        if intercepted {
                            // 计费口径（S2，对齐流式 bridge_handle_event 与
                            // process_tool_use）：截获调用的全部分片 input
                            // 无条件计入——上游已生成即已计费
                            intercepted_input_text.push_str(&tool_use.input);
                            if let Some(pending) = completed {
                                visibility_blocks.push(json!({
                                    "type": "server_tool_use",
                                    "id": pending.tool_use_id.clone(),
                                    "name": "web_search",
                                    "input": { "query": pending.query.clone() }
                                }));
                                pending_search.push_back(pending);
                                rounds_used += 1;
                            }
                            return;
                        }

                        // 累积工具的 JSON 输入
                        let buffer = tool_json_buffers
                            .entry(tool_use.tool_use_id.clone())
                            .or_default();
                        buffer.push_str(&tool_use.input);

                        // 如果是完整的工具调用，添加到列表
                        if tool_use.stop {
                            let input = match parse_tool_input(buffer) {
                                Ok(input) => input,
                                Err(e) => {
                                    tracing::warn!(
                                        "工具输入 JSON 解析失败: {}, tool_use_id: {}",
                                        e,
                                        tool_use.tool_use_id
                                    );
                                    invalid_tool_input = true;
                                    return;
                                }
                            };

                            tool_uses.push(json!({
                                "type": "tool_use",
                                "id": tool_use.tool_use_id,
                                "name": crate::anthropic::converter::restore_tool_name(&tool_use.name),
                                "input": input
                            }));
                        }
                    }
                    Event::ContextUsage(context_usage) => {
                        // contextUsage 本地化：弃用 percentage × window 反算，
                        // 仅保留 100% 触发 stop_reason 兜底
                        if context_usage.context_usage_percentage >= 100.0 {
                            stop_reason = "model_context_window_exceeded".to_string();
                        }
                        tracing::debug!(
                            "[deprecated] contextUsageEvent: {:.2}% (仅记录, 不参与 input_tokens 反算)",
                            context_usage.context_usage_percentage,
                        );
                    }
                    Event::Metering(metering) => {
                        metering_cache_read_tokens = metering.cache_read_input_tokens;
                        metering_cache_creation_tokens = metering.cache_creation_input_tokens;
                        round_metering_usage = Some(metering.usage);
                    }
                    // 输出触达上游长度上限：不是失败，按 max_tokens 收尾（failure_message 已放行）
                    event if event.is_length_limit() => {
                        stop_reason = "max_tokens".to_string();
                    }
                    _ => {}
                }
            },
        );

        flush_native_reasoning(&mut native_reasoning, &mut native_thinking_blocks);

        // 结算本轮次实际账号的 credits（在发起续请求之前提交，避免本轮触线账号继续承接续轮）
        if let Some(rc) = round_metering_usage.take() {
            metering_usage = Some(metering_usage.unwrap_or(0.0) + rc);
            provider.token_manager().record_credits_used_for_identity(
                current_round_credential_id,
                current_round_identity_version,
                rc,
            );
        }

        if let Err(error) = round_result {
            return error.into_response();
        }

        if invalid_tool_input {
            let message = "Upstream returned invalid tool input. Please retry.";
            if let Some(guard) = request_guard.as_mut() {
                guard.fail(message);
            }
            return (
                StatusCode::BAD_GATEWAY,
                Json(ErrorResponse::new("api_error", message)),
            )
                .into_response();
        }

        // 事件读取完毕：无待执行搜索 → 全部轮次结束，退出收集循环
        // （thinking 剥离与 JSON 组装在循环后统一进行，见下方）
        let Some(pending) = pending_search.pop_front() else {
            break 'rounds;
        };
        let Some(ctx) = bridge_ctx.as_ref() else {
            break 'rounds;
        };

        // 1. MCP 真实搜索（失败降级 error ToolResult，仍发续请求让模型解读）
        let (_mcp_tool_use_id, mcp_request) = websearch::create_mcp_request(&pending.query);
        let search_results =
            match websearch::call_mcp_api(&provider, &mcp_request, &ctx.bound_ids).await {
                Ok(resp) => websearch::parse_search_results(&resp),
                Err(e) => {
                    tracing::warn!(
                        tool_use_id = %pending.tool_use_id,
                        "web_search MCP 调用失败，降级为 error ToolResult: {}",
                        e
                    );
                    None
                }
            };
        // web_search_tool_result 可见性块（MCP 完成后携带真实结果；失败为空数组）
        visibility_blocks.push(build_web_search_result_block(
            &pending.tool_use_id,
            &search_results,
        ));

        // 2. 构建续请求（D3：conversationId/agentContinuationId 不变，history 追加
        //    本轮 toolUse 配对消息，current_message 只承载本轮 tool_results）
        let tool_result =
            build_search_tool_result(&pending.tool_use_id, &pending.query, &search_results);
        let kiro_request =
            build_continuation_request(ctx, evolution_base.take(), &pending, vec![tool_result]);
        let request_body = match serde_json::to_string(&kiro_request) {
            Ok(body) => body,
            Err(e) => {
                // 降级：放弃续请求，保留首轮已收集内容走正常组装路径
                // （与流式 Failed 分支语义对齐——结果块已入 visibility_blocks）
                tracing::error!("web_search 续请求序列化失败，降级返回已收集内容: {}", e);
                // 不写回 evolution_base：break 后直接退出 'rounds 循环，
                // 该变量不再被读取，写回无实际效果
                flush_unpaired_search_blocks(&mut pending_search, &mut visibility_blocks);
                break 'rounds;
            }
        };

        // 3. 续请求：响应体继续进入同一收集循环（多轮在同一 loop 内演进）
        match provider
            .call_api(
                &request_body,
                ctx.is_compact_request,
                ctx.thinking_adaptive_requested,
                &ctx.bound_ids,
            )
            .await
        {
            Ok((resp, next_credential_id, next_identity_version)) => {
                current_round_credential_id = next_credential_id;
                current_round_identity_version = Some(next_identity_version);
                body_bytes = match resp.bytes().await {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        // 降级：续请求响应读取失败，保留已收集内容正常收尾
                        tracing::error!(
                            "读取 web_search 续请求响应体失败，降级返回已收集内容: {}",
                            e
                        );
                        // 不写回 evolution_base：break 后直接退出 'rounds 循环
                        flush_unpaired_search_blocks(&mut pending_search, &mut visibility_blocks);
                        break 'rounds;
                    }
                };
                // 演进基底更新为本轮续请求所用状态（下一轮基于它演进）
                has_continuation = true;
                evolution_base = Some(kiro_request.conversation_state);
            }
            Err(e) => {
                // 降级：续请求发起失败，保留首轮已收集内容走正常组装路径
                // （与流式 Failed 分支语义对齐，不再丢弃已有响应）
                tracing::error!("web_search 续请求发起失败，降级返回已收集内容: {}", e);
                // 不写回 evolution_base：break 后直接退出 'rounds 循环
                flush_unpaired_search_blocks(&mut pending_search, &mut visibility_blocks);
                break 'rounds;
            }
        }
    }

    // 确定 stop_reason：tool_use 优先级最高，存在工具调用时无条件覆盖
    // max_tokens / model_context_window_exceeded（这些是下一轮才该报告的状态，
    // 不能盖掉本轮的 tool_use，否则客户端只渲染工具块而不执行）。
    let has_tool_use = !tool_uses.is_empty();
    if has_tool_use {
        stop_reason = "tool_use".to_string();
    }

    // 原生推理已独立收集，正文标签保持原样；仅旧协议需要从正文提取思考。
    let (thinking_content, visible_text) =
        split_non_stream_thinking(&text_content, !native_thinking_blocks.is_empty());
    text_content = visible_text;

    // 响应前缀防护：剔除模型偶发回声用户 `<system-reminder>` 块的情况，并显式 flush 未闭合短前缀
    {
        let mut guard = crate::anthropic::stream::ResponseEchoGuard::new();
        let mut filtered = guard.filter(&text_content);
        let flushed = guard.flush();
        if !flushed.is_empty() {
            filtered.push_str(&flushed);
        }
        text_content = filtered;
    }

    // JSON schema 结构化输出：去除模型可能添加的 Markdown 代码围栏
    if json_schema_requested && !text_content.is_empty() {
        text_content = strip_json_fences(text_content);
    }

    // 构建响应内容
    let (content, thinking_only) = build_non_stream_content_with_native(
        native_thinking_blocks,
        &thinking_content,
        &text_content,
        tool_uses,
    );

    // 构建后再过滤，保留纯推理响应占位；可见性元数据不计入模型输出。
    let (mut content, output_tokens, billed_output_tokens, thinking_token_count) =
        finalize_non_stream_output_usage(
            content,
            thinking_suppressed,
            &intercepted_input_text,
            super::super::stream::output_tokens_include_thinking(),
        );

    // web_search 桥接可见性块前置于 thinking/text/tool_use（D5 非流式顺序：
    // server_tool_use → web_search_tool_result 逐轮交错在前，无裸 tool_use 块）
    if !visibility_blocks.is_empty() {
        let mut with_visibility = visibility_blocks;
        with_visibility.append(&mut content);
        content = with_visibility;
    }
    crate::redact::restore_content(&mut content, redact_scope);

    // 退化响应（只有 thinking）与流式路径对齐报 max_tokens；但绝不覆盖 tool_use ——
    // 那会让客户端只渲染工具块而不执行。
    if thinking_only && !has_tool_use {
        stop_reason = "max_tokens".to_string();
    }

    // contextUsage 本地化后 input_tokens 来源优先级：metering 真值 → 本地 count_all_tokens 估算
    let raw_final_input_tokens = input_tokens;
    let final_input_tokens =
        super::super::stream::cap_input_tokens_pub(raw_final_input_tokens, input_tokens, model);

    tracing::info!(
        "[input_tokens] 本地化: estimated={} final={}",
        input_tokens,
        final_input_tokens
    );

    // 四层降级链：metering 真值 → prefix 估算 → 指纹追踪 → 比例模拟
    let sim_usage = prompt_cache_usage.scale_to(final_input_tokens);
    let metering_pair = match (metering_cache_read_tokens, metering_cache_creation_tokens) {
        (Some(read), Some(creation)) => Some((read, creation)),
        _ => None,
    };
    // 显式注入：handler 始终算出了 prefix_estimated_tokens（可能为 0），
    // 结合 metering_usage 反推校准后以 Some 传入 select_final_usage 选用 prefix 分支
    let prefix_estimated = Some(crate::model::usage::refine_prefix_cache_read(
        model,
        prefix_estimated_tokens,
        final_input_tokens,
        billed_output_tokens,
        // 多轮累计输出与末轮积分不匹配，仅退回静态前缀，不改积分落库。
        if has_continuation {
            None
        } else {
            metering_usage
        },
    ));
    // cache-miss 诊断：credits 反推实际生效（metering 真值未透传、无断点账本、
    // 非桥接续流）且命中率低于阈值时输出，量化本次结算并登记会话注册表
    crate::cache::cache_miss_diag::maybe_log(
        conversation_id.as_deref().unwrap_or(""),
        model,
        prefix_estimated_tokens,
        final_input_tokens,
        billed_output_tokens,
        metering_usage,
        // 与实际用量选路（metering_pair）同口径：read/creation 任一缺失即无完整真值
        metering_pair.is_none() && cache_accounting.is_none() && !has_continuation,
        credential_id,
        request_started_at,
    );
    let fingerprint_usage = match (fp_tracker.as_ref(), fp_profile.as_ref()) {
        (Some(tracker), Some(profile)) => {
            let account_id = credential_id.to_string();
            tracker.compute(&account_id, profile, final_input_tokens)
        }
        _ => None,
    };
    // 本地写入的提交与上报口径解耦：即便本次用 metering 真值上报也要提交，
    // 否则后续请求回落到本地模拟时（如换到不返回缓存字段的端点）读不到这次的前缀
    if let Some(acc) = &cache_accounting {
        acc.commit();
    }
    let final_usage = match (&cache_accounting, metering_pair) {
        // 断点记账：metering 未透传缓存真值时取代前缀估算
        (Some(acc), None) => acc.usage_for(final_input_tokens),
        _ => crate::cache::select_final_usage(
            final_input_tokens,
            metering_pair,
            prefix_estimated,
            fingerprint_usage,
            sim_usage,
        ),
    };

    // 流结束后写入指纹表（仅当 credential_id 确定）
    if let (Some(tracker), Some(profile)) = (fp_tracker.as_ref(), fp_profile.clone()) {
        let account_id = credential_id.to_string();
        tracker.update(&account_id, profile);
    }

    let report_input = final_usage.input_tokens;
    let report_cache_creation = final_usage.cache_creation_input_tokens;
    let report_cache_read = final_usage.cache_read_input_tokens;

    // 记录用量（内部使用真实值）
    if let (Some(tracker), Some(key_id)) = (&usage_tracker, api_key_id) {
        tracing::info!(
            "[usage] 入库: model={} input={} output={} metering_credits={:?} cache_read={} cache_creation={} api_key={} credential=Some({})",
            model,
            final_input_tokens,
            output_tokens,
            metering_usage,
            report_cache_read,
            report_cache_creation,
            key_id,
            credential_id
        );
        tracker.record(
            key_id,
            model.to_string(),
            final_input_tokens,
            billed_output_tokens,
            crate::model::usage::RecordOptions {
                credential_id: Some(credential_id),
                codex_account_label: None,
                codex: None,
                client_ip,
                credits_used: metering_usage,
                cache_read_input_tokens: Some(report_cache_read),
                cache_creation_input_tokens: Some(report_cache_creation),
                effort: effort.clone(),
                first_token_ms: None,
                duration_ms: Some(request_started_at.elapsed().as_millis() as u64),
                thinking_token_count,
                is_stream: Some(false),
                user_agent,
                protocol: Some(protocol.as_str().to_string()),
            },
        );
    }
    // 已按完成落库：解除守卫（每轮 credits 已在 'rounds 循环内逐轮结算）
    if let Some(guard) = request_guard.as_mut() {
        guard.settle();
    }

    // 构建 Anthropic 响应
    let (creation, five, hour) = scale.scale_creation(
        report_cache_creation,
        final_usage.cache_creation_1h_input_tokens,
    );
    let response_body = json!({
        "id": format!("msg_{}", Uuid::new_v4().to_string().replace('-', "")),
        "type": "message",
        "role": "assistant",
        "content": content,
        "model": model,
        "stop_reason": stop_reason,
        "stop_sequence": null,
        // 客户端展示缩放（output_tokens 不缩放）；tracker 已写入真实值。
        // content 构建前已分离 thinking，且 estimate_output_tokens 只累加 text 与
        // tool_use.input（thinking 块的字段名是 "thinking"，不参与统计），
        // 因此 output_tokens 就是可见输出，直接上报真值，不再套 min(380) 上限。
        "usage": {
            "input_tokens": scale.apply(report_input),
            "output_tokens": output_tokens,
            "cache_creation_input_tokens": creation,
            "cache_read_input_tokens": scale.apply(report_cache_read),
            "cache_creation": {
                "ephemeral_5m_input_tokens": five,
                "ephemeral_1h_input_tokens": hour
            }
        }
    });

    (StatusCode::OK, Json(response_body)).into_response()
}

#[cfg(test)]
mod native_tests {
    use super::*;

    #[tokio::test]
    async fn parse_tool_input_rejects_truncated_json() {
        assert_eq!(parse_tool_input("").unwrap(), serde_json::json!({}));
        assert!(parse_tool_input(r#"{"path":"a"#).is_err());
    }

    #[tokio::test]
    async fn nonstream_round_records_terminal_frame_and_tool_errors() {
        use crate::model::usage::{RequestGuard, UsageTracker};
        use crate::perf_bench::{build_event_stream_frame, build_typed_event_stream_frame};
        use std::sync::Arc;

        let ok = build_event_stream_frame("assistantResponseEvent", br#"{"content":"OK"}"#);
        let tool = |id: &str, stop| {
            build_event_stream_frame(
                "toolUseEvent",
                &serde_json::to_vec(&json!({"toolUseId":id, "name":"Read", "stop": stop})).unwrap(),
            )
        };
        let parallel = [tool("a", false), tool("b", false), tool("b", true)].concat();
        let big = build_event_stream_frame("unknown", &[0; 256]);
        for (tail, diagnostic) in [
            (&ok[..9], "EOF"),
            (&[0xff; 32], "连续错误过多"),
            (big.as_slice(), "缓冲区溢出"),
            (parallel.as_slice(), "unfinished tools"),
            (
                &build_typed_event_stream_frame(
                    "error",
                    ":error-code",
                    "InternalFailure",
                    b"failure",
                ),
                "InternalFailure",
            ),
            (
                &build_typed_event_stream_frame(
                    "exception",
                    ":exception-type",
                    "InternalServerException",
                    b"failure",
                ),
                "InternalServerException",
            ),
        ] {
            let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
            std::fs::create_dir_all(&dir).unwrap();
            let tracker = Arc::new(UsageTracker::load(dir.join("usage.json")).unwrap());
            let mut guard = RequestGuard::new(
                Some(&tracker),
                Some(1),
                "model",
                false,
                std::time::Instant::now(),
                None,
                None,
            );
            let mut text = String::new();
            let decoder = EventStreamDecoder::with_config(16, 5, 200);
            let (status, error) = collect_non_stream_round(
                decoder,
                &[ok.as_slice(), tail].concat(),
                guard.as_mut(),
                |event, _| {
                    if let Event::AssistantResponse(reply) = event {
                        text.push_str(&reply.content);
                    }
                },
            )
            .unwrap_err();
            assert_eq!(text, "OK");
            assert_eq!(status, StatusCode::BAD_GATEWAY);
            assert_eq!(error.error.error_type, "api_error");
            drop(guard);
            let records = tracker
                .get_records_paged(1, 1, 10, &Default::default())
                .records;
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].outcome.as_deref(), Some("failed"));
            assert!(
                records[0]
                    .error_message
                    .as_ref()
                    .unwrap()
                    .contains(diagnostic),
                "{diagnostic}"
            );
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn nonstream_round_treats_content_length_exception_as_max_tokens() {
        use crate::perf_bench::{build_event_stream_frame, build_typed_event_stream_frame};

        let mut body = build_event_stream_frame("assistantResponseEvent", br#"{"content":"OK"}"#);
        body.extend(build_typed_event_stream_frame(
            "exception",
            ":exception-type",
            "ContentLengthExceededException",
            b"too long",
        ));
        let mut text = String::new();
        let mut length_limited = false;
        collect_non_stream_round(EventStreamDecoder::new(), &body, None, |event, _| {
            if let Event::AssistantResponse(reply) = event {
                text.push_str(&reply.content);
            }
            length_limited |= event.is_length_limit();
        })
        .expect("输出长度上限不应作为失败返回");
        assert_eq!(text, "OK");
        assert!(length_limited);
    }

    #[test]
    fn test_native_reasoning_nonstream_keeps_signatures_per_block() {
        let mut pending = ReasoningContentEvent::default();
        let mut blocks = Vec::new();
        for (text, signature) in [("第一轮", "sig-1"), ("第二轮", "sig-2")] {
            collect_native_reasoning(
                &Event::ReasoningContent(ReasoningContentEvent {
                    text: text.into(),
                    signature: String::new(),
                }),
                &mut pending,
                &mut blocks,
            );
            collect_native_reasoning(
                &Event::ReasoningContent(ReasoningContentEvent {
                    text: String::new(),
                    signature: signature.into(),
                }),
                &mut pending,
                &mut blocks,
            );
            flush_native_reasoning(&mut pending, &mut blocks);
        }
        let (content, thinking_only) =
            build_non_stream_content_with_native(blocks, "", "答案", Vec::new());
        assert!(!thinking_only);
        assert_eq!(content.len(), 3);
        assert_eq!(content[0]["thinking"], "第一轮");
        assert_eq!(content[0]["signature"], "sig-1");
        assert_eq!(content[1]["thinking"], "第二轮");
        assert_eq!(content[1]["signature"], "sig-2");
        assert_eq!(content[2]["text"], "答案");

        let (content, thinking_only) =
            build_non_stream_content_with_native(vec![content[0].clone()], "", "", Vec::new());
        assert!(thinking_only);
        assert_eq!(content[1]["text"], " ");
    }

    #[test]
    fn test_native_reasoning_nonstream_preserves_body_tags() {
        let body = "<thinking>\n正文中的标签示例</thinking>\n\n答案";
        let native = json!({
            "type": "thinking",
            "thinking": "真实推理",
            "signature": "真实签名"
        });
        let (thinking, text) = split_non_stream_thinking(body, true);
        let (content, thinking_only) = build_non_stream_content_with_native(
            vec![native.clone()],
            &thinking,
            &text,
            Vec::new(),
        );
        assert!(!thinking_only);
        assert_eq!(content, vec![native, json!({"type": "text", "text": body})]);

        let (thinking, text) = split_non_stream_thinking(body, false);
        assert_eq!(thinking.trim(), "正文中的标签示例");
        assert_eq!(text.trim(), "答案");
    }

    #[test]
    fn test_suppressed_thinking_only_response_keeps_placeholder_and_max_tokens_flag() {
        // 账号关闭 thinking + 上游只返回推理：过滤发生在构建之后，
        // 必须保留占位正文与 thinking_only 兜底标志，而不是变成 content=[]
        let native = json!({"type": "thinking", "thinking": "推理", "signature": "sig"});
        let (mut content, thinking_only) =
            build_non_stream_content_with_native(vec![native], "", "", Vec::new());
        drop_thinking_blocks(&mut content);
        assert!(thinking_only);
        assert_eq!(content, vec![json!({"type": "text", "text": " "})]);

        // 旧文本标签协议同理
        let (mut content, thinking_only) =
            build_non_stream_content_with_native(Vec::new(), "推理", "", Vec::new());
        drop_thinking_blocks(&mut content);
        assert!(thinking_only);
        assert_eq!(content, vec![json!({"type": "text", "text": " "})]);
    }

    #[test]
    fn test_suppressed_drops_thinking_but_keeps_text_and_tools() {
        let native = json!({"type": "thinking", "thinking": "推理", "signature": "sig"});
        let tool = json!({"type": "tool_use", "id": "t1", "name": "Bash", "input": {}});
        let (mut content, _) =
            build_non_stream_content_with_native(vec![native], "", "答案", vec![tool.clone()]);
        drop_thinking_blocks(&mut content);
        assert_eq!(content, vec![json!({"type": "text", "text": "答案"}), tool]);
    }

    /// 任务 2：非流式 thinking token 统计（剔除后存留块才计入；无 thinking 返回 None）
    #[test]
    fn test_nonstream_thinking_token_stats() {
        // 含 thinking 块 → Some(>0)
        let native = json!({"type": "thinking", "thinking": "Let me think about this problem carefully.", "signature": "sig"});
        let (content, _) =
            build_non_stream_content_with_native(vec![native], "", "答案", Vec::new());
        let count = count_thinking_tokens(&content);
        assert!(
            count.unwrap_or(0) > 0,
            "存留 thinking 块应统计出 >0 的 token 数"
        );

        // 剔除后（账号关闭 thinking）→ None（被剔除内容不计）
        let native = json!({"type": "thinking", "thinking": "推理内容", "signature": "sig"});
        let (mut content, _) =
            build_non_stream_content_with_native(vec![native], "", "答案", Vec::new());
        drop_thinking_blocks(&mut content);
        assert_eq!(
            count_thinking_tokens(&content),
            None,
            "剔除后无存留 thinking 块应返回 None"
        );

        // 无 thinking 的普通响应 → None
        let (content, _) =
            build_non_stream_content_with_native(Vec::new(), "", "普通回复", Vec::new());
        assert_eq!(count_thinking_tokens(&content), None);

        // signature-only 空块（text 空、signature 非空，flush_native_reasoning 会 push）
        // → None（0 token 不落 Some(0)，与流式「未产生有效思考 → None」对齐）
        let signature_only = json!({"type": "thinking", "thinking": "", "signature": "sig-only"});
        let (content, _) =
            build_non_stream_content_with_native(vec![signature_only], "", "答案", Vec::new());
        assert_eq!(
            count_thinking_tokens(&content),
            None,
            "signature-only 空块应落 None 而非 Some(0)"
        );
    }

    #[test]
    fn test_nonstream_prefix_estimated_refined_with_thinking_billed_output() {
        let final_input_tokens = 53_776;
        let prefix_estimated_tokens = 53_650;
        for native in [false, true] {
            let thinking = "reasoning ".repeat(146);
            let native_blocks = if native {
                vec![json!({"type": "thinking", "thinking": thinking, "signature": "sig"})]
            } else {
                Vec::new()
            };
            let (content, _) = build_non_stream_content_with_native(
                native_blocks,
                if native { "" } else { &thinking },
                "answer",
                Vec::new(),
            );
            let intercepted = "hello hello"; // BPE 2 tokens
            let visible =
                token::estimate_output_tokens(&content) + token::count_tokens(intercepted) as i32;
            let billed = visible + count_thinking_tokens(&content).unwrap();
            let credits = crate::model::usage::credits_for_cache_read(
                "claude-haiku-5-5",
                final_input_tokens,
                billed,
                20_000,
            );
            for suppressed in [false, true] {
                for include_thinking in [false, true] {
                    let (filtered, output, billed_output, observed) =
                        finalize_non_stream_output_usage(
                            content.clone(),
                            suppressed,
                            intercepted,
                            include_thinking,
                        );
                    assert_eq!(billed_output, billed);
                    assert_eq!(
                        observed,
                        if suppressed {
                            None
                        } else {
                            Some(billed - visible)
                        }
                    );
                    assert_eq!(
                        output,
                        if include_thinking && !suppressed {
                            billed
                        } else {
                            visible
                        }
                    );
                    assert_eq!(
                        filtered.iter().any(|block| block["type"] == "thinking"),
                        !suppressed
                    );
                    assert_eq!(
                        crate::model::usage::refine_prefix_cache_read(
                            "claude-haiku-5-5",
                            prefix_estimated_tokens,
                            final_input_tokens,
                            billed_output,
                            Some(credits),
                        ),
                        20_000
                    );
                }
            }
        }
    }
}
