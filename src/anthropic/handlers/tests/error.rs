// Copyright (c) 2026 Harllan He. Licensed under MIT.
// 错误映射与辅助函数测试（自 handlers/tests.rs 拆出，纯代码搬移）
#[cfg(test)]
mod tests {

    use super::super::super::error::map_provider_error_with_context;
    use super::super::super::helpers::resolve_thinking_enabled;

    use super::super::super::nonstream::build_non_stream_content;
    use super::super::super::stream::{
        stream_interrupted_error_event, stream_interrupted_error_event_after, wait_deadline,
    };

    use crate::anthropic::types::Thinking;
    use crate::kiro::provider::InputTooLong;

    use axum::http::StatusCode;
    use axum::response::Response;
    use serde_json::json;

    use std::time::Duration;
    use tokio::time::Instant;

    #[test]
    fn test_stream_interrupted_error_event_signals_failure_not_success() {
        // 流中断（已有部分内容）必须报错重试，不能是伪装成功的 message_delta/message_stop
        let event = stream_interrupted_error_event();
        assert_eq!(event.event, "error");
        assert_eq!(event.data["type"], "error");
        assert_eq!(event.data["error"]["type"], "overloaded_error");
        assert!(
            event.data["error"]["message"]
                .as_str()
                .unwrap()
                .contains("interrupted"),
            "错误信息应说明是连接中断导致，而非正常结束"
        );
    }

    #[test]
    fn test_stream_interrupted_after_reports_elapsed_without_asserting_cause() {
        // 短流/长流（含 issue #46 的 ~247s）一律：可重试的 overloaded_error + 耗时，
        // 且不断言"时长上限"等未证实的原因
        for secs in [30u64, 247, 361] {
            let event = stream_interrupted_error_event_after(Duration::from_secs(secs));
            assert_eq!(event.event, "error");
            assert_eq!(event.data["error"]["type"], "overloaded_error");
            let msg = event.data["error"]["message"].as_str().unwrap();
            assert!(msg.contains("interrupted"));
            assert!(msg.contains(&format!("after {secs}s")));
            assert!(
                !msg.contains("maximum duration"),
                "不得断言未证实的时长上限"
            );
        }
    }

    async fn response_body_text(resp: Response) -> String {
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        String::from_utf8(body.to_vec()).unwrap()
    }

    async fn routing_error(
        path: &str,
        body: &'static str,
        codex_only: bool,
        status: StatusCode,
    ) -> serde_json::Value {
        use crate::anthropic::{
            handlers::{post_messages, post_messages_cc},
            middleware::{ApiKeyContext, AppState},
        };
        use crate::openai::{post_chat_completions, post_responses};
        use axum::extract::{ConnectInfo, State};

        let state = State(AppState::new());
        let key = Some(axum::Extension(ApiKeyContext {
            id: 1,
            bound_credential_ids: None,
            bound_codex_ids: codex_only.then_some(vec![1]),
        }));
        let addr = ConnectInfo("127.0.0.1:12345".parse().unwrap());
        let headers = Default::default();
        let body = bytes::Bytes::from_static(body.as_bytes());
        let response = match path {
            "messages" => post_messages(state, key, addr, headers, body).await,
            "cc" => post_messages_cc(state, key, addr, headers, body).await,
            "chat" => post_chat_completions(state, key, addr, headers, body).await,
            "responses" => post_responses(state, key, addr, headers, body).await,
            _ => unreachable!(),
        };
        assert_eq!(response.status(), status, "{path}");
        let text = response_body_text(response).await;
        serde_json::from_str::<serde_json::Value>(&text).unwrap()["error"].clone()
    }

    #[tokio::test]
    async fn routing_diagnostics_do_not_log_request_values() {
        use crate::log_capture::LogCapture;
        use tracing_subscriber::prelude::*;

        let capture = LogCapture::new(16);
        let subscriber = tracing_subscriber::registry().with(capture.as_layer());
        let _guard = tracing::subscriber::set_default(subscriber);
        for path in ["messages", "cc"] {
            routing_error(path, r#""a@b.test""#, false, StatusCode::BAD_REQUEST).await;
        }
        let logs = capture.snapshot();
        assert_eq!(
            logs.iter()
                .filter(|e| e.message.contains("[REQ-DIAG]"))
                .count(),
            2
        );
        for entry in logs {
            assert!(!entry.message.contains("a@b.test"));
            assert!(!entry.message.contains("line_prefix="));
        }
    }

    #[tokio::test]
    async fn routing_forbidden_preserves_protocol_errors() {
        for path in ["messages", "cc", "chat", "responses"] {
            for (body, codex_only) in [
                (r#"{"model":"claude-sonnet-4.5"}"#, true),
                (r#"{"model":"gpt-5.5"}"#, false),
            ] {
                let err = routing_error(path, body, codex_only, StatusCode::FORBIDDEN).await;
                if matches!(path, "messages" | "cc") {
                    assert_eq!(err["type"], "permission_error", "{path}");
                } else {
                    assert_eq!(err["type"], "invalid_request_error", "{path}");
                    assert_eq!(err["code"], "permission_denied", "{path}");
                }
            }
        }
    }

    #[tokio::test]
    async fn routing_bad_request_preserves_diagnostics_and_rejects_ambiguous_models() {
        for path in ["messages", "cc", "chat", "responses"] {
            for body in ["{", "{}", r#"{"model":42}"#] {
                let err = routing_error(path, body, false, StatusCode::BAD_REQUEST).await;
                let prefix = if matches!(path, "messages" | "cc") {
                    "Request body could not be parsed:"
                } else if body == "{" {
                    "Request body is not valid JSON:"
                } else {
                    "字段 'model' 缺失或为空"
                };
                assert!(
                    err["message"].as_str().unwrap().starts_with(prefix),
                    "{err}"
                );
            }
            let duplicate = r#"{"model":"a","model":"gpt-5.5"}"#;
            routing_error(path, duplicate, false, StatusCode::BAD_REQUEST).await;
            routing_error(path, "{}", true, StatusCode::BAD_REQUEST).await;
        }
    }

    #[tokio::test]
    async fn system_prompts_preserve_input_limit_errors_without_echo() {
        use crate::model::system_prompts::{ACTIVE, redact_echo};
        ACTIVE
            .scope("private".into(), async {
                for raw in [
                    r#"{"reason":"CONTENT_LENGTH_EXCEEDS_THRESHOLD","message":"private"}"#,
                    r#"{"error":{"message":"Input is too long. private"}}"#,
                ] {
                    assert_eq!(redact_echo(raw), "[redacted]");
                    let err = InputTooLong::from_bad_request(raw).unwrap();
                    let resp = map_provider_error_with_context(err.into(), "claude-sonnet-4", 100);
                    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
                    let text = response_body_text(resp).await;
                    assert!(text.contains("prompt is too long:"));
                    assert!(!text.contains("private"));
                }
            })
            .await;
    }

    #[tokio::test]
    async fn echoed_markers_do_not_override_unrelated_errors() {
        use crate::model::system_prompts::{ACTIVE, redact_echo};
        for marker in ["Input is too long", "CONTENT_LENGTH_EXCEEDS_THRESHOLD"] {
            let raw = json!({"message": "Invalid field", "detail": marker}).to_string();
            assert!(InputTooLong::from_bad_request(&raw).is_none());
            let safe = ACTIVE
                .scope("private".into(), async { redact_echo(&raw).to_owned() })
                .await;
            for body in [raw, safe] {
                let err = anyhow::anyhow!("API 请求失败: 400 Bad Request {body}");
                let resp = map_provider_error_with_context(err, "claude-sonnet-4", 100);
                assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
            }
        }
    }

    #[tokio::test]
    async fn echoed_limit_marker_preserves_throttle_retry_after() {
        let err = crate::kiro::provider::UpstreamThrottled {
            message: "429 Too Many Requests: Input is too long".into(),
            retry_after: Some(Duration::from_secs(7)),
            account_level: true,
        };
        let resp = map_provider_error_with_context(err.into(), "claude-sonnet-4", 100);
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(retry_after_header(&resp), "7");
    }

    #[tokio::test]
    async fn system_prompts_validate_before_search_but_after_suggestions() {
        use crate::anthropic::{
            handlers::{post_messages, post_messages_cc},
            middleware::{ApiKeyContext, AppState},
        };
        use axum::extract::{ConnectInfo, State};
        for (user, expected) in [("query", 400), ("[SUGGESTION MODE] query", 200)] {
            let rpm = std::sync::Arc::new(crate::model::rpm::RpmTracker::new());
            let state = AppState::new().with_rpm_tracker(rpm.clone());
            let identity = axum::Extension(ApiKeyContext {
                id: 7,
                bound_credential_ids: None,
                bound_codex_ids: None,
            });
            let addr = "127.0.0.1:12345".parse().unwrap();
            let body = bytes::Bytes::from(
                json!({
                    "model":"claude-sonnet-4", "max_tokens":1024,
                    "tools":[{"name":"web_search","input_schema":{}}],
                    "messages":[{"role":"system","content":[{"type":"image"}]},
                        {"role":"user","content":user}]
                })
                .to_string(),
            );
            crate::model::system_prompts::ACTIVE
                .scope("new".into(), async {
                    for resp in [
                        post_messages(
                            State(state.clone()),
                            Some(identity.clone()),
                            ConnectInfo(addr),
                            Default::default(),
                            body.clone(),
                        )
                        .await,
                        post_messages_cc(
                            State(state),
                            Some(identity),
                            ConnectInfo(addr),
                            Default::default(),
                            body,
                        )
                        .await,
                    ] {
                        assert_eq!(resp.status(), expected);
                    }
                    let snapshot = rpm.snapshot();
                    let count = if expected == 400 { 2 } else { 0 };
                    assert_eq!(snapshot.global, count);
                    assert_eq!(snapshot.by_api_key.get(&7).copied().unwrap_or(0), count);
                })
                .await;
        }
    }

    #[test]
    fn system_prompts_keep_original_role_index_and_error_order() {
        use crate::anthropic::converter::{ConversionError, replace_system};
        let mut messages = serde_json::from_value(json!([
            {"role":"system","content":"old"},
            {"role":"user","content":"keep"},
            {"role":"unknown","content":"bad"},
            {"role":"system","content":[{"type":"image"}]}
        ]))
        .unwrap();
        assert!(matches!(
            replace_system(&mut None, &mut messages, "new"),
            Err(ConversionError::UnsupportedRole { index: 2 })
        ));
        assert_eq!(messages.len(), 4);
    }

    #[tokio::test]
    async fn system_prompts_count_effective_text_only() {
        use axum::response::IntoResponse;
        async fn count(original: &str) -> String {
            let req = serde_json::from_value(json!({
                "model":"claude-sonnet-4", "system":original,
                "messages":[{"role":"system","content":original},{"role":"user","content":"hi"}]
            }))
            .unwrap();
            let resp = crate::anthropic::handlers::count_tokens(axum::Json(req)).await;
            response_body_text(resp.into_response()).await
        }
        let long = "original ".repeat(120);
        assert_ne!(count("short").await, count(&long).await);
        crate::model::system_prompts::ACTIVE
            .scope("new".into(), async {
                assert_eq!(count("short").await, count(&long).await);
            })
            .await;
    }

    #[tokio::test]
    async fn test_invalid_inline_system_and_roles_return_400_on_both_endpoints() {
        use crate::anthropic::handlers::{post_messages, post_messages_cc};
        use crate::anthropic::middleware::AppState;
        use crate::kiro::model::credentials::KiroCredentials;
        use crate::kiro::provider::KiroProvider;
        use crate::kiro::token_manager::MultiTokenManager;
        use crate::model::config::Config;
        use axum::extract::{ConnectInfo, State};
        use std::sync::Arc;

        // 仅内存凭据，没有 token 或刷新能力；即使误入 provider 也不会请求上游。
        let manager = MultiTokenManager::new(
            Config::default(),
            vec![KiroCredentials::default()],
            None,
            None,
            false,
        )
        .unwrap();
        let state =
            AppState::new().with_kiro_provider_arc(Arc::new(KiroProvider::new(Arc::new(manager))));
        for messages in [
            json!([
                {"role": "user", "content": "task"},
                {"role": "system", "content": [{"type": "image", "text": "PRIVATE_CONTENT"}]}
            ]),
            json!([
                {"role": "user", "content": "task"},
                {"role": "unknown", "content": "PRIVATE_CONTENT"}
            ]),
            json!([{"role": "system", "content": "PRIVATE_CONTENT"}]),
        ] {
            let body = bytes::Bytes::from(
                serde_json::to_vec(&json!({
                    "model": "claude-sonnet-4", "max_tokens": 1024, "messages": messages
                }))
                .unwrap(),
            );
            let address = "127.0.0.1:12345".parse().unwrap();
            let responses = [
                post_messages(
                    State(state.clone()),
                    None,
                    ConnectInfo(address),
                    Default::default(),
                    body.clone(),
                )
                .await,
                post_messages_cc(
                    State(state.clone()),
                    None,
                    ConnectInfo(address),
                    Default::default(),
                    body,
                )
                .await,
            ];
            for response in responses {
                assert_eq!(response.status(), StatusCode::BAD_REQUEST);
                let text = response_body_text(response).await;
                let value: serde_json::Value = serde_json::from_str(&text).unwrap();
                assert_eq!(value["error"]["type"], "invalid_request_error");
                assert!(!text.contains("PRIVATE_CONTENT"));
            }
        }
    }

    #[tokio::test]
    async fn test_map_provider_error_quota_marker_returns_402() {
        let err = anyhow::anyhow!("绑定的账号本月请求额度已用尽（共 1 个）[QUOTA_EXHAUSTED_ALL]");
        let resp = map_provider_error_with_context(err, "claude-sonnet-4-6", 100);
        assert_eq!(resp.status(), StatusCode::PAYMENT_REQUIRED);
    }

    #[tokio::test]
    async fn test_map_provider_error_mixed_marker_and_429_prefers_402() {
        // H2 回归：402 分支必须排在 429 分支之前，混合错误串不能被 429 抢先命中
        let err = anyhow::anyhow!("账号A: 429 Too Many Requests；账号B: [QUOTA_EXHAUSTED_ALL]");
        let resp = map_provider_error_with_context(err, "claude-sonnet-4-6", 100);
        assert_eq!(resp.status(), StatusCode::PAYMENT_REQUIRED);
    }

    #[tokio::test]
    async fn test_map_provider_error_bare_monthly_request_count_does_not_trigger_402() {
        // H1 回归：裸串 "MONTHLY_REQUEST_COUNT" 不再单独触发 402——必须要有
        // describe_unavailable 产出的、已确认"scope 内 100% 耗尽"的机器标记，
        // 否则"单账号耗尽、其余账号可用"的场景会被误判为不可重试
        let err = anyhow::anyhow!("账号 #1 Token 刷新失败，尝试下一个账号: MONTHLY_REQUEST_COUNT");
        let resp = map_provider_error_with_context(err, "claude-sonnet-4-6", 100);
        assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
    }

    #[tokio::test]
    async fn test_map_provider_error_429_without_marker_returns_429() {
        let err = anyhow::anyhow!("上游限流：429 Too Many Requests");
        let resp = map_provider_error_with_context(err, "claude-sonnet-4-6", 100);
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    fn throttled_err(
        retry_after: Option<std::time::Duration>,
        account_level: bool,
    ) -> anyhow::Error {
        anyhow::Error::new(crate::kiro::provider::UpstreamThrottled {
            message: "流式 API 请求失败: 429 Too Many Requests {}".to_string(),
            retry_after,
            account_level,
        })
    }

    fn retry_after_header(resp: &Response) -> &str {
        resp.headers()
            .get(axum::http::header::RETRY_AFTER)
            .unwrap()
            .to_str()
            .unwrap()
    }

    #[tokio::test]
    async fn test_map_provider_error_429_retry_after_passthrough() {
        // 上游提示透传，毫秒向上取整到秒
        let resp = map_provider_error_with_context(
            throttled_err(Some(std::time::Duration::from_millis(1500)), true),
            "claude-sonnet-4-6",
            100,
        );
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(retry_after_header(&resp), "2");

        // 账号级限流无提示：30s
        let resp =
            map_provider_error_with_context(throttled_err(None, true), "claude-sonnet-4-6", 100);
        assert_eq!(retry_after_header(&resp), "30");

        // 非账号级无提示、以及普通 429 文案：保持 5s
        let resp =
            map_provider_error_with_context(throttled_err(None, false), "claude-sonnet-4-6", 100);
        assert_eq!(retry_after_header(&resp), "5");
        let resp = map_provider_error_with_context(
            anyhow::anyhow!("上游限流：429 Too Many Requests"),
            "claude-sonnet-4-6",
            100,
        );
        assert_eq!(retry_after_header(&resp), "5");
    }

    #[tokio::test]
    async fn test_map_provider_error_default_branch_does_not_leak_internal_detail() {
        // M3 回归：502 兜底分支不应把账号池内部细节（数量/禁用原因拆解）
        // 透传给客户端，完整信息只应进 tracing 日志
        let err = anyhow::anyhow!(
            "绑定的账号均不可用（共 3 个：1 个额度用尽，1 个连续认证失败，1 个手动禁用）"
        );
        let resp = map_provider_error_with_context(err, "claude-sonnet-4-6", 100);
        assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
        let text = response_body_text(resp).await;
        assert!(
            !text.contains("额度用尽") && !text.contains("连续认证失败"),
            "502 响应体不应回显内部账号池细节: {}",
            text
        );
    }

    #[tokio::test]
    async fn context_length_never_fabricates_counts() {
        for estimate in [0, 671_653] {
            let err = InputTooLong::from_bad_request("CONTENT_LENGTH_EXCEEDS_THRESHOLD").unwrap();
            let resp = map_provider_error_with_context(err.into(), "claude-opus-5.5", estimate);
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
            let text = response_body_text(resp).await;
            let body: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(body["error"]["type"], "invalid_request_error");
            let message = body["error"]["message"].as_str().unwrap();
            assert!(message.starts_with("prompt is too long:"));
            assert!(!message.contains(|c: char| c.is_ascii_digit()));
            assert!(message.contains("Compact"));
            let out =
                crate::openai::error::convert_error_body(StatusCode::BAD_REQUEST, text.as_bytes());
            assert_eq!(out["error"]["code"], "context_length_exceeded");
        }
    }

    #[tokio::test]
    async fn context_length_preserves_only_valid_upstream_counts() {
        for (raw, counted) in [
            (
                r#"{"error":{"message":"prompt is too long: 1050000 tokens > 1000000 maximum","detail":"private"}}"#,
                true,
            ),
            (
                r#"{"reason":"CONTENT_LENGTH_EXCEEDS_THRESHOLD","message":"private"}"#,
                false,
            ),
            ("Input is too long. private", false),
            (
                r#"{"message":"prompt is too long:1050000 tokens > 1000000 maximum"}"#,
                true,
            ),
            (
                "prompt is too long:   1050000 tokens > 1000000 maximum",
                true,
            ),
            ("prompt is too long:", false),
            ("prompt is too long:   ", false),
            ("prompt is too long: 12 tokens > 1000000 maximum", false),
            ("prompt is too long: 12 tokens > 0 maximum", false),
        ] {
            let err = InputTooLong::from_bad_request(raw).unwrap();
            let resp = map_provider_error_with_context(err.into(), "claude-opus-5.5", 671_653);
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
            let text = response_body_text(resp).await;
            assert!(!text.contains("private") && !text.contains("671653"));
            assert_eq!(text.contains("1050000 tokens > 1000000 maximum"), counted);
            assert_eq!(text.contains("maximum"), counted);
        }
        assert!(InputTooLong::from_bad_request("ContentLengthExceededException").is_none());
        assert!(InputTooLong::from_bad_request(r#"{"message":"Invalid field"}"#).is_none());
    }

    // deadline 为 None 时 wait_deadline 必须永不就绪 —— 这是 /v1 行为零变化的前提：
    // create_sse_stream 的 select! 里该分支等价于不存在。
    #[tokio::test]
    async fn test_wait_deadline_none_never_resolves() {
        let r = tokio::time::timeout(Duration::from_millis(50), wait_deadline(None)).await;
        assert!(r.is_err(), "deadline 为 None 时 wait_deadline 不应就绪");
    }

    #[tokio::test]
    async fn cc_deadline_expires_while_initial_upstream_call_is_pending() {
        use super::super::super::stream::handle_stream_request;
        use crate::anthropic::types::ApiProtocol;
        use crate::kiro::model::credentials::KiroCredentials;
        use crate::kiro::provider::KiroProvider;
        use crate::kiro::token_manager::MultiTokenManager;
        use crate::model::config::Config;
        use std::sync::Arc;

        let credential = KiroCredentials {
            access_token: Some("test-token".into()),
            expires_at: Some((chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339()),
            ..Default::default()
        };
        let manager =
            MultiTokenManager::new(Config::default(), vec![credential], None, None, false).unwrap();
        let id = manager.current_id();
        let provider = Arc::new(KiroProvider::new(Arc::new(manager)));

        // 持有该账号全部并发许可，使首轮 call_api_stream 等待，尚未发起网络请求。
        let semaphore = provider.semaphore_for(id);
        let _permit = semaphore
            .acquire_many(semaphore.available_permits() as u32)
            .await
            .unwrap();
        let deadline = Instant::now() + Duration::from_millis(100);
        let mut request = std::pin::pin!(handle_stream_request(
            provider,
            "{}",
            "claude-sonnet-4",
            1,
            0,
            false,
            None,
            None,
            Default::default(),
            vec![id],
            None,
            Some(deadline),
            false,
            false,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            ApiProtocol::Anthropic,
            crate::redact::Scope {
                secrets: false,
                personal: false,
            },
        ));
        assert!(futures::poll!(&mut request).is_pending());

        let response = tokio::time::timeout(Duration::from_secs(2), request)
            .await
            .expect("首轮建连应在请求的绝对截止时间结束");
        assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
        let body: serde_json::Value =
            serde_json::from_str(&response_body_text(response).await).unwrap();
        assert_eq!(body["error"]["type"], "overloaded_error");
        assert!(
            body["error"]["message"]
                .as_str()
                .unwrap()
                .contains("deadline")
        );
    }

    // deadline 已过期时立即就绪，保证撞线后 select! 当轮即可选中该分支。
    #[tokio::test]
    async fn test_wait_deadline_past_instant_resolves_immediately() {
        let past = Instant::now() - Duration::from_secs(1);
        let r = tokio::time::timeout(Duration::from_millis(50), wait_deadline(Some(past))).await;
        assert!(r.is_ok(), "deadline 已过期时 wait_deadline 应立即就绪");
    }

    /// 非流式 content 组装：块顺序 thinking → text → tool_use；
    /// 只有 thinking 的退化响应补占位空格并回报 thinking_only。
    #[test]
    fn test_build_non_stream_content() {
        // thinking + text：thinking 块在前，可见文本原样保留
        let (content, thinking_only) = build_non_stream_content("推理过程", "最终回答", Vec::new());
        assert!(!thinking_only);
        assert_eq!(content.len(), 2);
        assert_eq!(content[0]["type"], "thinking");
        assert_eq!(content[0]["thinking"], "推理过程");
        assert!(content[0]["signature"].as_str().unwrap().len() >= 100);
        assert_eq!(content[1]["type"], "text");
        assert_eq!(content[1]["text"], "最终回答");

        // 只有 thinking：补一个占位空格 text 块，避免客户端判定空响应
        let (content, thinking_only) = build_non_stream_content("只有推理", "", Vec::new());
        assert!(thinking_only);
        assert_eq!(content.len(), 2);
        assert_eq!(content[0]["type"], "thinking");
        assert_eq!(content[1]["text"], " ");

        // 无 thinking：只有一个 text 块
        let (content, thinking_only) = build_non_stream_content("", "普通回答", Vec::new());
        assert!(!thinking_only);
        assert_eq!(content.len(), 1);
        assert_eq!(content[0]["type"], "text");

        // thinking + tool_use（无可见文本）：不是退化响应，不补占位空格
        let tool = json!({"type": "tool_use", "id": "tu_1", "name": "Read", "input": {}});
        let (content, thinking_only) = build_non_stream_content("推理", "", vec![tool]);
        assert!(!thinking_only);
        assert_eq!(content.len(), 2);
        assert_eq!(content[0]["type"], "thinking");
        assert_eq!(content[1]["type"], "tool_use");
    }

    #[test]
    fn test_resolve_effective_thinking_account_switch_is_final() {
        use super::super::super::helpers::resolve_effective_thinking as r;
        // 开关关闭：即使客户端请求了 thinking 也关闭
        assert!(!r(Some(false), true, true));
        assert!(!r(Some(false), false, true));
        // 开关开启 + 模型支持原生字段：即使客户端未请求也开启
        assert!(r(Some(true), true, false));
        // 开关开启 + 模型不支持强制：退回客户端请求
        assert!(r(Some(true), false, true));
        assert!(!r(Some(true), false, false));
        // 账号不存在：退回客户端请求
        assert!(r(None, true, true));
        assert!(!r(None, true, false));
    }

    #[test]
    fn test_resolve_thinking_enabled_luna_forced_off_even_when_requested() {
        // 收窄后的核心断言：只有 gpt-5.6-luna 即使客户端显式请求了 thinking，也必须
        // 强制返回 false —— 该模型上游恒返回 thinking=0（已知限制），若仍按请求启用，
        // 流式状态机会持续寻找永不出现的 `<thinking>` 标签，导致模型自造的伪标签
        // （<analysis>/<summary>）原样泄漏。
        let thinking = Some(Thinking {
            thinking_type: "adaptive".to_string(),
            budget_tokens: 20000,
        });
        assert!(!resolve_thinking_enabled("gpt-5.6-luna", &thinking));

        let thinking = Some(Thinking {
            thinking_type: "enabled".to_string(),
            budget_tokens: 20000,
        });
        assert!(!resolve_thinking_enabled("gpt-5.6-luna", &thinking));
    }

    #[test]
    fn test_resolve_thinking_enabled_terra_and_sol_respect_client_request() {
        // 范围收窄：terra/sol 没有 luna 那样的 thinking=0 实测依据，不应被一并强制
        // 关闭，恢复原有行为——thinking_enabled 仅取决于客户端是否请求。
        let thinking = Some(Thinking {
            thinking_type: "enabled".to_string(),
            budget_tokens: 20000,
        });
        assert!(resolve_thinking_enabled("gpt-5.6-terra", &thinking));
        assert!(resolve_thinking_enabled("gpt-5.6-sol", &thinking));

        assert!(!resolve_thinking_enabled("gpt-5.6-terra", &None));
        assert!(!resolve_thinking_enabled("gpt-5.6-sol", &None));
    }

    #[test]
    fn test_resolve_thinking_enabled_non_gpt_model_respects_request() {
        // 非 GPT 模型（Claude 系）走既有 Kiro thinking 协议，行为不变：
        // 请求了就启用，没请求就不启用。
        let thinking = Some(Thinking {
            thinking_type: "enabled".to_string(),
            budget_tokens: 20000,
        });
        assert!(resolve_thinking_enabled("claude-sonnet-4", &thinking));

        assert!(!resolve_thinking_enabled("claude-sonnet-4", &None));
    }

    #[test]
    fn test_resolve_thinking_enabled_luna_without_thinking_request() {
        // luna 且客户端未请求 thinking：本就应为 false，确认无 panic 且结果正确。
        assert!(!resolve_thinking_enabled("gpt-5.6-luna", &None));
    }
}
