// Copyright (c) 2026 Harllan He. Licensed under MIT.
// 非流式桥接与最终事件测试（自 handlers/tests.rs 拆出，纯代码搬移）
#[cfg(test)]
mod tests {

    use super::super::super::nonstream::non_stream_bridge_step;

    use super::super::bridge::tests::bridge_stream_context;

    use crate::kiro::model::events::Event;

    /// 共用两种 Messages 入口的生产 SSE 转发器，回放真正的 AWS 帧与 reqwest 读错误。
    #[tokio::test]
    async fn replay_stream_eof_and_interruption_preserve_accounting() {
        use super::super::super::stream::create_sse_stream;
        use super::super::bridge_test_provider;
        use crate::anthropic::stream::StreamContext;
        use crate::cache::breakpoint::{BreakpointCache, CacheAccounting};
        use crate::model::usage::{RequestGuard, UsageTracker};
        use crate::perf_bench::{build_event_stream_frame, build_typed_event_stream_frame};
        use bytes::Bytes;
        use futures::{TryStreamExt, stream};
        use serde_json::{Value, json};
        use std::sync::Arc;

        let provider = Arc::new(bridge_test_provider());
        #[derive(Clone, Copy)]
        enum Tail {
            Eof,
            TransportError,
            PartialFrame,
            ErrorFrame,
            ExceptionFrame,
            OpenSearch,
            PendingSearch,
        }
        use Tail::*;
        for (input_tokens, reply, tool_stop, tail) in [
            (300_000, "OK", None, Eof),
            (300_000, "", None, TransportError),
            (300_000, "OK", None, TransportError),
            (1, "<", None, Eof),
            (1, "<", Some(true), Eof),
            (1, "", Some(false), Eof),
            (1, "OK", None, PartialFrame),
            (1, "OK", None, ErrorFrame),
            (1, "OK", None, ExceptionFrame),
            (1, "OK", None, OpenSearch),
            (1, "OK", Some(false), PendingSearch),
        ] {
            let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
            std::fs::create_dir_all(&dir).unwrap();
            let tracker = Arc::new(UsageTracker::load(dir.join("usage.json")).unwrap());
            let guard = RequestGuard::new(
                Some(&tracker),
                Some(1),
                "test-model",
                true,
                std::time::Instant::now(),
                None,
                None,
            );
            let cache = Arc::new(BreakpointCache::new(1, None));
            let request = json!({"system": [{"type": "text", "text": "cache this prefix",
                "cache_control": {"type": "ephemeral"}}]});
            let acc = CacheAccounting::from_request(
                &cache,
                request.to_string().into(),
                "test".into(),
                "test-model".into(),
            )
            .await
            .unwrap();
            let mut ctx = StreamContext::new_with_thinking("test-model", input_tokens, false)
                .with_request_guard(guard)
                .with_usage_tracking(Some(tracker.clone()), Some(1), Some(1), None, None)
                .with_cache_accounting(Some(acc));
            let initial = ctx.generate_initial_events();
            let mut chunks = Vec::new();
            if !reply.is_empty() {
                chunks.push(Ok(Bytes::from(build_event_stream_frame(
                    "assistantResponseEvent",
                    &serde_json::to_vec(&json!({"content": reply})).unwrap(),
                ))));
            }
            if let Some(stop) = tool_stop {
                chunks.push(Ok(Bytes::from(build_event_stream_frame(
                    "toolUseEvent",
                    &serde_json::to_vec(
                        &json!({"name": "Read", "toolUseId": "tu1", "input": "", "stop": stop}),
                    )
                    .unwrap(),
                ))));
            }
            let mut bridge = None;
            match tail {
                TransportError => chunks.push(Err(std::io::Error::other("interrupted upstream"))),
                PartialFrame => chunks.push(Ok(Bytes::from_static(&[0, 0, 0, 80]))),
                ErrorFrame | ExceptionFrame => {
                    let (kind, header, code) = match tail {
                        ErrorFrame => ("error", ":error-code", "InternalFailure"),
                        _ => (
                            "exception",
                            ":exception-type",
                            "ContentLengthExceededException",
                        ),
                    };
                    // Late frames in the same HTTP chunk cannot resume the response.
                    let mut bytes =
                        build_typed_event_stream_frame(kind, header, code, b"diagnostic");
                    bytes.extend(build_event_stream_frame(
                        "assistantResponseEvent",
                        br#"{"content":"late"}"#,
                    ));
                    chunks.push(Ok(bytes.into()));
                }
                OpenSearch | PendingSearch => {
                    use super::super::bridge::tests::{bridge_test_request, ws_tool_for_bridge};
                    let req = bridge_test_request(Some(vec![ws_tool_for_bridge(
                        Some("web_search_20250305"),
                        "web_search",
                        Some(1),
                    )]));
                    let conversion = crate::anthropic::converter::convert_request(&req).unwrap();
                    bridge = super::super::super::bridge::build_bridge_context(
                        &conversion,
                        None,
                        vec![],
                    );
                    assert!(bridge.is_some());
                    let search = json!({"name":"web_search","toolUseId":"search","input":"{}","stop": matches!(tail, PendingSearch)});
                    chunks.push(Ok(build_event_stream_frame(
                        "toolUseEvent",
                        &serde_json::to_vec(&search).unwrap(),
                    )
                    .into()));
                }
                Eof => {}
            }
            let body = reqwest::Body::wrap_stream(stream::iter(chunks));
            let response = reqwest::Response::from(http::Response::new(body));
            let output = create_sse_stream(response, ctx, initial, None, bridge, provider.clone())
                .try_collect::<Vec<_>>()
                .await
                .unwrap()
                .concat();
            let output = String::from_utf8(output).unwrap();
            let frames: Vec<Value> = output
                .lines()
                .filter_map(|line| line.strip_prefix("data: "))
                .map(|data| serde_json::from_str(data).unwrap())
                .collect();
            let last = frames.last().unwrap();
            let records = tracker
                .get_records_paged(1, 1, 10, &Default::default())
                .records;
            assert_eq!(records.len(), 1, "{output}");
            let text = frames
                .iter()
                .filter_map(|e| e["delta"]["text"].as_str())
                .collect::<String>();
            assert_eq!(text, reply);
            if !matches!(tail, Eof) || tool_stop == Some(false) {
                let expected = if matches!(tail, ErrorFrame | ExceptionFrame) {
                    "api_error"
                } else {
                    "overloaded_error"
                };
                assert_eq!(last["error"]["type"], expected, "{output}");
                assert_eq!(frames.iter().filter(|e| e["type"] == "error").count(), 1);
                assert!(
                    frames
                        .iter()
                        .all(|e| e["content_block"]["type"] != "web_search_tool_result")
                );
                assert!(frames.iter().all(|e| e["type"] != "message_stop"));
                if tool_stop == Some(false) {
                    let tool = frames
                        .iter()
                        .find(|e| e["content_block"]["type"] == "tool_use")
                        .unwrap();
                    assert!(
                        !frames
                            .iter()
                            .any(|e| e["type"] == "content_block_stop"
                                && e["index"] == tool["index"])
                    );
                }
                assert_eq!(records[0].outcome.as_deref(), Some("failed"));
                assert_eq!(cache.len(), 0);
            } else {
                assert_eq!(last["type"], "message_stop", "{output}");
                assert!(frames.iter().all(|e| e["type"] != "error"));
                let delta = frames
                    .iter()
                    .find(|e| e["type"] == "message_delta")
                    .unwrap();
                let expected_tokens = crate::token::count_tokens(reply) as i32;
                assert_eq!(delta["usage"]["output_tokens"], expected_tokens);
                assert_eq!(records[0].output_tokens, expected_tokens);
                assert_eq!(records[0].outcome, None);
                assert_eq!(
                    cache.len(),
                    1,
                    "successful EOF commits the pending breakpoint"
                );
                if tool_stop.is_some() {
                    let prefix = frames
                        .iter()
                        .position(|e| e["delta"]["text"] == "<")
                        .unwrap();
                    let tool = frames
                        .iter()
                        .position(|e| e["content_block"]["type"] == "tool_use")
                        .unwrap();
                    assert!(prefix < tool);
                    assert_eq!(delta["delta"]["stop_reason"], "tool_use");
                }
            }
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[tokio::test]
    async fn cc_stream_deadline_terminates_stalled_body_with_retryable_error() {
        use super::super::super::stream::create_sse_stream;
        use super::super::bridge_test_provider;
        use bytes::Bytes;
        use futures::{TryStreamExt, stream};
        use std::{sync::Arc, time::Duration};
        use tokio::time::{Instant, timeout};

        let body = reqwest::Body::wrap_stream(stream::pending::<std::io::Result<Bytes>>());
        let response = reqwest::Response::from(http::Response::new(body));
        let mut ctx = bridge_stream_context();
        let initial = ctx.generate_initial_events();
        let stream = create_sse_stream(
            response,
            ctx,
            initial,
            Some(Instant::now()),
            None,
            Arc::new(bridge_test_provider()),
        );
        let chunks = timeout(Duration::from_secs(1), stream.try_collect::<Vec<_>>())
            .await
            .expect("expired deadline must terminate pending upstream")
            .unwrap();
        let output = String::from_utf8(chunks.concat()).unwrap();
        let frames: Vec<serde_json::Value> = output
            .lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .map(|data| serde_json::from_str(data).unwrap())
            .collect();
        assert!(frames.iter().all(|frame| frame["type"] != "message_stop"));
        let last = frames.last().unwrap();
        assert_eq!(last["type"], "error");
        assert_eq!(last["error"]["type"], "overloaded_error");
        assert!(
            last["error"]["message"]
                .as_str()
                .unwrap()
                .contains("deadline")
        );
    }

    #[test]
    fn test_generate_final_events_message_stop_exactly_once() {
        // 桥接收尾恰好一次：generate_final_events 的 message_stop 由 message_ended
        // 门控——首次调用补发 message_stop，重复调用不再产生（防客户端双 message_stop）
        let mut ctx = bridge_stream_context();
        ctx.process_kiro_event(&Event::AssistantResponse(
            serde_json::from_str(r#"{"content":"回答正文"}"#).unwrap(),
        ));
        // 模拟流结束：置位 message_ended 前的最终事件序列
        let final_events = ctx.generate_final_events();
        let stops: Vec<_> = final_events
            .iter()
            .filter(|e| e.event == "message_stop")
            .collect();
        assert_eq!(stops.len(), 1, "首次收尾应恰好发出 1 个 message_stop");
        // 桥接失败兜底路径可能再次调用收尾——message_ended 门控保证不重发
        let repeated = ctx.generate_final_events();
        assert!(
            !repeated.iter().any(|e| e.event == "message_stop"),
            "重复收尾不得再次发出 message_stop"
        );
    }

    // ---- 非流式桥接（任务 5.5 单测，D4 非流式段 / D5 非流式段）----

    fn non_stream_tool_use_event(
        name: &str,
        id: &str,
        input: &str,
        stop: bool,
    ) -> crate::kiro::model::events::ToolUseEvent {
        // input 与上游流一致，是原始 JSON 字符串（未解析），可传分片
        crate::kiro::model::events::ToolUseEvent {
            name: name.to_string(),
            tool_use_id: id.to_string(),
            input: input.to_string(),
            stop,
        }
    }

    #[test]
    fn test_non_stream_bridge_step_intercept_and_aggregate() {
        // 截获聚合：轮次未达上限的 web_search 分片被截获，stop 时完成并解析 query；
        // 期间不产生普通 tool_use 语义（调用方据此不置 has_tool_use）
        let mut collecting: Option<(String, String)> = None;

        // 分片 1（非 stop）→ 截获、未完成
        let (intercepted, completed) = non_stream_bridge_step(
            &mut collecting,
            0,
            5,
            &non_stream_tool_use_event("web_search", "tu1", r#"{"query":"rus"#, false),
        );
        assert!(intercepted);
        assert!(completed.is_none());
        assert!(collecting.is_some());

        // 分片 2（stop）→ 完成截获，query 聚合完整
        let (intercepted, completed) = non_stream_bridge_step(
            &mut collecting,
            0,
            5,
            &non_stream_tool_use_event("web_search", "tu1", r#"t"}"#, true),
        );
        assert!(intercepted);
        let pending = completed.expect("stop 分片应完成截获");
        assert_eq!(pending.tool_use_id, "tu1");
        assert_eq!(pending.query, "rust");
        assert!(collecting.is_none());
    }

    #[test]
    fn test_non_stream_bridge_step_query_parse_failure_yields_empty() {
        // input 非 JSON（query 解析失败）→ parse_bridge_query 兜底空串，仍完成截获
        let (intercepted, completed) = non_stream_bridge_step(
            &mut None,
            0,
            5,
            &non_stream_tool_use_event("web_search", "tu-bad", "not-json", true),
        );
        assert!(intercepted);
        assert_eq!(completed.unwrap().query, "");
    }

    #[test]
    fn test_non_stream_bridge_step_limit_passthrough() {
        // 轮次耗尽（rounds_used >= max_rounds）→ 不截获，按普通 tool_use 透传；
        // 非桥接请求（max_rounds=0）同样不截获
        let (intercepted, completed) = non_stream_bridge_step(
            &mut None,
            3,
            3,
            &non_stream_tool_use_event("web_search", "tu1", r#"{"query":"a"}"#, true),
        );
        assert!(!intercepted, "轮次耗尽后应按普通 tool_use 透传");
        assert!(completed.is_none());

        let (intercepted, _) = non_stream_bridge_step(
            &mut None,
            0,
            0,
            &non_stream_tool_use_event("web_search", "tu2", r#"{"query":"b"}"#, true),
        );
        assert!(!intercepted, "非桥接请求（max_rounds=0）不应截获");
    }

    #[test]
    fn test_non_stream_bridge_step_other_tool_passthrough() {
        // 非目标工具不截获、不污染聚合状态
        let mut collecting: Option<(String, String)> = None;
        let (intercepted, _) = non_stream_bridge_step(
            &mut collecting,
            0,
            5,
            &non_stream_tool_use_event("Read", "tu-file", r#"{"path":"a.rs"}"#, true),
        );
        assert!(!intercepted);
        assert!(collecting.is_none(), "非 web_search 不得进入聚合状态");
    }
}
