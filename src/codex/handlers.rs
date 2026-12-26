// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Codex 路径的三个对外端点：/v1/messages（Anthropic）、/v1/chat/completions、/v1/responses。
//! 三者共用同一条执行链：规整请求 → 账号池发送 → 翻译响应 → 记账。

use std::sync::Arc;
use std::time::Instant;

use axum::Json;
use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::service::{CodexService, SendError};
use super::sse::{StreamOutcome, Translator, collect_final, sse_event, stream_response};
use super::upstream::{TokenUsage, derive_session_id, prepare_body};
use super::{anthropic, chat};
use crate::anthropic::middleware::AppState;
use crate::anthropic::types::{ApiProtocol, ErrorResponse};
use crate::model::usage::RecordOptions;
use crate::openai::error::error_response;

/// 客户端使用的协议，决定错误体与记账口径
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Anthropic,
    Chat,
    Responses,
}

impl Dialect {
    fn protocol(self) -> ApiProtocol {
        match self {
            Self::Anthropic => ApiProtocol::Anthropic,
            Self::Chat | Self::Responses => ApiProtocol::OpenAi,
        }
    }

    fn error(self, status: StatusCode, kind: &str, message: String) -> Response {
        match self {
            Self::Anthropic => (status, Json(ErrorResponse::new(kind, message))).into_response(),
            Self::Chat | Self::Responses => error_response(status, kind, message, None),
        }
    }
}

/// 一次请求的调用方上下文
pub struct Caller {
    pub state: AppState,
    pub svc: Arc<CodexService>,
    pub api_key_id: u32,
    pub bound_codex_ids: Vec<u64>,
    pub client_ip: Option<String>,
    pub user_agent: Option<String>,
}

impl Caller {
    pub fn new(
        state: AppState,
        svc: Arc<CodexService>,
        identity: Option<crate::anthropic::middleware::ApiKeyContext>,
        headers: &HeaderMap,
        addr: &std::net::SocketAddr,
    ) -> Self {
        if let Some(rpm) = &state.rpm_tracker {
            rpm.record_request(identity.as_ref().map(|c| c.id));
        }
        Self {
            client_ip: crate::anthropic::handlers::extract_client_ip(headers, Some(addr)),
            user_agent: crate::anthropic::handlers::extract_user_agent(headers),
            state,
            svc,
            api_key_id: identity.as_ref().map_or(0, |c| c.id),
            bound_codex_ids: identity.and_then(|c| c.bound_codex_ids).unwrap_or_default(),
        }
    }
}

const SESSION_HEADERS: [&str; 4] = [
    "x-session-id",
    "x-conversation-id",
    "session-id",
    "session_id",
];

/// 会话标识：客户端声明的 UUID 直接沿用，其他声明值哈希成稳定 UUID，都没有时按首条用户消息派生
fn session_id(
    caller: &Caller,
    model: &str,
    hint: Option<&str>,
    headers: &HeaderMap,
    first_text: &str,
) -> String {
    let explicit = hint.map(str::to_string).or_else(|| {
        SESSION_HEADERS
            .iter()
            .find_map(|name| headers.get(*name)?.to_str().ok().map(str::to_string))
    });
    match explicit.filter(|s| !s.is_empty()) {
        Some(id) if uuid::Uuid::parse_str(&id).is_ok() => id,
        Some(id) => derive_session_id(caller.api_key_id, "", &id),
        None => derive_session_id(caller.api_key_id, model, first_text),
    }
}

/// 取上游错误体里的可读信息
fn upstream_message(body: &str) -> String {
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    let message = parsed.as_ref().and_then(|v| {
        v["error"]["message"]
            .as_str()
            .or(v["detail"].as_str())
            .or(v["message"].as_str())
            .map(str::to_string)
    });
    message.unwrap_or_else(|| body.trim().chars().take(500).collect())
}

fn send_error(dialect: Dialect, err: SendError) -> Response {
    let (status, kind, message) = match err {
        SendError::Blocked => (
            StatusCode::SERVICE_UNAVAILABLE,
            "api_error",
            "Request blocked by local policy".to_string(),
        ),
        SendError::NoAccount => (
            StatusCode::SERVICE_UNAVAILABLE,
            "overloaded_error",
            "No available Codex account (all accounts are disabled, rate limited or unauthorized)"
                .to_string(),
        ),
        SendError::Transport(message) => (StatusCode::BAD_GATEWAY, "api_error", message),
        SendError::Rejected { status, body } => {
            let message = upstream_message(&body);
            match status.as_u16() {
                400 | 404 | 413 | 422 => (status, "invalid_request_error", message),
                429 => (status, "rate_limit_error", message),
                _ => (StatusCode::BAD_GATEWAY, "api_error", message),
            }
        }
    };
    dialect.error(status, kind, message)
}

fn sse_response(body: Body) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .header("x-accel-buffering", "no")
        .body(body)
        .expect("静态响应头合法")
}

struct Finished {
    request: crate::model::usage::CodexRequest,
    account_label: String,
    model: String,
    effort: Option<String>,
    usage: TokenUsage,
    first_token_ms: Option<u64>,
    started: Instant,
    is_stream: bool,
    error: Option<String>,
    /// 客户端中途取消：不计账号失败，也不写用量
    client_aborted: bool,
}

/// 记账：账号统计 + API Key 用量
fn finish(caller: &Caller, dialect: Dialect, done: Finished) {
    if done.client_aborted && done.error.is_none() {
        return;
    }
    if let Some(error) = &done.error {
        caller
            .svc
            .store
            .record_error(done.request.account.id, error);
        return;
    }
    caller
        .svc
        .store
        .record_success(done.request.account.id, done.usage.input, done.usage.output);
    if let Some(tracker) = &caller.state.usage_tracker {
        tracker.record(
            caller.api_key_id,
            done.model,
            done.usage.input as i32,
            done.usage.output as i32,
            RecordOptions {
                codex_account_label: Some(done.account_label),
                codex: Some(done.request),
                thinking_token_count: Some(i32::try_from(done.usage.reasoning).unwrap_or(i32::MAX)),
                client_ip: caller.client_ip.clone(),
                cache_read_input_tokens: Some(done.usage.cached as i32),
                effort: done.effort,
                first_token_ms: done.first_token_ms,
                duration_ms: Some(done.started.elapsed().as_millis() as u64),
                is_stream: Some(done.is_stream),
                user_agent: caller.user_agent.clone(),
                protocol: Some(dialect.protocol().as_str().to_string()),
                ..Default::default()
            },
        );
    }
}

/// 一次请求的协议无关描述
struct Job {
    dialect: Dialect,
    body: Value,
    model: String,
    session: String,
    stream: bool,
}

/// 把上游响应翻译后返回给客户端
async fn execute<T: Translator>(
    caller: Caller,
    job: Job,
    translator: T,
    build: impl FnOnce(&Value) -> Value,
) -> Response {
    let Job {
        dialect,
        mut body,
        model,
        session,
        stream,
    } = job;
    // Codex 直连不经过隐私脱敏链：开关开启时拒绝转发，避免密钥 / 个人信息原文外发
    if crate::redact::Scope::current().any() {
        tracing::error!("隐私脱敏已开启，但 Codex 直连路径尚不支持脱敏，拒绝转发请求");
        return dialect.error(
            StatusCode::SERVICE_UNAVAILABLE,
            "api_error",
            "Privacy redaction is enabled but not supported for Codex models; request was not forwarded"
                .into(),
        );
    }
    prepare_body(&mut body, &session);
    let effort = body["reasoning"]["effort"].as_str().map(str::to_string);
    let started = Instant::now();
    let upstream = match caller
        .svc
        .send(&body, &session, &caller.bound_codex_ids)
        .await
    {
        Ok(upstream) => upstream,
        Err(err) => return send_error(dialect, err),
    };
    let request = upstream.usage;
    let account_label = upstream.account_label;

    if stream {
        let body = stream_response(
            upstream.response,
            translator,
            started,
            move |outcome: StreamOutcome| {
                finish(
                    &caller,
                    dialect,
                    Finished {
                        request,
                        account_label,
                        model,
                        effort,
                        usage: outcome.usage,
                        first_token_ms: outcome.first_token_ms,
                        started,
                        is_stream: true,
                        error: outcome.error,
                        client_aborted: outcome.client_aborted,
                    },
                );
            },
        );
        return sse_response(body);
    }

    match collect_final(upstream.response).await {
        Ok(done) => {
            let usage = TokenUsage::from_response_usage(&done.response["usage"]);
            let payload = build(&done.response);
            finish(
                &caller,
                dialect,
                Finished {
                    request,
                    account_label,
                    model,
                    effort,
                    usage,
                    first_token_ms: None,
                    started,
                    is_stream: false,
                    error: None,
                    client_aborted: false,
                },
            );
            Json(payload).into_response()
        }
        Err(message) => {
            finish(
                &caller,
                dialect,
                Finished {
                    request,
                    account_label,
                    model,
                    effort,
                    usage: TokenUsage::default(),
                    first_token_ms: None,
                    started,
                    is_stream: false,
                    error: Some(message.clone()),
                    client_aborted: false,
                },
            );
            dialect.error(StatusCode::BAD_GATEWAY, "api_error", message)
        }
    }
}

fn bad_request(dialect: Dialect, message: String) -> Response {
    dialect.error(StatusCode::BAD_REQUEST, "invalid_request_error", message)
}

fn parse(dialect: Dialect, body: &[u8]) -> Result<Value, Box<Response>> {
    serde_json::from_slice(body).map_err(|e| {
        Box::new(bad_request(
            dialect,
            format!("Request body is not valid JSON: {e}"),
        ))
    })
}

/// POST /v1/messages 与 /cc/v1/messages
pub async fn messages(caller: Caller, headers: &HeaderMap, body: &[u8]) -> Response {
    let dialect = Dialect::Anthropic;
    let req = match parse(dialect, body) {
        Ok(v) => v,
        Err(resp) => return *resp,
    };
    // 与 Kiro 链路一致：默认拦截 Claude Code 的输入建议请求，不转发、不消耗 Codex 额度
    if !caller
        .state
        .forward_suggestion_mode
        .load(std::sync::atomic::Ordering::Relaxed)
        && crate::anthropic::handlers::is_suggestion_mode_json(&req)
    {
        tracing::info!("拦截 Suggestion Mode 输入建议请求，返回空响应（不转发 Codex）");
        return crate::anthropic::handlers::suggestion_mode_response(
            req["stream"].as_bool().unwrap_or(false),
            req["model"].as_str().unwrap_or_default(),
        );
    }
    let converted = match anthropic::convert_request(&req, headers) {
        Ok(c) => c,
        Err(message) => return bad_request(dialect, message),
    };
    tracing::info!(model = %converted.model, stream = converted.stream, "Received Codex POST /v1/messages request");
    let session = session_id(
        &caller,
        &converted.model,
        converted.session_hint.as_deref(),
        headers,
        &converted.first_user_text,
    );
    let model = converted.model.clone();
    // 思考文本化仅对 Claude Code 客户端生效，与 Kiro 链路口径一致
    let thinking_text = crate::anthropic::stream::thinking_as_text_enabled()
        .then(|| crate::anthropic::stream::thinking_text_style(headers))
        .flatten();
    let collapse = crate::anthropic::stream::thinking_collapse_enabled();
    let include_api_sources = crate::anthropic::wants_model_driven_search(headers);
    execute(
        caller,
        Job {
            dialect,
            body: converted.body,
            model: converted.model.clone(),
            session,
            stream: converted.stream,
        },
        anthropic::AnthropicStream::new(&model)
            .with_thinking_text(thinking_text, collapse)
            .with_api_sources(include_api_sources),
        move |response| anthropic::build_message(response, &model, include_api_sources),
    )
    .await
}

/// POST /v1/chat/completions
pub async fn chat_completions(caller: Caller, headers: &HeaderMap, body: &[u8]) -> Response {
    let dialect = Dialect::Chat;
    let req = match parse(dialect, body) {
        Ok(v) => v,
        Err(resp) => return *resp,
    };
    let converted = match chat::convert_request(&req) {
        Ok(c) => c,
        Err(message) => return bad_request(dialect, message),
    };
    tracing::info!(model = %converted.model, stream = converted.stream, "Received Codex POST /v1/chat/completions request");
    let session = session_id(
        &caller,
        &converted.model,
        converted.session_hint.as_deref(),
        headers,
        &converted.first_user_text,
    );
    let model = converted.model.clone();
    execute(
        caller,
        Job {
            dialect,
            body: converted.body,
            model: converted.model.clone(),
            session,
            stream: converted.stream,
        },
        chat::ChatStream::new(&model, converted.include_usage),
        move |response| chat::build_completion(response, &model),
    )
    .await
}

/// 原样转发 Responses 事件，只做用量与终态跟踪
struct PassThrough {
    usage: TokenUsage,
    terminated: bool,
}

impl Translator for PassThrough {
    fn on_event(&mut self, event: &Value) -> Vec<String> {
        let kind = event["type"].as_str().unwrap_or_default();
        if matches!(kind, "response.completed" | "response.incomplete") {
            self.usage = TokenUsage::from_response_usage(&event["response"]["usage"]);
        }
        if matches!(
            kind,
            "response.completed" | "response.incomplete" | "response.failed" | "error"
        ) {
            self.terminated = true;
        }
        vec![sse_event(kind, event)]
    }

    fn finish(&mut self, error: Option<&str>) -> Vec<String> {
        match error {
            Some(message) if !self.terminated => vec![sse_event(
                "response.failed",
                &json!({"type": "response.failed", "response": {
                    "status": "failed",
                    "error": {"code": "upstream_error", "message": message},
                }}),
            )],
            _ => Vec::new(),
        }
    }

    fn usage(&self) -> TokenUsage {
        self.usage
    }

    fn terminated(&self) -> bool {
        self.terminated
    }
}

/// POST /v1/responses
pub async fn responses(caller: Caller, headers: &HeaderMap, body: &[u8]) -> Response {
    let dialect = Dialect::Responses;
    let req = match parse(dialect, body) {
        Ok(v) => v,
        Err(resp) => return *resp,
    };
    let Some(model) = req["model"]
        .as_str()
        .filter(|m| !m.is_empty())
        .map(str::to_string)
    else {
        return bad_request(dialect, "model is required".into());
    };
    let stream = req["stream"].as_bool().unwrap_or(false);
    tracing::info!(model = %model, stream, "Received Codex POST /v1/responses request");
    let first_text = first_input_text(&req["input"]);
    let session = session_id(
        &caller,
        &model,
        req["prompt_cache_key"].as_str(),
        headers,
        &first_text,
    );
    execute(
        caller,
        Job {
            dialect,
            body: req,
            model,
            session,
            stream,
        },
        PassThrough {
            usage: TokenUsage::default(),
            terminated: false,
        },
        Value::clone,
    )
    .await
}

/// Responses `input`（字符串或消息数组）里第一条用户文本
fn first_input_text(input: &Value) -> String {
    match input {
        Value::String(text) => text.clone(),
        Value::Array(items) => items
            .iter()
            .find(|item| item["role"] == "user")
            .map(|item| match &item["content"] {
                Value::String(text) => text.clone(),
                Value::Array(parts) => parts
                    .iter()
                    .filter_map(|p| p["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => String::new(),
            })
            .unwrap_or_default(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upstream_message_prefers_structured_fields_then_raw_text() {
        assert_eq!(upstream_message(r#"{"error":{"message":"nope"}}"#), "nope");
        assert_eq!(upstream_message(r#"{"detail":"bad model"}"#), "bad model");
        assert_eq!(upstream_message("  plain  "), "plain");
    }

    #[test]
    fn passthrough_tracks_usage_and_reports_truncation() {
        let mut t = PassThrough {
            usage: TokenUsage::default(),
            terminated: false,
        };
        let out = t.on_event(&json!({"type": "response.output_text.delta", "delta": "x"}));
        assert!(out[0].starts_with("event: response.output_text.delta\ndata: "));
        assert!(!t.terminated());
        t.on_event(&json!({"type": "response.completed", "response": {"usage": {"input_tokens": 3, "output_tokens": 4}}}));
        assert!(t.terminated());
        assert_eq!((t.usage().input, t.usage().output), (3, 4));
        assert!(t.finish(Some("x")).is_empty());

        let mut cut = PassThrough {
            usage: TokenUsage::default(),
            terminated: false,
        };
        assert!(cut.finish(Some("中断"))[0].contains("response.failed"));
    }

    #[test]
    fn first_text_handles_string_and_message_inputs() {
        assert_eq!(first_input_text(&json!("hi")), "hi");
        let input = json!([{"role": "developer", "content": "x"}, {"role": "user", "content": [{"text": "a"}, {"text": "b"}]}]);
        assert_eq!(first_input_text(&input), "a\nb");
    }

    #[test]
    fn upstream_failures_map_to_client_visible_statuses() {
        let resp = send_error(
            Dialect::Chat,
            SendError::Rejected {
                status: StatusCode::UNAUTHORIZED,
                body: "{}".into(),
            },
        );
        assert_eq!(
            resp.status(),
            StatusCode::BAD_GATEWAY,
            "上游 401 不能冒充客户端密钥错误"
        );
        let resp = send_error(
            Dialect::Anthropic,
            SendError::Rejected {
                status: StatusCode::TOO_MANY_REQUESTS,
                body: "{}".into(),
            },
        );
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            send_error(Dialect::Responses, SendError::NoAccount).status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
}
