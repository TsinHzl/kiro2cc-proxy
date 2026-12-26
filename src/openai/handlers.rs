// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! OpenAI 协议端点 handler
//!
//! 每个 handler 都是"翻译 + 转发"的三段式：
//!
//! 1. OpenAI 请求 JSON → Anthropic 请求 JSON
//! 2. 以普通函数调用方式转交 [`crate::anthropic::handlers::post_messages`]，
//!    完整复用其下游链路（多账号故障转移、RPM 计数、用量追踪、prompt cache、限流处理）
//! 3. 把返回的 Anthropic 响应（JSON 或 SSE 流）转回 OpenAI 格式
//!
//! 第 2 步不改动 `post_messages` 的签名或实现——它是 axum handler，同时也是普通 async fn，
//! extractor 参数在这里手动构造即可。代价是请求体多一次序列化往返，换来对下游核心逻辑的零侵入。

use std::net::SocketAddr;

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use futures::StreamExt;
use serde_json::{Value, json};

use crate::anthropic::handlers::post_messages_inner;
use crate::anthropic::middleware::{ApiKeyContext, AppState};

use super::chat_request;
use super::chat_response::{self, ChatStreamConverter};
use super::error;
use super::responses_request;
use super::responses_response::{self, ResponsesStreamConverter};
use super::sse::{SseItem, SseParser};

/// 两种协议的流式转换器共享的形状，让 SSE 包装逻辑只写一遍
trait StreamConverter {
    fn on_event(&mut self, name: &str, data: &Value) -> Vec<String>;
    fn finish(&mut self) -> Vec<String>;
}

impl StreamConverter for ChatStreamConverter {
    fn on_event(&mut self, name: &str, data: &Value) -> Vec<String> {
        ChatStreamConverter::on_event(self, name, data)
    }

    fn finish(&mut self) -> Vec<String> {
        ChatStreamConverter::finish(self)
    }
}

impl StreamConverter for ResponsesStreamConverter {
    fn on_event(&mut self, name: &str, data: &Value) -> Vec<String> {
        ResponsesStreamConverter::on_event(self, name, data)
    }

    fn finish(&mut self) -> Vec<String> {
        ResponsesStreamConverter::finish(self)
    }
}

fn apply_system_preset(body: &mut Value, is_compaction: bool) {
    let Some(text) = crate::model::system_prompts::active() else {
        return;
    };
    let mut system = Vec::new();
    if is_compaction {
        // Responses 转换器将代理生成的压缩指令放在首位。
        system.push(body["system"][0].take());
    }
    system.push(json!({"type":"text", "text":text}));
    body["system"] = Value::Array(system);
}

/// `POST /v1/chat/completions` — OpenAI Chat Completions 协议
pub(crate) async fn post_chat_completions(
    State(state): State<AppState>,
    identity: Option<Extension<ApiKeyContext>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match crate::codex::route(
        &state,
        identity.as_deref(),
        &body,
        crate::anthropic::types::ApiProtocol::OpenAi,
    ) {
        Err(resp) => return *resp,
        Ok(Some(svc)) => {
            let caller =
                crate::codex::Caller::new(state, svc, identity.map(|e| e.0), &headers, &addr);
            return crate::codex::handlers::chat_completions(caller, &headers, &body).await;
        }
        Ok(None) => {}
    }
    let incoming = match parse_json_body(&body) {
        Ok(v) => v,
        Err(response) => return *response,
    };

    let mut converted = match chat_request::convert(&incoming) {
        Ok(c) => c,
        Err(msg) => {
            return error::error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request_error",
                msg,
                None,
            );
        }
    };

    tracing::info!(
        model = %converted.client_model,
        stream = converted.stream,
        "Received POST /v1/chat/completions request"
    );

    let client_model = converted.client_model;
    apply_system_preset(&mut converted.anthropic_body, false);
    let include_usage = converted.include_usage;
    let converter_model = client_model.clone();
    let structured_output = super::is_structured_output_format(incoming.get("response_format"));
    forward_and_wrap(
        state,
        identity,
        addr,
        headers,
        converted.anthropic_body,
        converted.stream,
        structured_output,
        client_model,
        move || Box::new(ChatStreamConverter::new(&converter_model, include_usage)),
        chat_response::convert_non_stream,
    )
    .await
}

/// `POST /v1/responses` — OpenAI Responses 协议（Codex CLI 默认 `wire_api`）
pub(crate) async fn post_responses(
    State(state): State<AppState>,
    identity: Option<Extension<ApiKeyContext>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match crate::codex::route(
        &state,
        identity.as_deref(),
        &body,
        crate::anthropic::types::ApiProtocol::OpenAi,
    ) {
        Err(resp) => return *resp,
        Ok(Some(svc)) => {
            let caller =
                crate::codex::Caller::new(state, svc, identity.map(|e| e.0), &headers, &addr);
            return crate::codex::handlers::responses(caller, &headers, &body).await;
        }
        Ok(None) => {}
    }
    let incoming = match parse_json_body(&body) {
        Ok(v) => v,
        Err(response) => return *response,
    };

    let mut converted = match responses_request::convert(&incoming) {
        Ok(c) => c,
        Err(msg) => {
            // 有状态请求（previous_response_id）在这里就被拒，不产生任何上游请求
            return error::error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request_error",
                msg,
                None,
            );
        }
    };

    tracing::info!(
        model = %converted.client_model,
        stream = converted.stream,
        "Received POST /v1/responses request"
    );

    let client_model = converted.client_model;
    let converter_model = client_model.clone();
    // custom 工具名要同时供流式与非流式转换使用，各持一份（集合很小，克隆成本可忽略）
    let custom_tools = converted.custom_tools;
    let stream_custom_tools = custom_tools.clone();
    // 非默认 namespace 的工具映射，用途同上：响应侧据此还原 function_call 的 namespace 字段
    let namespaced_tools = converted.namespaced_tools;
    let stream_namespaced_tools = namespaced_tools.clone();
    let is_compaction = converted.is_compaction;
    apply_system_preset(&mut converted.anthropic_body, is_compaction);
    let structured_output =
        super::is_structured_output_format(incoming.get("text").and_then(|t| t.get("format")));
    forward_and_wrap(
        state,
        identity,
        addr,
        headers,
        converted.anthropic_body,
        converted.stream,
        structured_output,
        client_model,
        move || {
            if is_compaction {
                Box::new(
                    ResponsesStreamConverter::new_compaction(&converter_model, stream_custom_tools)
                        .with_namespaces(stream_namespaced_tools),
                )
            } else {
                Box::new(
                    ResponsesStreamConverter::new(&converter_model, stream_custom_tools)
                        .with_namespaces(stream_namespaced_tools),
                )
            }
        },
        move |anthropic, model| {
            if is_compaction {
                responses_response::convert_non_stream_compaction(
                    anthropic,
                    model,
                    &custom_tools,
                    &namespaced_tools,
                )
            } else {
                responses_response::convert_non_stream(
                    anthropic,
                    model,
                    &custom_tools,
                    &namespaced_tools,
                )
            }
        },
    )
    .await
}

/// 解析请求体 JSON；失败时给出可直接下发的 400 响应
///
/// Err 变体装箱是为躲开 clippy 的 `result_large_err`：`Response` 体积远大于 `Value`，
/// 直接塞进 `Result` 会让成功路径也背上错误变体的栈开销。
pub(crate) fn parse_json_body(body: &[u8]) -> Result<Value, Box<Response>> {
    serde_json::from_slice(body).map_err(|e| {
        Box::new(error::error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request_error",
            format!("Request body is not valid JSON: {}", e),
            None,
        ))
    })
}

/// 转发到下游并按 `stream` 把响应包成对应的 OpenAI 形态
///
/// 两个端点的差异只在 `make_converter` 与 `convert_non_stream` 两个转换入口，
/// 状态码透传、SSE 判定、非 JSON 响应体兜底完全共用。
#[allow(clippy::too_many_arguments)]
async fn forward_and_wrap(
    state: AppState,
    identity: Option<Extension<ApiKeyContext>>,
    addr: SocketAddr,
    headers: HeaderMap,
    anthropic_body: Value,
    stream: bool,
    structured_output: bool,
    client_model: String,
    make_converter: impl FnOnce() -> Box<dyn StreamConverter + Send>,
    convert_non_stream: impl FnOnce(&Value, &str) -> Value,
) -> Response {
    let upstream = forward_to_anthropic(
        state,
        identity,
        addr,
        headers,
        anthropic_body,
        structured_output,
    )
    .await;

    let (parts, upstream_body) = upstream.into_parts();
    let status = parts.status;

    if !status.is_success() {
        let bytes = read_body(upstream_body).await;
        return (status, Json(error::convert_error_body(status, &bytes))).into_response();
    }

    if stream {
        if is_event_stream(&parts.headers) {
            return stream_openai_response(upstream_body, make_converter());
        }
        // 请求了流式却拿到非 SSE 响应：不静默丢弃，降级为一次性 JSON 并留痕
        tracing::warn!("客户端请求流式但下游返回非 SSE 响应，已降级为非流式返回");
    }

    let bytes = read_body(upstream_body).await;
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(v) => (status, Json(convert_non_stream(&v, &client_model))).into_response(),
        Err(e) => {
            tracing::error!(error = %e, "下游返回的响应体不是合法 JSON");
            error::error_response(
                StatusCode::BAD_GATEWAY,
                "server_error",
                "Upstream returned a malformed response body.",
                None,
            )
        }
    }
}

/// 把 Anthropic 请求体交给下游 handler（按值接管 `anthropic_body` 消除整包深拷贝）
fn forward_to_anthropic(
    state: AppState,
    identity: Option<Extension<ApiKeyContext>>,
    addr: SocketAddr,
    headers: HeaderMap,
    mut anthropic_body: Value,
    structured_output: bool,
) -> impl std::future::Future<Output = Response> + use<> {
    // OpenAI 协议是自动前缀缓存：断点记账开启时原地补顶层自动缓存标记（零克隆）
    if state.breakpoint_cache.is_some() {
        crate::cache::breakpoint::ensure_auto_cache_control(&mut anthropic_body);
    }
    // Value 一定可序列化，unwrap_or_default 只为避免 panic 路径
    let bytes = Bytes::from(serde_json::to_vec(&anthropic_body).unwrap_or_default());
    let mut headers = headers;
    if structured_output {
        // 结构化输出会被客户端直接解析 JSON，通知下游不要追加 credits 汇总行
        headers.insert(
            header::HeaderName::from_static(crate::anthropic::NO_CREDITS_FOOTER_HEADER),
            header::HeaderValue::from_static("1"),
        );
    }
    // 协议显式传 OpenAi：下游仅据此把来源写进用量记录，请求内容不变
    post_messages_inner(
        state,
        identity,
        addr,
        headers,
        bytes,
        crate::anthropic::types::ApiProtocol::OpenAi,
    )
}

fn is_event_stream(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("text/event-stream"))
}

/// 非流式响应体读取上限
///
/// 只有非流式响应与错误响应体走 [`read_body`]（SSE 走流式转发，不经此处），这两类的正常体积
/// 都在几百 KB 以内。给到 64 MiB 是宽松兜底：既不会误伤超长输出，又能在下游异常返回巨大响应体
/// 时避免整体读进内存。
const MAX_RESPONSE_BODY_BYTES: usize = 64 * 1024 * 1024;

/// 读取响应体全部字节；读取失败或超出 [`MAX_RESPONSE_BODY_BYTES`] 时返回空切片
///
/// 返回空切片后调用方走各自的兜底路径（错误体用固定文案、成功体按 JSON 解析失败转 502），
/// 不会 panic。
async fn read_body(body: Body) -> Bytes {
    match axum::body::to_bytes(body, MAX_RESPONSE_BODY_BYTES).await {
        Ok(b) => b,
        Err(e) => {
            tracing::error!(
                error = %e,
                limit = MAX_RESPONSE_BODY_BYTES,
                "读取下游响应体失败（可能超出上限）"
            );
            Bytes::new()
        }
    }
}

/// 把 Anthropic SSE 流包装为 OpenAI SSE 流（具体帧格式由 `converter` 决定）
fn stream_openai_response(body: Body, converter: Box<dyn StreamConverter + Send>) -> Response {
    let parser = SseParser::new();
    let data_stream = body.into_data_stream();

    // 状态用 Option 包裹：返回 None 即终止流
    let out = futures::stream::unfold(Some((data_stream, parser, converter)), |st| async move {
        let (mut ds, mut parser, mut converter) = st?;
        loop {
            match ds.next().await {
                Some(Ok(chunk)) => {
                    let mut buf = String::new();
                    for item in parser.push(&chunk) {
                        let (frames, terminal) = match item {
                            SseItem::Event { name, data } => (
                                converter.on_event(&name, &data),
                                matches!(name.as_str(), "error" | "message_stop"),
                            ),
                            SseItem::Done => (converter.finish(), true),
                        };
                        for frame in frames {
                            buf.push_str(&frame);
                        }
                        if terminal {
                            return Some((Ok(Bytes::from(buf)), None));
                        }
                    }
                    if buf.is_empty() {
                        // 收到上游 ping 保活帧时透传 SSE 注释行，重置反代/客户端读超时，
                        // 避免长思考期间被 Nginx / Cloudflare / ALB 误掐连接。
                        if parser.take_ping_seen() {
                            return Some((
                                Ok::<Bytes, std::convert::Infallible>(Bytes::from_static(
                                    b": keep-alive\n\n",
                                )),
                                Some((ds, parser, converter)),
                            ));
                        }
                        // 本次 chunk 只含半帧，继续等下一块
                        continue;
                    }
                    // 已产生正常数据帧，清除累计 ping 标记
                    let _ = parser.take_ping_seen();
                    return Some((
                        Ok::<Bytes, std::convert::Infallible>(Bytes::from(buf)),
                        Some((ds, parser, converter)),
                    ));
                }
                Some(Err(e)) => {
                    // 传输层中断：下发错误帧收尾，不能伪装成正常结束
                    tracing::warn!(error = %e, "读取下游 SSE 流中断，已下发错误帧终止");
                    let mut buf = String::new();
                    for frame in converter.on_event(
                            "error",
                            &json!({
                                "type": "error",
                                "error": {
                                    "type": "overloaded_error",
                                    "message": "Upstream connection was interrupted before the response finished. Please retry."
                                }
                            }),
                        ) {
                            buf.push_str(&frame);
                        }
                    return Some((Ok(Bytes::from(buf)), None));
                }
                None => {
                    let mut buf = String::new();
                    for item in parser.finish() {
                        if let SseItem::Event { name, data } = item {
                            for frame in converter.on_event(&name, &data) {
                                buf.push_str(&frame);
                            }
                        }
                    }
                    for frame in converter.finish() {
                        buf.push_str(&frame);
                    }
                    if buf.is_empty() {
                        return None;
                    }
                    return Some((Ok(Bytes::from(buf)), None));
                }
            }
        }
    });

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .header(header::CONNECTION, "keep-alive")
        .body(Body::from_stream(out))
        .expect("构造 SSE 响应不会失败")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn system_prompts_replace_openai_instructions_not_tools_or_compaction() {
        crate::model::system_prompts::ACTIVE.scope("preset".into(), async {
            for stream in [true, false] {
                let messages = json!([{"role":"system","content":"original"},
                    {"role":"developer","content":"original"},{"role":"user","content":"hi"}]);
                let mut chat = chat_request::convert(&json!({
                    "model":"gpt-5.6-terra","stream":stream,"messages":messages
                })).unwrap().anthropic_body;
                apply_system_preset(&mut chat, false);
                assert_eq!(chat["system"], json!([{"type":"text","text":"preset"}]));
                for compact in [false, true] {
                    let mut input = messages.as_array().unwrap().clone();
                    input.push(json!({"type":"additional_tools","role":"developer",
                        "tools":[{"type":"function","name":"lookup","parameters":{"type":"object"}}]}));
                    if compact { input.push(json!({"type":"compaction_trigger"})); }
                    let converted = responses_request::convert(&json!({
                        "model":"gpt-5.6-terra","stream":stream,"instructions":"original","input":input
                    })).unwrap();
                    let mut body = converted.anthropic_body;
                    let first = body["system"][0].clone();
                    apply_system_preset(&mut body, converted.is_compaction);
                    assert_eq!(body["tools"][0]["name"], "lookup");
                    assert!(!body.to_string().contains("original"));
                    assert_eq!(body["system"].to_string().matches("preset").count(), 1);
                    if compact { assert_eq!(body["system"][0], first); }
                }
            }
        }).await;
    }

    #[tokio::test]
    async fn upstream_done_releases_body_and_ignores_late_frames() {
        let body = Body::from(
            "data: [DONE]\n\nevent: content_block_delta\ndata: {\"delta\":{\"type\":\"text_delta\",\"text\":\"late\"}}\n\n",
        );
        let response =
            stream_openai_response(body, Box::new(ChatStreamConverter::new("model", false)));
        let wire = read_body(response.into_body()).await;
        let text = std::str::from_utf8(&wire).unwrap();
        assert_eq!(text.matches("[DONE]").count(), 1);
        assert!(text.ends_with("data: [DONE]\n\n"));
        assert!(!text.contains("late"));
    }
}
