// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 流式请求处理：handle_stream_request 建立 SSE 通道并驱动 Kiro 事件到客户端的转发，wait_deadline 处理全局超时。

use crate::anthropic::stream::{SseEvent, StreamContext};

use std::convert::Infallible;

use crate::kiro::model::events::Event;
use crate::kiro::parser::decoder::EventStreamDecoder;
use crate::kiro::parser::error::ParseError;
use axum::{
    body::Body,
    http::{StatusCode, header},
    response::{IntoResponse, Json, Response},
};
use bytes::Bytes;
use futures::{Stream, StreamExt, stream};
use std::time::Duration;
use tokio::time::{Instant, interval_at};

use super::bridge::{
    AbortOnDropJoinHandle, BridgeContext, BridgeRoundOutcome, BridgeState, InFlightRound,
    bridge_execute_round_owned, bridge_handle_event, build_web_search_result_events,
    harvest_bridge_round,
};
use super::error::map_provider_error_with_context;

/// 处理流式请求
#[allow(clippy::too_many_arguments)]
pub(crate) async fn handle_stream_request(
    provider: std::sync::Arc<crate::kiro::provider::KiroProvider>,
    request_body: &str,
    model: &str,
    input_tokens: i32,
    prefix_estimated_tokens: i32,
    thinking_enabled: bool,
    usage_tracker: Option<std::sync::Arc<crate::model::usage::UsageTracker>>,
    api_key_id: Option<u32>,
    prompt_cache_usage: crate::cache::PromptCacheUsage,
    bound_ids: Vec<u64>,
    client_ip: Option<String>,
    // 上游流的全局超时；None 表示不限时（/v1 的现有行为）
    stream_deadline: Option<Instant>,
    // 是否为 Claude Code /compact 压缩请求（决定上游超时：普通 180s / 压缩 1000s）
    is_compact_request: bool,
    // 客户端是否请求了 thinking adaptive（与账号级开关在 provider 侧共同决定注入）
    thinking_adaptive_requested: bool,
    // web_search server tool 桥接上下文（None = 非桥接请求，零行为变化）
    bridge_ctx: Option<BridgeContext>,
    // 请求的 effort 级别（output_config 存在时取值，否则 None），随 usage 记录入库
    effort: Option<String>,
    // 思考文本化的渲染样式（配置开启且客户端支持时为 Some）；是否实际生效还取决于
    // 选中账号后的最终 thinking 状态
    thinking_as_text_allowed: Option<crate::anthropic::stream::ThinkingTextStyle>,
    // 客户端 User-Agent（随 usage 记录入库）
    user_agent: Option<String>,
    // 断点缓存记账（promptCacheAccounting 开启时为 Some）
    cache_accounting: Option<crate::cache::breakpoint::CacheAccounting>,
    // 会话 conversationId（cache-miss 诊断按会话计算结算间隔与凭据变化）
    conversation_id: Option<String>,
    // 会话结束时追加 credits 汇总行（配置开启且客户端为 Claude Code 时为 Some）
    credits_footer: Option<crate::anthropic::stream::CreditsFooterRequest>,
    // 客户端入口协议（Anthropic / OpenAI），仅随用量记录入库
    protocol: crate::anthropic::types::ApiProtocol,
    // 请求入口脱敏时的 Scope 快照（决定流式还原器是否启用；关闭时为零）
    redact_scope: crate::redact::Scope,
) -> Response {
    // 计时起点：发起上游请求之前（与 nonstream.rs 口径一致，对齐 codex2cc 的 TTFT 实现），
    // 首字/耗时均包含上游建连与故障转移耗时；ctx 计时统一用 std Instant，与 tokio 时间源无关
    let request_started_at = std::time::Instant::now();
    let scale = crate::model::client_token_scale::ClientTokenScale::current();

    // 结果守卫：覆盖「建连 / 故障转移」到「流读完」的全程。未走到终点就被丢弃
    // （客户端断开使 SSE 流被丢弃）记为客户端取消；已知失败在对应分支显式 fail。
    // 须在 usage_tracker / client_ip / user_agent 被 ctx 消耗前创建
    let mut request_guard = crate::model::usage::RequestGuard::new(
        usage_tracker.as_ref(),
        api_key_id,
        model,
        true,
        request_started_at,
        client_ip.clone(),
        user_agent.clone(),
    );
    // 入口协议在请求入口即可确定（guard 覆盖失败 / 客户端取消的落库路径）
    if let Some(guard) = request_guard.as_mut() {
        guard.set_protocol(protocol.as_str());
    }

    // 调用 Kiro API（支持多账号故障转移），同时带回选中账号瞬间的 identity_version
    let headers = provider.call_api_stream(
        request_body,
        is_compact_request,
        thinking_adaptive_requested,
        &bound_ids,
    );
    let (response, credential_id, credential_identity_version) =
        match before_deadline(stream_deadline, headers).await {
            None => {
                if let Some(guard) = request_guard.as_mut() {
                    guard.fail(DEADLINE_MESSAGE);
                }
                return deadline_response();
            }
            Some(Ok(resp)) => resp,
            Some(Err(e)) => {
                if let Some(guard) = request_guard.as_mut() {
                    guard.fail(&e.to_string());
                }
                return map_provider_error_with_context(e, model, input_tokens);
            }
        };

    // 账号级 thinking 开关是最终裁决（开 = 强制思考，关 = 禁止思考），必须在选中账号后
    // 才能确定；故障转移后的账号即 credential_id 对应账号
    let client_thinking_enabled = thinking_enabled;
    let thinking_enabled = super::helpers::effective_thinking_enabled(
        &provider,
        credential_id,
        model,
        client_thinking_enabled,
    );
    tracing::info!(
        model = %model,
        credential_id,
        client_request = client_thinking_enabled,
        effective = thinking_enabled,
        "[THINKING] 账号开关裁决后的深度思考状态"
    );
    let thinking_as_text = thinking_as_text_allowed.filter(|_| thinking_enabled);

    // effort 入库口径与 thinking 裁决联动（口径说明见 resolve_recorded_effort 文档）
    let effort = super::helpers::resolve_recorded_effort(thinking_enabled, effort);
    if let Some(guard) = request_guard.as_mut() {
        guard.set_credential_id(credential_id);
        guard.set_effort(effort.clone());
    }

    // 创建流处理上下文
    let mut ctx = StreamContext::new_with_scale(model, input_tokens, thinking_enabled, scale)
        .with_request_guard(request_guard)
        .with_token_manager(provider.token_manager_arc())
        .with_round_identity(credential_id, credential_identity_version)
        .with_usage_tracking(
            usage_tracker,
            api_key_id,
            Some(credential_id),
            client_ip,
            user_agent,
        )
        .with_prompt_cache_usage(prompt_cache_usage)
        .with_prefix_estimated_tokens(prefix_estimated_tokens)
        .with_cache_accounting(cache_accounting)
        .with_conversation_id(conversation_id)
        // 须在 with_conversation_id 之后：按会话累计需要 conversationId
        .with_credits_footer(credits_footer, request_started_at)
        .with_effort(effort)
        .with_protocol(protocol)
        // 计时起点在 call_api_stream 之前注入（见函数开头注释）
        .with_request_started_at(request_started_at)
        .with_thinking_as_text(thinking_as_text)
        .with_redactor_scope(redact_scope);

    // 生成初始事件
    let initial_events = ctx.generate_initial_events();

    // 创建 SSE 流
    let stream = create_sse_stream(
        response,
        ctx,
        initial_events,
        stream_deadline,
        bridge_ctx,
        std::sync::Arc::clone(&provider),
    );

    // 返回 SSE 响应
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .header(header::CONNECTION, "keep-alive")
        .body(Body::from_stream(stream))
        .unwrap()
}

/// Ping 事件间隔（25秒）
const PING_INTERVAL_SECS: u64 = 25;

const DEADLINE_MESSAGE: &str = "Upstream response timed out (streaming mode deadline)";

/// 首次建连、MCP 和后台桥接续轮共用入口的绝对截止时间。
pub(super) async fn before_deadline<F: std::future::Future>(
    deadline: Option<Instant>,
    work: F,
) -> Option<F::Output> {
    let Some(deadline) = deadline else {
        return Some(work.await);
    };
    if Instant::now() >= deadline {
        return None;
    }
    let output = tokio::time::timeout_at(deadline, work).await.ok()?;
    (Instant::now() < deadline).then_some(output)
}

pub(super) fn deadline_response() -> Response {
    (
        StatusCode::GATEWAY_TIMEOUT,
        Json(crate::anthropic::types::ErrorResponse::new(
            "overloaded_error",
            DEADLINE_MESSAGE,
        )),
    )
        .into_response()
}

/// 等待全局 deadline；`None` 时永不就绪，使调用方的 `select!` 分支等价于不存在
///
/// 不用 `select!` 的 `if` precondition：分支的 future 表达式必须无论 precondition
/// 真假都能构造，而 `sleep_until` 需要已解包的 `Instant`，那样得凭空造一个
/// 「很远的未来」哨兵值。
pub(crate) async fn wait_deadline(deadline: Option<Instant>) {
    match deadline {
        Some(d) if Instant::now() >= d => (),
        Some(d) => tokio::time::sleep_until(d).await,
        None => std::future::pending::<()>().await,
    }
}

/// 创建 ping 事件的 SSE 字符串
pub(crate) fn create_ping_sse() -> Bytes {
    Bytes::from("event: ping\ndata: {\"type\": \"ping\"}\n\n")
}

/// 为上游空响应构造合适的 SSE error 事件。
///
/// - 大输入（疑似上下文过大）：返回 invalid_request_error，提示压缩上下文，
///   不鼓励原样重试（重试还是同样的大请求，仍会空）。
/// - 小输入（疑似偶发）：返回 overloaded_error，客户端可重试。
fn empty_response_error_event(oversized_context: bool) -> SseEvent {
    let (err_type, message) = if oversized_context {
        (
            "invalid_request_error",
            "Upstream returned an empty response, likely because the context is too large. \
             Reduce conversation history (e.g. /compact), system prompt, or tools, then retry.",
        )
    } else {
        (
            "overloaded_error",
            "Upstream returned an empty response. Please retry.",
        )
    };
    SseEvent::new(
        "error",
        serde_json::json!({
            "type": "error",
            "error": { "type": err_type, "message": message }
        }),
    )
}

/// 上游读流出现传输层错误（解码失败/连接中断/超时）时应返回给客户端的事件。
///
/// `Err` 只可能来自传输层异常——正常完成只通过 `None`（EOF）传达，见
/// `StreamContext::is_empty_response` 文档。因此哪怕此前已经产生了部分内容（thinking/text/
/// tool_use），也不能用 `generate_final_events`/`finish_and_get_all_events` 把中断伪装成正常的
/// end_turn/tool_use 完成，否则客户端会把截断的响应当成任务已完成而停止推进，只能靠用户手动
/// 重新输入才能恢复，且不会自动重试。
pub(crate) fn stream_interrupted_error_event() -> SseEvent {
    SseEvent::new(
        "error",
        serde_json::json!({
            "type": "error",
            "error": {
                "type": "overloaded_error",
                "message": "Upstream connection was interrupted before the response finished. Please retry."
            }
        }),
    )
}

/// 带流持续时长的"流中断"error 事件。
///
/// 与 [`stream_interrupted_error_event`] 同为 `overloaded_error`（保持客户端可重试语义，
/// 因为偶发的上游抖动重试仍然有效），区别是 message 中带上流断开时已持续的秒数，
/// 便于用户/客户端日志对照代理日志的 `stream_elapsed_secs` 排查（见 issue #46）。
///
/// 有意**不**在 message 中断言断流原因：#46 的 ~247s 恒定重置根因未确认，实测 361s 的
/// 流可正常完成，已排除"无条件的单次流总时长上限"，但 thinking 路径看门狗、端点差异、
/// 账号/网络链路等解释均未证实，不能据此引导用户做可能无效的操作（如缩短输出）。
pub(crate) fn stream_interrupted_error_event_after(elapsed: Duration) -> SseEvent {
    let secs = elapsed.as_secs();
    SseEvent::new(
        "error",
        serde_json::json!({
            "type": "error",
            "error": {
                "type": "overloaded_error",
                "message": format!(
                    "Upstream connection was interrupted before the response finished \
                     (after {secs}s). Please retry."
                )
            }
        }),
    )
}

/// /cc 全局 deadline 触发时返回给客户端的 error 事件（两处 deadline 收尾路径共用）
pub(crate) fn deadline_error_event() -> SseEvent {
    SseEvent::new(
        "error",
        serde_json::json!({
            "type": "error",
            "error": {
                "type": "overloaded_error",
                "message": DEADLINE_MESSAGE
            }
        }),
    )
}

/// 将同一上游 chunk 解码出的多条 SSE 事件合并写入单个 `Bytes` 帧，
/// 消除逐事件 `Vec<Result<Bytes, _>>` 拆分导致的多次 HTTP chunked write 系统调用与堆分配。
fn events_to_merged_bytes(events: Vec<SseEvent>) -> Vec<Result<Bytes, Infallible>> {
    if events.is_empty() {
        return Vec::new();
    }
    let mut buf = Vec::with_capacity(events.len() * 128);
    for event in &events {
        event.write_sse_to(&mut buf);
    }
    vec![Ok(Bytes::from(buf))]
}

/// 创建 SSE 事件流
pub(super) fn create_sse_stream(
    response: reqwest::Response,
    ctx: StreamContext,
    initial_events: Vec<SseEvent>,
    deadline: Option<Instant>,
    // web_search server tool 桥接上下文（None = 非桥接请求，零行为变化；
    // max_uses 提取为 BridgeState，其余字段由续流逻辑消费）
    bridge_ctx: Option<BridgeContext>,
    provider: std::sync::Arc<crate::kiro::provider::KiroProvider>,
) -> impl Stream<Item = Result<Bytes, Infallible>> {
    // 先发送初始事件（合并写入减少 chunked write 次数）
    let initial_stream = stream::iter(events_to_merged_bytes(initial_events));

    // 桥接状态（None = 非桥接请求，unfold 内全部分支短路）：
    // evolution_base 保持 None 惰性初始化（仅真正截获 web_search 时才在 build_continuation_request 中 clone），
    // 消除 99% 未触发搜索的 Claude Code 请求预先深拷贝整包 ConversationState 的 CPU 与内存开销。
    let bridge = bridge_ctx.as_ref().map(|b| BridgeState::new(b.max_uses));

    // 然后处理 Kiro 响应流，同时每25秒发送 ping 保活
    // boxed() 统一 body_stream 类型：in-flight 期间回填的占位流是
    // stream::pending()（具体类型），与 reqwest bytes_stream 的 opaque type
    // 无法直接统一，借 Box<dyn Stream> 擦除为同一类型。
    let body_stream = response.bytes_stream().boxed();
    // 流起点（上游响应头已到达）：读流失败时用于诊断/提示"流已持续多久"
    let stream_started_at = Instant::now();

    // bridge_ctx 与 provider Arc 一并放入 unfold 状态元组：闭包为 FnMut + async move，
    // 环境捕获的 Owned 值无法逐次 move 进 future（E0507/E0373），
    // 改为状态元组内逐轮移入移出。
    // 状态元组第 10 元：进行中的桥接轮（修复③保活用，None = 无轮次执行中）。
    let processing_stream = stream::unfold(
        (body_stream, ctx, EventStreamDecoder::new(), false, interval_at(Instant::now() + Duration::from_secs(PING_INTERVAL_SECS), Duration::from_secs(PING_INTERVAL_SECS)), deadline, bridge, bridge_ctx, provider, None::<InFlightRound>),
        move |(mut body_stream, mut ctx, mut decoder, finished, mut ping_interval, deadline, mut bridge, bridge_ctx, provider, mut round_in_flight)| async move {
            if finished {
                return None;
            }

            // 使用 select! 同时等待数据、桥接轮收割、ping 定时器与全局 deadline。
            // 桥接轮分支以 precondition 条件启用：仅在存在 in-flight 轮时参与竞争。
            // 注意（tokio select! 语义）：precondition 为 false 时 async expression
            // 仍会被求值，但返回的 future 永不被 poll —— expect() 必须放在 async
            // block 体内延迟到 poll 才执行，此处借 round_in_flight.is_some() 守卫。
            // 同时就绪时优先执行截止时间，避免过期的 EOF 或续轮抢先提交成功。
            tokio::select! {
                biased;
                // 全局 deadline：防止上游挂起导致请求永不结束（deadline 为 None 时永不就绪）。
                // in-flight 桥接轮存在时 deadline 触发同样会终止流——先补发本轮配对
                // 结果块再发 error（server_tool_use / web_search_tool_result 必须成对）
                _ = wait_deadline(deadline) => {
                    tracing::error!("流式转发全局超时，强制终止");
                    ctx.fail_request(DEADLINE_MESSAGE);
                    let mut events = if let Some((handle, result_tool_use_id)) =
                        round_in_flight.take()
                    {
                        // 后台任务可能仍在执行，abort 即可（配对块按 Failed(None) 空数组兜底）
                        handle.abort();
                        bridge = Some(bridge.take().unwrap_or_else(|| BridgeState::new(Some(0))));
                        build_web_search_result_events(&mut ctx, &result_tool_use_id, &None)
                    } else {
                        Vec::new()
                    };
                    events.push(deadline_error_event());
                    let bytes = events
                        .into_iter()
                        .map(|e| Ok(Bytes::from(e.to_sse_string())))
                        .collect::<Vec<_>>();
                    Some((stream::iter(bytes), (body_stream, ctx, decoder, true, ping_interval, deadline, bridge, bridge_ctx, provider, round_in_flight)))
                }
                // 桥接轮收割（修复③ v2）：后台任务完成时在此分支同步收割，先发
                // 配对结果块（+失败收尾事件），再把续流换入状态元组。轮次执行期间
                // 此分支的 JoinHandle.await 挂起，ping/deadline 分支照常触发——
                // 桥接轮执行期间下游心跳不中断。注意：阻断 flatten 重入误收尾的
                // 是 spawn 分支换入的 stream::pending() 占位流——已耗尽的流会立即
                // 以 None 就绪被 body 分支抢选，恰恰是必须防住的重入路径，不能删。
                joined = async {
                    // JoinHandle 实现 Future + Unpin，借 Pin::new 按 &mut 轮询：
                    // `.await` 会走 IntoFuture::into_future 按值取 receiver，
                    // 而 async block 每次重入 poll 都会重新求值表达式，
                    // &mut 形态避免 E0507 move（precondition 守卫保证 Some）。
                    std::pin::Pin::new(
                        &mut round_in_flight
                            .as_mut()
                            .expect("precondition 守卫保证 in-flight 轮存在")
                            .0,
                    )
                    .await
                }, if round_in_flight.is_some() => {
                    let (_handle, result_tool_use_id) = round_in_flight.take().expect("precondition 守卫保证存在");
                    let (new_bridge, outcome) = match joined {
                        Ok(pair) => pair,
                        Err(e) => {
                            // 后台任务 panic：按 Failed 收尾（结果块为空数组）
                            tracing::error!("web_search 桥接轮后台任务异常: {}", e);
                            (
                                bridge
                                    .take()
                                    .unwrap_or_else(|| BridgeState::new(Some(0))),
                                BridgeRoundOutcome::Failed(None),
                            )
                        }
                    };
                    bridge = Some(new_bridge);
                    let harvest = harvest_bridge_round(outcome, &result_tool_use_id, &mut ctx);
                    let bytes = events_to_merged_bytes(harvest.events);
                    // 显式 return：分支体内提前返回流产物，与下方各分支同构
                    #[allow(clippy::needless_return)]
                    return Some((
                        stream::iter(bytes),
                        (
                            harvest.new_body_stream.bytes_stream().boxed(),
                            ctx,
                            harvest.new_decoder,
                            harvest.finished,
                            ping_interval,
                            deadline,
                            bridge,
                            bridge_ctx,
                            provider,
                            None,
                        ),
                    ));
                }
                // 发送 ping 保活
                _ = ping_interval.tick() => {
                    tracing::trace!("发送 ping 保活事件");
                    let bytes: Vec<Result<Bytes, Infallible>> = vec![Ok(create_ping_sse())];
                    Some((stream::iter(bytes), (body_stream, ctx, decoder, false, ping_interval, deadline, bridge, bridge_ctx, provider, round_in_flight)))
                }
                // 处理数据流
                chunk_result = body_stream.next() => {
                    match chunk_result {
                        Some(Ok(chunk)) => {
                            // 解码事件
                            let mut finished = false;
                            let mut events = Vec::new();
                            for result in decoder.decode_chunk(&chunk) {
                                match result {
                                    Ok(frame) => match Event::from_frame(frame) {
                                        Ok(event) => {
                                            if event.failure_message().is_some() {
                                                events.extend(ctx.process_kiro_event(&event));
                                                finished = true;
                                                break;
                                            }
                                            // 桥接截获优先：web_search toolUse 不透传为
                                            // 普通 tool_use SSE，改为客户端可见性块（D4/D8）
                                            let (consumed, mut bridge_events) =
                                                bridge_handle_event(&mut ctx, &mut bridge, &event);
                                            // 首字埋点：按「本帧是否产出客户端可见的 SSE 事件」
                                            // 判定，而非按事件变体名 —— 桥接截获同样会产出可见性块
                                            // （bridge.rs build_web_search_visibility_events），
                                            // 而空 content / thinking 关闭的 ReasoningContent 等
                                            // 早退分支返回空事件，客户端零输出不应计首字；
                                            // Metering/ContextUsage 等元信息帧天然产出空事件，
                                            // keepalive 是 SSE 层合成事件，同样不走此处
                                            if !bridge_events.is_empty() {
                                                ctx.mark_first_token();
                                            }
                                            if !consumed {
                                                let sse_events = ctx.process_kiro_event(&event);
                                                if !sse_events.is_empty() {
                                                    ctx.mark_first_token();
                                                }
                                                bridge_events.extend(sse_events);
                                            }
                                            events.extend(bridge_events);
                                            if ctx.invalid_tool_input {
                                                finished = true;
                                                break;
                                            }
                                        }
                                        Err(e) => {
                                            tracing::warn!(
                                                "事件帧解析失败，帧内容被丢弃: {}",
                                                e
                                            );
                                        }
                                    },
                                    Err(e @ (ParseError::TooManyErrors { .. } | ParseError::BufferOverflow { .. })) => {
                                        tracing::error!(%e, "上游 EventStream 解码终止");
                                        ctx.fail_request(&format!("Upstream EventStream decoder failed: {e}"));
                                        events.push(stream_interrupted_error_event_after(stream_started_at.elapsed()));
                                        finished = true;
                                        break;
                                    }
                                    Err(e) => {
                                        tracing::warn!("解码事件失败: {}", e);
                                    }
                                }
                            }

                            // 合并为单帧 SSE 字节流下发（减少小包写 syscall 与堆分配）
                            let bytes = events_to_merged_bytes(events);

                            Some((stream::iter(bytes), (body_stream, ctx, decoder, finished, ping_interval, deadline, bridge, bridge_ctx, provider, round_in_flight)))
                        }
                        Some(Err(e)) => {
                            let e = e.without_url();
                            tracing::error!(
                                error = ?e,
                                is_timeout = e.is_timeout(),
                                is_body = e.is_body(),
                                is_decode = e.is_decode(),
                                stream_elapsed_secs = stream_started_at.elapsed().as_secs(),
                                "读取响应流失败"
                            );
                            let elapsed = stream_started_at.elapsed();
                            ctx.fail_request(&format!(
                                "Upstream stream interrupted after {}s: {}",
                                elapsed.as_secs(), e
                            ));
                            let final_events = vec![stream_interrupted_error_event_after(elapsed)];
                            let bytes = events_to_merged_bytes(final_events);
                            Some((stream::iter(bytes), (body_stream, ctx, decoder, true, ping_interval, deadline, bridge, bridge_ctx, provider, round_in_flight)))
                        }
                        None => {
                            // 本轮完整结束后才允许派发搜索或提交成功记账。
                            let error_event = match decoder.finish_eof() {
                                Err(error) => {
                                    tracing::warn!(%error, "上游 EventStream 在帧中途结束");
                                    ctx.fail_request(&format!("Upstream EventStream ended prematurely: {error}"));
                                    Some(stream_interrupted_error_event_after(stream_started_at.elapsed()))
                                }
                                Ok(()) => ctx.unfinished_tool_error(
                                    bridge.as_ref().is_some_and(BridgeState::has_unfinished_search)
                                ),
                            };
                            if let Some(error) = error_event {
                                let bytes = events_to_merged_bytes(vec![error]);
                                return Some((stream::iter(bytes), (body_stream, ctx, decoder, true, ping_interval, deadline, bridge, bridge_ctx, provider, round_in_flight)));
                            }
                            // 桥接态（存在待执行搜索且无 in-flight 轮）→ spawn 后台
                            // 桥接轮（修复③ v2），JoinHandle 存入状态元组第 10 元，
                            // 由 select! 的条件分支收割；剩余 pending 在续流自然结束
                            // 后经本分支继续 drain 执行。最终收尾
                            // （generate_final_events 含 message_stop）由桥接在全部
                            // 轮次结束后统一执行一次。D4：上游错误/空响应兜底不触发
                            // 续请求（bridge.pending 为空）。
                            // in-flight 守卫：已有轮次执行中时本分支不可再 spawn
                            // （一个 unfold 状态同一时刻至多一轮桥接；耗尽的
                            // body_stream 在 in-flight 期间也不会再以 None 就绪
                            // 进入本分支——它已被替换为永不就绪的占位流）。
                            if let Some(mut state) =
                                bridge.take().filter(|b| !b.pending.is_empty()).filter(|_| round_in_flight.is_none())
                            {
                                let pending = state.pending.pop_front().unwrap();
                                let round_bridge_ctx = bridge_ctx
                                    .as_ref()
                                    .expect("桥接态下 bridge_ctx 必然存在")
                                    .clone();
                                let result_tool_use_id = pending.tool_use_id.clone();

                                // 修复③ v2：桥接轮 spawn 后台执行，handle 连同本轮
                                // tool_use_id 存入状态元组第 10 元，由 select! 条件
                                // 分支收割（执行期间 ping/deadline 分支照常触发）。
                                // bridge 按值移入任务（owned 变体带回更新后的状态）。
                                // 耗尽的 body_stream 同步换为永不就绪占位流：in-flight
                                // 期间 body 分支不得以 None 就绪被 select 抢选——
                                // 否则 flatten 重入 unfold 会误走收尾路径、丢桥接结果
                                // （CRITICAL 修复点）。
                                // 在发起下一轮桥接续请求之前先结算本轮 credits，
                                // 避免本轮已触线的账号继续承接续轮请求
                                ctx.flush_current_round_credits();
                                let provider_for_round = provider.clone();
                                let handle = AbortOnDropJoinHandle::new(tokio::spawn(
                                    bridge_execute_round_owned(
                                        provider_for_round,
                                        round_bridge_ctx.clone(),
                                        state,
                                        pending,
                                        deadline,
                                    ),
                                ));
                                return Some((
                                    stream::iter(Vec::<Result<Bytes, Infallible>>::new()),
                                    (
                                        // 耗尽的 body_stream 不再回填：in-flight
                                        // 期间换入永不就绪占位流，防止 body 分支
                                        // 以 None 就绪被 select 抢选（flatten 重入
                                        // 会误走收尾路径丢桥接结果，CRITICAL 修复）
                                        stream::pending().boxed(),
                                        ctx,
                                        decoder,
                                        false,
                                        ping_interval,
                                        deadline,
                                        bridge,
                                        Some(round_bridge_ctx),
                                        provider,
                                        Some((handle, result_tool_use_id)),
                                    ),
                                ));
                            }

                            // 非桥接态（或桥接无待执行搜索）→ 现有收尾路径
                            let mut out_events = ctx.flush_echo_before_eof();
                            if !out_events.is_empty() {
                                ctx.mark_first_token();
                            }
                            // 仅因输出触达长度上限（max_tokens）而无内容的响应不是空响应失败，按正常收尾
                            if ctx.is_empty_response()
                                && ctx.state_manager.get_stop_reason() != "max_tokens"
                            {
                                let oversized = ctx.empty_response_is_oversized_context();
                                tracing::warn!(
                                    oversized_context = oversized,
                                    est_input_tokens = ctx.input_tokens,
                                    "上游返回空响应（无任何内容事件），补发 error 事件"
                                );
                                if oversized {
                                    ctx.fail_request("Upstream returned an empty response (oversized context)");
                                    out_events.push(empty_response_error_event(true));
                                } else {
                                    ctx.fail_request("Upstream returned an empty response");
                                    out_events.push(empty_response_error_event(false));
                                }
                            } else {
                                out_events.extend(ctx.generate_final_events());
                            }
                            let bytes = events_to_merged_bytes(out_events);
                            Some((stream::iter(bytes), (body_stream, ctx, decoder, true, ping_interval, deadline, bridge, bridge_ctx, provider, round_in_flight)))
                        }
                    }
                }
            }
        },
    )
    .flatten();

    initial_stream.chain(processing_stream)
}

#[cfg(test)]
mod decoder_tests {
    use super::*;
    use crate::kiro::provider::KiroProvider;
    use crate::kiro::token_manager::MultiTokenManager;
    use std::sync::Arc;

    #[tokio::test]
    async fn stopped_decoder_ends_partial_sse_with_error() {
        let manager = MultiTokenManager::new(
            Default::default(),
            vec![Default::default()],
            None,
            None,
            false,
        )
        .unwrap();
        let provider = Arc::new(KiroProvider::new(Arc::new(manager)));
        let mut ctx = StreamContext::new_with_thinking("model", 1, false);
        let mut events = ctx.generate_initial_events();
        events.extend(ctx.process_assistant_response("partial"));
        let upstream = http::Response::new(reqwest::Body::from(vec![0; 32])).into();
        let stream = create_sse_stream(upstream, ctx, events, None, None, provider);
        let body = axum::body::to_bytes(Body::from_stream(stream), 64 * 1024)
            .await
            .unwrap();
        let body = std::str::from_utf8(&body).unwrap();
        assert!(body.contains("partial"));
        assert!(body.contains("event: error"));
        assert!(!body.contains("event: message_stop"));
    }

    #[tokio::test]
    async fn length_limit_only_response_ends_with_max_tokens_not_error() {
        use crate::perf_bench::build_typed_event_stream_frame;

        let manager = MultiTokenManager::new(
            Default::default(),
            vec![Default::default()],
            None,
            None,
            false,
        )
        .unwrap();
        let provider = Arc::new(KiroProvider::new(Arc::new(manager)));
        let mut ctx = StreamContext::new_with_thinking("model", 1, false);
        let events = ctx.generate_initial_events();
        let frame = build_typed_event_stream_frame(
            "exception",
            ":exception-type",
            "ContentLengthExceededException",
            b"too long",
        );
        let upstream = http::Response::new(reqwest::Body::from(frame)).into();
        let stream = create_sse_stream(upstream, ctx, events, None, None, provider);
        let body = axum::body::to_bytes(Body::from_stream(stream), 64 * 1024)
            .await
            .unwrap();
        let body = std::str::from_utf8(&body).unwrap();
        assert!(!body.contains("event: error"), "{body}");
        assert!(body.contains("\"stop_reason\":\"max_tokens\""), "{body}");
        assert!(body.contains("event: message_stop"), "{body}");
    }
}
