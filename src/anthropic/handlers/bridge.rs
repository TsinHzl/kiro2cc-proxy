// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! web_search 桥接 Handler：解析 bridge 查询参数并构建桥接上下文，将客户端 web_search 工具请求转发到 Kiro 侧执行。

use super::stream::stream_interrupted_error_event;
use crate::anthropic::stream::{SseEvent, StreamContext};

use crate::kiro::model::events::Event;
use crate::kiro::model::requests::conversation::{
    AssistantMessage, ConversationState, HistoryAssistantMessage, HistoryUserMessage, Message,
    UserInputMessageContext, UserMessage,
};
use crate::kiro::model::requests::kiro::KiroRequest;
use crate::kiro::model::requests::tool::{ToolResult, ToolUseEntry};
use crate::kiro::parser::decoder::EventStreamDecoder;
use bytes::Bytes;
use serde_json::json;
use std::collections::VecDeque;

use super::super::converter::EMPTY_USER_CONTENT_PLACEHOLDER;
use super::super::websearch;

#[derive(Debug, Clone)]
pub(crate) struct BridgeContext {
    /// 首次转换的 ConversationState clone（多轮桥接的演进基底，D3）
    pub conversation_state: ConversationState,
    /// 续请求需要同参序列化
    pub profile_arn: Option<String>,
    /// 模型专属请求参数（thinking、output_config、max_tokens）
    pub additional_model_request_fields: Option<serde_json::Value>,
    /// server tool 声明的次数上限（未声明时为 None，桥接层兜底 5）
    pub max_uses: Option<i32>,
    /// call_api_stream / call_mcp_api 均需要；unfold 闭包作用域内不可得，必须随 BridgeContext 携带
    pub bound_ids: Vec<u64>,
    /// 决定续请求的上游超时分档（普通 180s / compact 1000s）
    pub is_compact_request: bool,
    /// 客户端是否请求了 thinking adaptive（续请求与首轮同参注入，D1）
    pub thinking_adaptive_requested: bool,
}

/// 构造桥接上下文（D5/D7）
///
/// `split_web_search_tool` 命中（请求携带 web_search server tool）时返回
/// `Some(BridgeContext)`，未命中返回 `None`。流式/非流式共用同一判定（D7）。
///
/// 必须在 KiroRequest 构建（conversation_state 被 move）之前调用。
pub(crate) fn build_bridge_context(
    conversion_result: &super::super::converter::ConversionResult,
    profile_arn: Option<String>,
    bound_ids: Vec<u64>,
) -> Option<BridgeContext> {
    // 外层 None = 请求未携带 web_search server tool → 不构造桥接上下文
    let max_uses = conversion_result.web_search_max_uses?;
    Some(BridgeContext {
        conversation_state: conversion_result.conversation_state.clone(),
        profile_arn,
        additional_model_request_fields: conversion_result.additional_model_request_fields.clone(),
        max_uses,
        bound_ids,
        is_compact_request: conversion_result.is_compact_request,
        thinking_adaptive_requested: conversion_result.thinking_adaptive_requested,
    })
}

/// web_search server tool 桥接状态机（D4 流式段，嵌入 create_sse_stream 的 unfold 状态）
///
/// `None`（bridge 整体不存在）= 非桥接请求，全部分支短路，零行为变化。
#[derive(Debug)]
pub(crate) struct BridgeState {
    /// 当前所处阶段
    pub(crate) phase: BridgePhase,
    /// 已完成的截获轮数
    pub(crate) rounds_used: usize,
    /// 多轮搜索硬上限 `min(max_uses, 5)`（D8）
    pub(crate) max_rounds: usize,
    /// 已截获完成、待在流结束后执行的搜索队列（D8：Kiro 流读到自然结束才发起 MCP；
    /// 队列化支持 Collecting 期间上游连发多次 web_search 的场景，按截获顺序执行）
    pub(crate) pending: VecDeque<PendingSearch>,
    /// 多轮桥接的演进基底（D3）：初始为 BridgeContext.conversation_state 的 clone；
    /// 每轮续请求基于上一轮续请求所用的状态演进，保证 conversationId/
    /// agentContinuationId 跨轮次不变；history 逐轮在末尾追加配对消息，
    /// 各轮 history 互为前缀（详见 `build_continuation_request`）
    pub(crate) evolution_base: Option<ConversationState>,
}

/// 一轮已截获完成、待执行的搜索
#[derive(Debug)]
pub(crate) struct PendingSearch {
    /// Kiro 流中截获的 toolUse id（续请求回填 ToolResult 必须用它，
    /// 而非 create_mcp_request 返回的 srvtoolu_ id）
    pub(crate) tool_use_id: String,
    /// 聚合出的搜索词
    pub(crate) query: String,
}

/// 桥接阶段
#[derive(Debug)]
pub(crate) enum BridgePhase {
    /// 正常透传：非 web_search 事件全部走现有 process_kiro_event 路径
    PassThrough,
    /// 聚合中：input 分片累积到 `input_buffer`，`stop == true` 时截获完成；
    /// 不透传为普通 tool_use SSE（客户端看不到裸 tool_use 块）
    Collecting {
        tool_use_id: String,
        input_buffer: String,
    },
}

impl BridgeState {
    /// 创建桥接状态（初始为 PassThrough）
    ///
    /// `max_uses` 为 server tool 声明的次数上限（None 时兜底 5），
    /// 实际上限取 `min(max_uses, 5)`（D8：多轮硬上限 5）。
    pub(crate) fn new(max_uses: Option<i32>) -> Self {
        Self {
            phase: BridgePhase::PassThrough,
            rounds_used: 0,
            max_rounds: max_uses.unwrap_or(5).clamp(0, 5) as usize,
            pending: VecDeque::new(),
            evolution_base: None,
        }
    }

    pub(crate) fn has_unfinished_search(&self) -> bool {
        matches!(self.phase, BridgePhase::Collecting { .. })
    }

    /// 是否还有剩余截获轮次
    pub(crate) fn has_remaining_rounds(&self) -> bool {
        self.rounds_used < self.max_rounds
    }
}

/// 解析截获聚合的 input JSON 中的 `query` 字段（解析失败返回空串，由 MCP 侧报错）
pub(crate) fn parse_bridge_query(input_json: &str) -> String {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(input_json) else {
        return String::new();
    };
    v.get("query")
        .and_then(|q| q.as_str())
        .unwrap_or_default()
        .to_string()
}

/// 桥接状态机对单个 Kiro 事件的处理（D4/D8）
///
/// 返回 `(consumed, events)`：
/// - `consumed == true`：事件被桥接截获，**不**透传给 `process_kiro_event`
///   （即不产生普通 tool_use SSE）；`events` 为需发给客户端的可见性块
/// - `consumed == false`：事件按现有路径透传（含 Collecting 期间的
///   AssistantResponse 说明文字与非目标工具调用）
///
/// 计费口径（对齐 `process_tool_use`）：截获的 input 分片同样无条件追加进
/// `output_full_text`——上游已生成这段内容即已计费；可见性块把 query 回传给了
/// 客户端，故 `visible_full_text` 同步追加。
pub(crate) fn bridge_handle_event(
    ctx: &mut StreamContext,
    bridge: &mut Option<BridgeState>,
    event: &Event,
) -> (bool, Vec<SseEvent>) {
    let Some(state) = bridge else {
        return (false, Vec::new());
    };

    match &mut state.phase {
        BridgePhase::Collecting {
            tool_use_id,
            input_buffer,
        } => {
            if let Event::ToolUse(tu) = event
                && tu.tool_use_id == *tool_use_id
            {
                input_buffer.push_str(&tu.input);
                if tu.stop {
                    // 截获完成：解析 query → 发可见性块 → 记录待执行搜索 → 回 PassThrough
                    let query = parse_bridge_query(input_buffer);
                    let events = build_web_search_visibility_events(ctx, tool_use_id, &query);
                    ctx.output_full_text.push_str(input_buffer);
                    ctx.visible_full_text.push_str(input_buffer);
                    state.pending.push_back(PendingSearch {
                        tool_use_id: tool_use_id.clone(),
                        query,
                    });

                    state.phase = BridgePhase::PassThrough;
                    state.rounds_used += 1;
                    return (true, events);
                }
                return (true, Vec::new());
            }
            // Collecting 期间的其他事件（AssistantResponse 说明文字、非目标
            // ToolUse）正常透传（D8）
            (false, Vec::new())
        }
        BridgePhase::PassThrough => {
            if let Event::ToolUse(tu) = event
                && tu.name == "web_search"
                && state.has_remaining_rounds()
            {
                // 轮次未达上限 → 截获，转 Collecting 聚合
                let id = tu.tool_use_id.clone();
                state.phase = BridgePhase::Collecting {
                    tool_use_id: id.clone(),
                    input_buffer: tu.input.clone(),
                };
                // 首个分片即带 stop=true（单事件完整调用）→ 立即完成截获
                if tu.stop {
                    let query = parse_bridge_query(&tu.input);
                    let events = build_web_search_visibility_events(ctx, &id, &query);
                    ctx.output_full_text.push_str(&tu.input);
                    ctx.visible_full_text.push_str(&tu.input);
                    state.pending.push_back(PendingSearch {
                        tool_use_id: id.clone(),
                        query,
                    });
                    state.phase = BridgePhase::PassThrough;
                    state.rounds_used += 1;
                    return (true, events);
                }
                return (true, Vec::new());
            }
            // 非 web_search，或轮次已耗尽 → 按现有普通 tool_use 逻辑透传（D8）
            (false, Vec::new())
        }
    }
}

/// 构造截获可见性块：`server_tool_use`（D4 客户端可见性，截获完成时立即发送）
///
/// 复用 websearch.rs 拦截式 `generate_websearch_events` 的块格式（②-④ 步），差异：
/// - 不重发 message_start（主响应的 message_start 已在 initial_events 发出）
/// - 不发 text 摘要块与 message_delta/message_stop——模型解读与流收尾由
///   续流轮次与 `generate_final_events` 统一处理
/// - 块索引经 `state_manager.next_block_index()` 分配（单调延续，不与已有块冲突）
///
/// `web_search_tool_result` 块由 `build_web_search_result_events` 在 MCP 调用
/// 完成后（流自然结束、续请求发起前）携带真实结果发出。
fn build_web_search_visibility_events(
    ctx: &mut StreamContext,
    tool_use_id: &str,
    query: &str,
) -> Vec<SseEvent> {
    let mut events = ctx.finish_text_before_tool();

    // server_tool_use 块：start + input_json_delta + stop
    let idx = ctx.state_manager.next_block_index();
    events.extend(ctx.state_manager.handle_content_block_start(
        idx,
        "server_tool_use",
        json!({
            "type": "content_block_start",
            "index": idx,
            "content_block": {
                "id": tool_use_id,
                "type": "server_tool_use",
                "name": "web_search",
                "input": {}
            }
        }),
    ));
    let input_json = json!({ "query": query });
    if let Some(delta) = ctx.state_manager.handle_content_block_delta(
        idx,
        json!({
            "type": "content_block_delta",
            "index": idx,
            "delta": {
                "type": "input_json_delta",
                "partial_json": serde_json::to_string(&input_json).unwrap_or_default()
            }
        }),
    ) {
        events.push(delta);
    }
    if let Some(stop) = ctx.state_manager.handle_content_block_stop(idx) {
        events.push(stop);
    }

    ctx.render_outbound(events)
}

/// 构造 `web_search_tool_result` 可见性块（D4，携带真实 MCP 搜索结果）
///
/// 复用 websearch.rs 拦截式 `generate_websearch_events` 的条目格式（⑤-⑥ 步）：
/// 每条结果为 `{type, title, url, encrypted_content(snippet), page_age}`。
/// `search_results` 为 None（MCP 失败/解析失败）时 content 为空数组。
pub(crate) fn build_web_search_result_events(
    ctx: &mut StreamContext,
    tool_use_id: &str,
    search_results: &Option<websearch::WebSearchResults>,
) -> Vec<SseEvent> {
    let mut events = ctx.finish_text_before_tool();

    let search_content = search_results_to_json_array(search_results);

    let result_idx = ctx.state_manager.next_block_index();
    events.extend(ctx.state_manager.handle_content_block_start(
        result_idx,
        "web_search_tool_result",
        json!({
            "type": "content_block_start",
            "index": result_idx,
            "content_block": {
                "type": "web_search_tool_result",
                "tool_use_id": tool_use_id,
                "content": search_content
            }
        }),
    ));
    if let Some(stop) = ctx.state_manager.handle_content_block_stop(result_idx) {
        events.push(stop);
    }

    ctx.render_outbound(events)
}

/// 构建续请求体（D3：手工构建，绕过 validate_tool_pairing）
///
/// 基于演进基底 clone（多轮时为上一轮续请求所用状态，首轮为
/// `BridgeContext.conversation_state`）。上游（Bedrock 系模型）要求每个 `tool_result`
/// 都能在紧邻的上一条消息里找到对应的 `tool_use`，否则返回 400
/// `TOOL_USE_RESULT_MISMATCH`，所以续请求在原 history 之后追加一对消息：
/// 1. 把基底的 `current_message` 沉入 history 作为 user 消息（首轮是用户原问题，
///    后续轮是上一轮的 tool_result 消息；`tools` 定义留在 current_message，不进 history）；
/// 2. 追加一条 assistant 消息，携带本轮截获的 `web_search` toolUse（id、query 与
///    Kiro 流中截获的一致）。
///
/// 随后 `current_message` 只承载本轮 `tool_results`（content 使用与普通 tool_result
/// 消息相同的中性占位）。`conversation_id` / `agent_continuation_id` /
/// `agent_task_type` / `chat_trigger_type` 逐字节不变，原 history 是新 history 的前缀，
/// 前缀缓存不受影响。模型在 toolUse 之前已输出的文本/thinking 不回填。
///
/// MCP 失败（`search_results == None`）→ `ToolResult::error` 降级，
/// 仍发续请求让模型自行告知用户搜索失败，流不中断。
///
/// 每轮续请求回填恰好 1 条 PendingSearch 的结果；多条截获搜索按队列顺序
/// 在各自续流结束后逐轮 drain（每条一次 MCP 调用 + 一次续请求）。
pub(crate) fn build_continuation_request(
    bridge_ctx: &BridgeContext,
    evolution_base: Option<ConversationState>,
    pending: &PendingSearch,
    tool_results: Vec<ToolResult>,
) -> KiroRequest {
    // assistant 消息只携带 pending 的单个 toolUse，tool_results 与之失配
    // 会静默触发上游 400 TOOL_USE_RESULT_MISMATCH
    debug_assert_eq!(tool_results.len(), 1, "续请求恰好回填 1 条 tool_result");
    debug_assert!(
        tool_results
            .iter()
            .all(|r| r.tool_use_id == pending.tool_use_id),
        "tool_result 的 toolUseId 必须与 pending.tool_use_id 一致"
    );

    let mut conversation_state =
        evolution_base.unwrap_or_else(|| bridge_ctx.conversation_state.clone());

    let current = &mut conversation_state.current_message.user_input_message;
    let tools = std::mem::take(&mut current.user_input_message_context.tools);
    let prev_tool_results = std::mem::take(&mut current.user_input_message_context.tool_results);
    let history_user = UserMessage {
        content: std::mem::take(&mut current.content),
        model_id: current.model_id.clone(),
        origin: current.origin.clone(),
        images: std::mem::take(&mut current.images),
        user_input_message_context: UserInputMessageContext {
            tool_results: prev_tool_results,
            tools: Vec::new(),
        },
    };
    current.content = EMPTY_USER_CONTENT_PLACEHOLDER.to_string();
    current.user_input_message_context = UserInputMessageContext {
        tool_results,
        tools,
    };

    // assistant 侧空 content 用单个空格占位，与 converter 对「只有 tool_use」的历史消息一致
    let assistant = AssistantMessage::new(" ").with_tool_uses(vec![
        ToolUseEntry::new(&pending.tool_use_id, "web_search")
            .with_input(json!({ "query": pending.query })),
    ]);
    conversation_state
        .history
        .push(Message::User(HistoryUserMessage {
            user_input_message: history_user,
        }));
    conversation_state
        .history
        .push(Message::Assistant(HistoryAssistantMessage {
            assistant_response_message: assistant,
        }));

    KiroRequest {
        conversation_state,
        profile_arn: bridge_ctx.profile_arn.clone(),
        additional_model_request_fields: bridge_ctx.additional_model_request_fields.clone(),
    }
}

/// 按单条待执行搜索构建其 ToolResult（MCP 成功 → success 摘要；失败 → error 降级）
pub(crate) fn build_search_tool_result(
    tool_use_id: &str,
    query: &str,
    search_results: &Option<websearch::WebSearchResults>,
) -> ToolResult {
    match search_results {
        Some(_) => ToolResult::success(
            tool_use_id,
            websearch::generate_search_summary(query, search_results),
        ),
        None => ToolResult::error(
            tool_use_id,
            format!("Web search failed for query: {}", query),
        ),
    }
}

/// 一轮桥接的执行结果
///
/// `Continued`：MCP 搜索与续流建连均成功，携带新响应流与搜索结果；
/// `Failed(search_results)`：续请求发起/序列化失败，但 MCP 搜索结果可能
/// 已产出——调用方必须先把 `web_search_tool_result` 结果块发给客户端
/// （与已发出的 `server_tool_use` 块配对），再补发 error 事件收尾。
#[allow(clippy::large_enum_variant)] // 变体大小差异是桥接语义所需（Failed 不携带流）
pub(crate) enum BridgeRoundOutcome {
    Continued(
        reqwest::Response,
        EventStreamDecoder,
        Option<websearch::WebSearchResults>,
        u64,
        u64,
    ),
    Failed(Option<websearch::WebSearchResults>),
}

/// in-flight 桥接轮（修复③ v2：select! 条件分支保活）
///
/// 一轮桥接（MCP 搜索 + 续流建连）spawn 到后台任务执行，`JoinHandle` 连同
/// 本轮 tool_use_id 存入 unfold 状态元组第 10 元。收割通过 select! 的条件
/// 分支完成（`if round_in_flight.is_some()`）：轮次执行期间该分支挂起等待，
/// ping/deadline 分支照常就绪触发——桥接轮执行期间下游心跳不再中断，
/// 且耗尽的 body_stream 借条件前置不再被 poll（避免 flatten 重入误收尾）。
/// 带自动取消守卫的后台桥接任务句柄：客户端中途断开导致 SSE 流被 Drop 时自动 abort 后台任务，
/// 防止 MCP 搜索与续流继续消耗上游配额。
pub(crate) struct AbortOnDropJoinHandle<T>(tokio::task::JoinHandle<T>);

impl<T> AbortOnDropJoinHandle<T> {
    pub(crate) fn new(handle: tokio::task::JoinHandle<T>) -> Self {
        Self(handle)
    }

    pub(crate) fn abort(&self) {
        self.0.abort();
    }
}

impl<T> std::future::Future for AbortOnDropJoinHandle<T> {
    type Output = Result<T, tokio::task::JoinError>;

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        std::pin::Pin::new(&mut self.0).poll(cx)
    }
}

impl<T> Drop for AbortOnDropJoinHandle<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) type InFlightRound = (
    AbortOnDropJoinHandle<(BridgeState, BridgeRoundOutcome)>,
    // 本轮对应的 web_search tool_use_id（轮次完成后构建配对结果块用）
    String,
);

/// 执行一轮桥接：MCP 真实搜索 → 构建续请求 → 发起续流（D3/D4/D8）
///
/// 在 unfold 的上游 None 分支内调用（Kiro 流已自然结束）。成功时返回
/// `BridgeRoundOutcome::Continued((新响应流, 新解码器, 本轮搜索结果))`——
/// unfold 状态元组的 `body_stream`/`decoder` 被替换为续请求的响应，
/// `ctx`/`bridge` 原样携带，对 unfold 而言续流只是"换了一个上游 body 继续
/// unfold"；搜索结果供调用方构建 `web_search_tool_result` 可见性块；
/// `Failed` 表示续请求发起失败（调用方须先发结果块再发 error 事件收尾）。
///
/// 流程：
/// 1. `call_mcp_api` 真实搜索；失败 → `ToolResult::error` 降级，流不中断
/// 2. 基于演进基底 clone 构建 KiroRequest（基底 current_message 沉入 history
///    并追加本轮 web_search toolUse 配对消息，conversationId/agentContinuationId
///    不变且原 history 保持前缀，绕过 validate_tool_pairing）
/// 3. `call_api_stream` 续流；失败 → `Failed(search_results)`（调用方收尾）
#[allow(clippy::type_complexity)]
pub(crate) async fn bridge_execute_round(
    provider: &crate::kiro::provider::KiroProvider,
    bridge_ctx: &BridgeContext,
    bridge: &mut BridgeState,
    pending: PendingSearch,
) -> BridgeRoundOutcome {
    // 1. MCP 真实搜索（失败降级为 error ToolResult，仍发续请求让模型解读）
    let (_mcp_tool_use_id, mcp_request) = websearch::create_mcp_request(&pending.query);
    let search_results =
        match websearch::call_mcp_api(provider, &mcp_request, &bridge_ctx.bound_ids).await {
            Ok(response) => websearch::parse_search_results(&response),
            Err(e) => {
                tracing::warn!(
                    tool_use_id = %pending.tool_use_id,
                    "web_search MCP 调用失败，降级为 error ToolResult: {}",
                    e
                );
                None
            }
        };

    // 2. 基于演进基底构建续请求（D3 多轮语义：第 N+1 轮 clone 第 N 轮所用状态）
    let tool_result =
        build_search_tool_result(&pending.tool_use_id, &pending.query, &search_results);
    let kiro_request = build_continuation_request(
        bridge_ctx,
        bridge.evolution_base.take(),
        &pending,
        vec![tool_result],
    );
    let request_body = match serde_json::to_string(&kiro_request) {
        Ok(body) => body,
        Err(e) => {
            tracing::error!("web_search 续请求序列化失败: {}", e);
            // 与 call_api_stream Err 分支对齐：写回取出的演进基底
            bridge.evolution_base = Some(kiro_request.conversation_state);
            return BridgeRoundOutcome::Failed(search_results);
        }
    };

    // 3. 续流：call_api_stream（换上游 body 继续 unfold，ctx/bridge 原样携带）
    match provider
        .call_api_stream(
            &request_body,
            bridge_ctx.is_compact_request,
            bridge_ctx.thinking_adaptive_requested,
            &bridge_ctx.bound_ids,
        )
        .await
    {
        Ok((response, next_credential_id, next_identity_version)) => {
            // 演进基底更新为本轮续请求所用的状态（下一轮 clone 它）
            bridge.evolution_base = Some(kiro_request.conversation_state);
            BridgeRoundOutcome::Continued(
                response,
                EventStreamDecoder::new(),
                search_results,
                next_credential_id,
                next_identity_version,
            )
        }
        Err(e) => {
            tracing::error!("web_search 续请求发起失败: {}", e);
            // 演进基底保持取出的状态，避免下一轮基于未知状态演进
            bridge.evolution_base = Some(kiro_request.conversation_state);
            // 搜索结果必须带回：客户端已收到 server_tool_use 块，缺结果块会破坏配对
            BridgeRoundOutcome::Failed(search_results)
        }
    }
}

/// 执行一轮桥接的 owned 变体（修复③ v2：供 `tokio::spawn` 后台任务调用）
///
/// 与 `bridge_execute_round` 逻辑一致，差别仅在所有权形态：`BridgeState`
/// 按值进出（后台任务无法持有 unfold 状态元组的借用）。`InFlightRound`
/// 持有的 JoinHandle 完成时把更新后的 `BridgeState` 一并带回。
pub(crate) async fn bridge_execute_round_owned(
    provider: std::sync::Arc<crate::kiro::provider::KiroProvider>,
    bridge_ctx: BridgeContext,
    mut bridge: BridgeState,
    pending: PendingSearch,
    deadline: Option<tokio::time::Instant>,
) -> (BridgeState, BridgeRoundOutcome) {
    // 下游暂停读取 SSE 时，后台任务仍须按同一 deadline 取消上游请求。
    let round = bridge_execute_round(&provider, &bridge_ctx, &mut bridge, pending);
    let outcome = super::stream::before_deadline(deadline, round)
        .await
        .unwrap_or(BridgeRoundOutcome::Failed(None));
    (bridge, outcome)
}

/// 收割已完成的桥接轮（修复③）：按 outcome 补发配对结果块与收尾事件，
/// 返回本轮应下发的 SSE 字节流与 `body_stream`/`decoder` 换流结果及 finished
/// 标志（状态元组其余元素由调用方原样回填）。
///
/// `Continued` → 先补发 `web_search_tool_result` 结果块（与已下发的
/// `server_tool_use` 配对），再换入续流（finished = false，unfold 对续流的
/// 处理与普通上游流完全一致）；
/// `Failed` → 补发结果块（携带已产出的搜索结果，MCP 失败为空数组）后补发
/// error 事件收尾（finished = true）；后台任务 panic 兜底复用 `Failed(None)`。
pub(crate) struct BridgeRoundHarvest {
    pub(crate) events: Vec<SseEvent>,
    pub(crate) new_body_stream: reqwest::Response,
    pub(crate) new_decoder: EventStreamDecoder,
    pub(crate) finished: bool,
}

pub(crate) fn harvest_bridge_round(
    outcome: BridgeRoundOutcome,
    result_tool_use_id: &str,
    ctx: &mut StreamContext,
) -> BridgeRoundHarvest {
    match outcome {
        BridgeRoundOutcome::Continued(
            response,
            new_decoder,
            search_results,
            next_credential_id,
            next_identity_version,
        ) => {
            ctx.mark_continuation();
            ctx.set_round_credential(next_credential_id, next_identity_version);
            let events = build_web_search_result_events(ctx, result_tool_use_id, &search_results);
            // 续流的首个事件前先补发本轮配对结果块，保持块序：
            // server_tool_use → web_search_tool_result → 续流内容
            BridgeRoundHarvest {
                events,
                new_body_stream: response,
                new_decoder,
                finished: false,
            }
        }
        BridgeRoundOutcome::Failed(search_results) => {
            // 调用方随后以 finished = true 丢弃 ctx，不会再走 generate_final_events；
            // 不在此显式标记失败，守卫会在 Drop 时把上游故障误记为客户端取消
            ctx.fail_request("Upstream web_search continuation failed");
            let mut events =
                build_web_search_result_events(ctx, result_tool_use_id, &search_results);
            events.push(stream_interrupted_error_event());
            // Failed 无续流，调用方以 finished = true 收尾，body_stream/decoder
            // 原值不再被消费（decoder 原样带回占位）
            BridgeRoundHarvest {
                events,
                new_body_stream: reqwest::Response::from(http::Response::new(body_dummy_bytes())),
                new_decoder: EventStreamDecoder::new(),
                finished: true,
            }
        }
    }
}

pub(crate) fn body_dummy_bytes() -> reqwest::Body {
    reqwest::Body::from(Bytes::new())
}

/// 非流式降级收尾前，为 pending_search 队列中尚未执行的搜索补发空结果块
///
/// 三个 `break 'rounds` 降级路径（序列化失败/响应读取失败/续请求发起失败）共
/// 用：队列中每条 pending 的 `server_tool_use` 块均已进入 visibility_blocks，
/// 缺对应结果块会破坏 server_tool_use / web_search_tool_result 成对不变量。
pub(crate) fn flush_unpaired_search_blocks(
    pending_search: &mut VecDeque<PendingSearch>,
    visibility_blocks: &mut Vec<serde_json::Value>,
) {
    for leftover in pending_search.drain(..) {
        visibility_blocks.push(build_web_search_result_block(&leftover.tool_use_id, &None));
    }
}

/// 将 MCP 搜索结果转换为 `web_search_tool_result` 块的 content 数组
///
/// 流式 `build_web_search_result_events` 与非流式 `build_web_search_result_block`
/// 共用的条目构建逻辑：`search_results` 为 None 时返回空数组。
fn search_results_to_json_array(
    search_results: &Option<websearch::WebSearchResults>,
) -> Vec<serde_json::Value> {
    match search_results {
        Some(results) => results
            .results
            .iter()
            .map(|r| {
                json!({
                    "type": "web_search_result",
                    "title": r.title,
                    "url": r.url,
                    "encrypted_content": r.snippet.clone().unwrap_or_default(),
                    "page_age": null
                })
            })
            .collect(),
        None => vec![],
    }
}

/// 构造非流式 `web_search_tool_result` 可见性块（D5 非流式段，直接组 JSON）
///
/// 条目格式与流式 `build_web_search_result_events` 一致：
/// `{type, title, url, encrypted_content(snippet), page_age}`。
/// `search_results` 为 None（MCP 失败/解析失败）时 content 为空数组。
pub(crate) fn build_web_search_result_block(
    tool_use_id: &str,
    search_results: &Option<websearch::WebSearchResults>,
) -> serde_json::Value {
    let content = search_results_to_json_array(search_results);

    json!({
        "type": "web_search_tool_result",
        "tool_use_id": tool_use_id,
        "content": content
    })
}
