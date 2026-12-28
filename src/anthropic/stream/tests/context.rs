// Copyright (c) 2026 Harllan He. Licensed under MIT.
// 空响应检测与上下文窗口测试（自 stream/tests.rs 拆出，纯代码搬移）
#[cfg(test)]
mod tests {
    use crate::anthropic::stream::{StreamContext, context_window_for_model};

    /// 捕获 INFO 级 tracing 输出（同步闭包），返回 (闭包返回值, 日志文本)
    fn capture_info_logs<T>(f: impl FnOnce() -> T) -> (T, String) {
        use std::io::Write;
        use std::sync::{Arc, Mutex};

        #[derive(Clone, Default)]
        struct BufWriter(Arc<Mutex<Vec<u8>>>);
        impl Write for BufWriter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let buf = BufWriter::default();
        let writer = buf.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::INFO)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        let result = tracing::subscriber::with_default(subscriber, f);
        (
            result,
            String::from_utf8(buf.0.lock().unwrap().clone()).unwrap(),
        )
    }

    #[test]
    fn test_invalid_tool_input_ends_with_error() {
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, false);
        let _ = ctx.generate_initial_events();
        let events = ctx.process_tool_use(&crate::kiro::model::events::ToolUseEvent {
            name: "Write".into(),
            tool_use_id: "toolu_1".into(),
            input: r#"{"path":"a"#.into(),
            stop: true,
        });
        assert!(ctx.invalid_tool_input);
        assert!(events.iter().any(|e| e.event == "error"));
        // 前置空文本块会在这里正常关闭，只检查工具块没有被关闭
        let tool_index = events
            .iter()
            .find(|e| e.data["content_block"]["type"] == "tool_use")
            .map(|e| e.data["index"].clone())
            .expect("应有工具块的 content_block_start");
        assert!(
            !events
                .iter()
                .any(|e| { e.event == "content_block_stop" && e.data["index"] == tool_index })
        );
    }

    #[test]
    fn test_late_fragment_after_tool_stop_is_ignored() {
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, false);
        let _ = ctx.generate_initial_events();
        let mut tool = crate::kiro::model::events::ToolUseEvent {
            name: "Write".into(),
            tool_use_id: "toolu_1".into(),
            input: "{}".into(),
            stop: true,
        };
        let _ = ctx.process_tool_use(&tool);
        tool.input = "}".into();
        let events = ctx.process_tool_use(&tool);
        assert!(!ctx.invalid_tool_input);
        assert!(!events.iter().any(|e| e.event == "error"));
    }

    #[test]
    fn test_empty_response_detected() {
        // 上游完全没发任何内容事件 → is_empty_response 为 true
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, false);
        let _ = ctx.generate_initial_events();
        assert!(
            ctx.is_empty_response(),
            "未收到任何内容事件时应判定为空响应"
        );
    }

    #[test]
    fn test_empty_response_oversized_context_by_threshold() {
        // 未知模型沿用 1M 兜底，阈值为 280_000。
        // 大输入(>=28万)的空响应 → 判定为上下文过大
        let big = StreamContext::new_with_thinking("test-model", 300_000, true);
        assert!(
            big.empty_response_is_oversized_context(),
            "input 30万应判定为上下文过大"
        );
        // 小输入的空响应 → 视为偶发，可重试
        let small = StreamContext::new_with_thinking("test-model", 100_000, true);
        assert!(
            !small.empty_response_is_oversized_context(),
            "input 10万不应判定为上下文过大"
        );
    }

    #[test]
    fn test_non_empty_response_not_flagged() {
        // 收到了文本内容 → 不应判定为空响应
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, false);
        let _ = ctx.generate_initial_events();
        ctx.process_assistant_response("hello");
        assert!(!ctx.is_empty_response(), "已产生文本内容时不应判定为空响应");
    }

    #[test]
    fn test_tool_only_response_not_flagged() {
        // 只有工具调用、无文本 → 不是空响应
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, false);
        let _ = ctx.generate_initial_events();
        ctx.process_tool_use(&crate::kiro::model::events::ToolUseEvent {
            name: "Bash".to_string(),
            tool_use_id: "toolu_1".to_string(),
            input: "{}".to_string(),
            stop: true,
        });
        assert!(!ctx.is_empty_response(), "仅有工具调用时不应判定为空响应");
    }

    #[test]
    fn short_answer_with_large_input_remains_valid() {
        let mut ctx = StreamContext::new_with_thinking("test-model", 300_000, false);
        ctx.generate_initial_events();
        ctx.process_assistant_response("OK");
        assert!(!ctx.is_empty_response());
    }

    #[test]
    fn test_near_empty_response_small_context_not_flagged() {
        // 小上下文 + 极短输出 → 不应判定为空响应（可能是正常的短回复）
        let mut ctx = StreamContext::new_with_thinking("test-model", 50_000, false);
        let _ = ctx.generate_initial_events();
        ctx.process_assistant_response("a");
        assert!(
            !ctx.is_empty_response(),
            "小上下文+极短输出不应判定为空响应"
        );
    }

    #[test]
    fn test_near_empty_response_with_tool_use_not_flagged() {
        // 大上下文 + 极短输出 + 有工具调用 → 不应判定为空响应（工具调用是有效响应）
        let mut ctx = StreamContext::new_with_thinking("test-model", 300_000, false);
        let _ = ctx.generate_initial_events();
        ctx.process_assistant_response("a");
        ctx.state_manager.set_has_tool_use(true);
        assert!(!ctx.is_empty_response(), "有工具调用时不应判定为空响应");
    }

    #[test]
    fn long_output_with_large_context_remains_valid() {
        let mut ctx = StreamContext::new_with_thinking("test-model", 300_000, false);
        let _ = ctx.generate_initial_events();
        ctx.process_assistant_response(&"a".repeat(3841));
        assert!(!ctx.is_empty_response());
    }

    #[test]
    fn test_context_window_opus_4_6_is_1m() {
        assert_eq!(context_window_for_model("claude-opus-4-6"), 1_000_000);
        assert_eq!(
            context_window_for_model("claude-opus-4-6-thinking"),
            1_000_000
        );
    }

    #[test]
    fn test_context_window_fable_5_is_1m() {
        assert_eq!(context_window_for_model("claude-fable-5"), 1_000_000);
        assert_eq!(
            context_window_for_model("claude-fable-5-thinking"),
            1_000_000
        );
    }

    #[test]
    fn context_windows_match_kiro_catalog() {
        for (window, models) in [
            (128_000, &["deepseek-3.2"][..]),
            (
                200_000,
                &[
                    "claude-opus-4.5",
                    "claude-sonnet-4.5",
                    "claude-sonnet-4",
                    "claude-haiku-4.5",
                    "minimax-m2.5",
                    "minimax-m2.1",
                    "glm-5",
                ],
            ),
            (256_000, &["qwen3-coder-next"]),
            (500_000, &["grok-4.7"]),
            (
                1_000_000,
                &[
                    "gpt-5.6-sol",
                    "gpt-5.6-terra",
                    "gpt-5.6-luna",
                    "gpt-6-luna",
                    "gpt-6.2-astra",
                    "claude-fable-5.2",
                    "claude-fable-5.1",
                    "claude-opus-5.5",
                    "claude-sonnet-5.6",
                    "claude-sonnet-5.5",
                    "claude-haiku-5.5",
                    "claude-opus-5",
                    "claude-opus-4.8",
                    "claude-opus-4.7",
                    "claude-opus-4.6",
                    "claude-sonnet-5",
                    "claude-sonnet-4.6",
                    "amazon-ergo",
                    "kimi-k3",
                ],
            ),
        ] {
            for model in models {
                assert_eq!(context_window_for_model(model), window, "{model}");
            }
        }
    }

    #[test]
    fn context_windows_use_routed_aliases_and_keep_fallback() {
        for model in [
            "claude-opus-4-5-20251101-thinking",
            "claude-haiku-4-5-20251001",
            "claude-sonnet-4-20250514",
            "claude-sonnet-4.0",
            "GLM-5-thinking",
        ] {
            assert_eq!(context_window_for_model(model), 200_000, "{model}");
        }
        for model in [
            "auto",
            "claude-opus-5.6",
            "claude-fable-5",
            "unknown-model",
            "",
        ] {
            assert_eq!(context_window_for_model(model), 1_000_000, "{model}");
        }
    }

    #[test]
    fn model_windows_bound_usage_and_empty_response_thresholds() {
        use crate::anthropic::stream::cap_input_tokens_pub;
        for (model, window, threshold) in [
            ("deepseek-3.2", 128_000, 35_840),
            ("claude-sonnet-4-5", 200_000, 56_000),
            ("qwen3-coder-next", 256_000, 71_680),
            ("grok-4.7", 500_000, 140_000),
            ("claude-opus-5.5", 1_000_000, 280_000),
        ] {
            assert_eq!(cap_input_tokens_pub(window + 1, 0, model), window);
            let before = StreamContext::new_with_thinking(model, threshold - 1, false);
            let at = StreamContext::new_with_thinking(model, threshold, false);
            assert!(!before.empty_response_is_oversized_context(), "{model}");
            assert!(at.empty_response_is_oversized_context(), "{model}");
        }
    }

    #[test]
    fn test_context_window_existing_branches_unchanged() {
        // 回归：4-7 / 4-8 / sonnet-4-6 仍为 1M
        assert_eq!(context_window_for_model("claude-opus-4-7"), 1_000_000);
        assert_eq!(context_window_for_model("claude-opus-4-8"), 1_000_000);
        assert_eq!(context_window_for_model("claude-sonnet-4-6"), 1_000_000);
    }

    #[test]
    fn test_first_token_marked_on_business_event() {
        // 首个客户端可见产出（AssistantResponse 非空 content）应记录首字时刻
        // 埋点在 stream.rs 按「本帧是否产出非空 SSE 事件」判定后调用
        let mut ctx = StreamContext::new_with_thinking("test-model", 10, false)
            .with_request_started_at(std::time::Instant::now());
        let inner = serde_json::from_str::<crate::kiro::model::events::AssistantResponseEvent>(
            r#"{"content":"hi"}"#,
        )
        .unwrap();
        let event = crate::kiro::model::events::Event::AssistantResponse(inner);
        ctx.mark_first_token(); // 模拟 stream.rs 在非空 SSE 产出处的埋点调用
        ctx.process_kiro_event(&event);
        assert!(ctx.first_token_at.is_some(), "非空产出应计首字");
    }

    #[test]
    fn test_first_token_not_marked_by_non_business_events() {
        // meteringEvent 产出空 SSE 事件，不计首字（stream.rs 埋点按产出非空判定，
        // 元信息帧 / 空输出帧天然产出空事件）；keepalive 在 SSE 层合成，同样不经过埋点
        let mut ctx = StreamContext::new_with_thinking("test-model", 10, false)
            .with_request_started_at(std::time::Instant::now());
        let event = crate::kiro::model::events::Event::Metering(
            crate::kiro::model::events::MeteringEvent {
                usage: 0.5,
                unit_plural: "credits".to_string(),
                unit: String::new(),
                cache_read_input_tokens: None,
                cache_creation_input_tokens: None,
            },
        );
        assert!(
            ctx.process_kiro_event(&event).is_empty(),
            "metering 帧产出应为空，锁定空产出不计首字的语义"
        );
        assert!(ctx.first_token_at.is_none(), "空产出不应计首字");
    }

    #[test]
    fn test_first_token_mark_is_idempotent() {
        // 多次 mark 仅首次生效
        let mut ctx = StreamContext::new_with_thinking("test-model", 10, false)
            .with_request_started_at(std::time::Instant::now());
        ctx.mark_first_token();
        let first = ctx.first_token_at;
        ctx.mark_first_token();
        assert_eq!(ctx.first_token_at, first);
    }

    #[tokio::test]
    async fn test_record_timing_none_without_started_at() {
        // 未注入起点（旧调用路径）时落库的 first_token_ms / duration_ms 均为 None
        let dir = std::env::temp_dir().join(format!("kiro2cc_ctx_none_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("api_key_usage.json");
        let tracker = std::sync::Arc::new(crate::model::usage::UsageTracker::load(&path).unwrap());
        let mut ctx = StreamContext::new_with_thinking("test-model", 10, false)
            .with_usage_tracking(
                Some(std::sync::Arc::clone(&tracker)),
                Some(1),
                None,
                None,
                None,
            );
        ctx.mark_first_token();
        let _ = ctx.generate_final_events();
        let page = tracker.get_records_paged(1, 1, 10, &std::collections::HashMap::new());
        assert_eq!(page.records.len(), 1);
        assert!(page.records[0].first_token_ms.is_none());
        assert!(page.records[0].duration_ms.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_stream_context_guard_records_abort_failure_and_settles_on_completion() {
        use crate::model::usage::RequestGuard;
        let dir = std::env::temp_dir().join(format!("kiro2cc_ctx_guard_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("api_key_usage.json");
        let tracker = std::sync::Arc::new(crate::model::usage::UsageTracker::load(&path).unwrap());
        let build = |tracker: &std::sync::Arc<crate::model::usage::UsageTracker>| {
            let guard = RequestGuard::new(
                Some(tracker),
                Some(1),
                "test-model",
                true,
                std::time::Instant::now(),
                None,
                None,
            );
            StreamContext::new_with_thinking("test-model", 10, false)
                .with_request_guard(guard)
                .with_usage_tracking(
                    Some(std::sync::Arc::clone(tracker)),
                    Some(1),
                    None,
                    None,
                    None,
                )
        };
        let outcomes = |tracker: &crate::model::usage::UsageTracker| -> Vec<Option<String>> {
            tracker
                .get_records_paged(1, 1, 50, &std::collections::HashMap::new())
                .records
                .into_iter()
                .map(|r| r.outcome)
                .collect()
        };

        // 1. 正常收尾：按完成落库一条，之后丢弃上下文不再追加取消记录
        let mut ctx = build(&tracker);
        let _ = ctx.generate_final_events();
        drop(ctx);
        assert_eq!(outcomes(&tracker), vec![None]);

        // 2. 中途被丢弃（客户端断开）：新增一条 client_aborted
        let ctx = build(&tracker);
        drop(ctx);
        assert_eq!(
            outcomes(&tracker)
                .iter()
                .filter(|o| o.as_deref() == Some("client_aborted"))
                .count(),
            1
        );

        // 3. 已知失败：记一条 failed，丢弃时不重复记录
        let mut ctx = build(&tracker);
        ctx.fail_request("Upstream returned an empty response");
        drop(ctx);
        let all = tracker.get_records_paged(1, 1, 50, &std::collections::HashMap::new());
        assert_eq!(all.records.len(), 3);
        let failed: Vec<_> = all
            .records
            .iter()
            .filter(|r| r.outcome.as_deref() == Some("failed"))
            .collect();
        assert_eq!(failed.len(), 1);
        assert_eq!(
            failed[0].error_message.as_deref(),
            Some("Upstream returned an empty response")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn metering_respects_window_in_stream_and_usage_record() {
        use crate::kiro::model::events::{Event, MeteringEvent};
        use crate::model::usage::UsageTracker;
        use std::sync::Arc;

        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let tracker = Arc::new(UsageTracker::load(dir.join("api_key_usage.json")).unwrap());
        for (id, read, write, expected) in [
            (1, 127_000, 2_000, (0, 1_000, 127_000)),
            (2, 129_000, 10, (0, 0, 128_000)),
            (3, -1, 2_000, (126_000, 2_000, 0)),
        ] {
            let mut ctx = StreamContext::new_with_thinking("deepseek-3.2", 131_000, false)
                .with_usage_tracking(Some(tracker.clone()), Some(id), Some(7), None, None);
            ctx.generate_initial_events();
            ctx.process_assistant_response("OK");
            ctx.process_kiro_event(&Event::Metering(MeteringEvent {
                usage: 0.5,
                unit: String::new(),
                unit_plural: "credits".into(),
                cache_read_input_tokens: Some(read),
                cache_creation_input_tokens: Some(write),
            }));
            let events = ctx.generate_final_events();
            let delta = events.iter().find(|e| e.event == "message_delta").unwrap();
            let usage = &delta.data["usage"];
            assert_eq!(usage["input_tokens"], expected.0);
            assert_eq!(usage["cache_creation_input_tokens"], expected.1);
            assert_eq!(usage["cache_read_input_tokens"], expected.2);
            let page = tracker.get_records_paged(id, 1, 10, &Default::default());
            let record = &page.records[0];
            assert_eq!(record.input_tokens, 128_000);
            assert_eq!(record.cache_creation_input_tokens, Some(expected.1));
            assert_eq!(record.cache_read_input_tokens, Some(expected.2));
            assert_eq!(record.credits_used, Some(0.5));
        }
        drop(tracker);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn test_stream_context_refines_cache_read_from_metering_credits() {
        let dir = std::env::temp_dir().join(format!("kiro2cc_ctx_refine_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("api_key_usage.json");
        let tracker = std::sync::Arc::new(crate::model::usage::UsageTracker::load(&path).unwrap());

        for (continued, key_id) in [(false, 1), (true, 2)] {
            let mut ctx = StreamContext::new_with_thinking("claude-haiku-5-5", 53_776, false)
                .with_prefix_estimated_tokens(53_650)
                .with_conversation_id(Some(format!("miss-diag-integration-{key_id}")))
                .with_usage_tracking(
                    Some(std::sync::Arc::clone(&tracker)),
                    Some(key_id),
                    Some(7),
                    None,
                    None,
                );

            // message_start 阶段尚未收到 meteringEvent，保持静态前缀估算 53_650
            let (_, _, start_cache_read) = ctx.derive_report_cache_usage(53_776, None, 0);
            assert_eq!(start_cache_read, 53_650);
            let _ = ctx.generate_initial_events();

            // 模拟 346 tokens 输出（BPE 8 个 'a' 合并 1 token，2768 = 346）与部分缓存失效的 meteringEvent
            ctx.output_full_text = "a".repeat(346 * 8);
            let credits = crate::model::usage::credits_for_cache_read(
                "claude-haiku-5-5",
                53_776,
                346,
                21_000,
            );
            let metering_event = crate::kiro::model::events::Event::Metering(
                crate::kiro::model::events::MeteringEvent {
                    usage: credits,
                    unit_plural: "credits".to_string(),
                    unit: String::new(),
                    cache_read_input_tokens: None,
                    cache_creation_input_tokens: None,
                },
            );
            let _ = ctx.process_kiro_event(&metering_event);
            if continued {
                ctx.mark_continuation();
            }
            // [cache-miss] 诊断：非续流轮 credits 反推生效（命中率 ~39%）应触发一次；
            // 续流轮回退静态前缀（inference_applied=false）不触发
            let (final_events, diag_out) = capture_info_logs(|| ctx.generate_final_events());
            if continued {
                assert!(!diag_out.contains("[cache-miss]"), "{diag_out}");
            } else {
                assert_eq!(diag_out.matches("[cache-miss]").count(), 1, "{diag_out}");
                assert!(
                    diag_out.contains("session=miss-diag-integration-1"),
                    "{diag_out}"
                );
            }

            // 1. 验证 UsageTracker 落库的 cache_read_input_tokens 已按 creditsUsed 反推下修
            let page = tracker.get_records_paged(key_id, 1, 10, &std::collections::HashMap::new());
            assert_eq!(page.records.len(), 1);
            let recorded_read = page.records[0].cache_read_input_tokens.unwrap();
            if continued {
                assert_eq!(recorded_read, 53_650);
            } else {
                assert!(
                    (20_999..=21_001).contains(&recorded_read),
                    "{recorded_read}"
                );
            }
            assert_eq!(page.records[0].credits_used, Some(credits));

            // 2. 末尾 message_delta 保持静态前缀口径，与 message_start 一致
            let delta_evt = final_events
                .iter()
                .find(|e| e.event == "message_delta")
                .unwrap();
            let delta_read = delta_evt.data["usage"]["cache_read_input_tokens"]
                .as_i64()
                .unwrap() as i32;
            assert_eq!(delta_read, 53_650);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_stream_context_accounting_precedes_credit_inference() {
        use crate::cache::breakpoint::{BreakpointCache, CacheAccounting};
        use crate::kiro::model::events::{Event, MeteringEvent};

        let cache = std::sync::Arc::new(BreakpointCache::new(1, None));
        let body = bytes::Bytes::from(
            serde_json::to_vec(&serde_json::json!({
                "model": "claude-haiku-5-5",
                "system": [{
                    "type": "text",
                    "text": "stable prefix ".repeat(100),
                    "cache_control": {"type": "ephemeral", "ttl": "1h"}
                }],
                "messages": [{"role": "user", "content": "question"}]
            }))
            .unwrap(),
        );
        for cached in [false, true] {
            let accounting = CacheAccounting::from_request(
                &cache,
                body.clone(),
                "test-key".into(),
                "claude-haiku-5-5".into(),
                None,
            )
            .await
            .unwrap();
            let expected = accounting.usage_for(53_776);
            if cached {
                assert!(expected.cache_read_input_tokens > 0);
            } else {
                assert!(expected.cache_creation_input_tokens > 0);
            }
            let mut ctx = StreamContext::new_with_thinking("claude-haiku-5-5", 53_776, false)
                .with_prefix_estimated_tokens(53_650)
                .with_cache_accounting(Some(accounting.clone()));
            for continued in [false, true] {
                if continued {
                    ctx.mark_continuation();
                }
                assert_eq!(
                    ctx.derive_report_cache_usage(53_776, Some(9.99), 0),
                    (
                        expected.input_tokens,
                        expected.cache_creation_input_tokens,
                        expected.cache_read_input_tokens
                    )
                );
            }
            ctx.process_kiro_event(&Event::Metering(MeteringEvent {
                usage: 9.99,
                unit_plural: "credits".into(),
                unit: String::new(),
                cache_read_input_tokens: Some(600),
                cache_creation_input_tokens: Some(200),
            }));
            assert_eq!(
                ctx.derive_report_cache_usage(53_776, Some(9.99), 0),
                (52_976, 200, 600)
            );
            accounting.commit();
        }
    }

    #[test]
    fn thinking_credits_above_baseline_falls_back_to_prefix_estimate() {
        // Sonnet 5.5，79556 输入 / 4512 输出，实测 credits 2.9651 高于无缓存基线 1.873
        let (input, output, credits) = (79_556, 4_512, 2.9651);
        let prefix = 75_000;
        let model = "claude-sonnet-5-5";

        let thinking = StreamContext::new_with_thinking(model, input, true)
            .with_prefix_estimated_tokens(prefix);
        assert_eq!(
            thinking.derive_report_cache_usage(input, Some(credits), output),
            (input - prefix, 0, prefix)
        );

        let plain = StreamContext::new_with_thinking(model, input, false)
            .with_prefix_estimated_tokens(prefix);
        assert_eq!(
            plain.derive_report_cache_usage(input, Some(credits), output),
            (input, 0, 0)
        );
    }

    // ===== credits 汇总行（showSessionCredits）=====

    use crate::anthropic::stream::{CreditsFooterRequest, ThinkingTextStyle};
    use crate::kiro::model::events::{AssistantResponseEvent, Event, MeteringEvent, ToolUseEvent};

    fn text_event(content: &str) -> Event {
        Event::AssistantResponse(
            serde_json::from_value::<AssistantResponseEvent>(serde_json::json!({
                "content": content
            }))
            .unwrap(),
        )
    }

    fn metering_event(usage: f64) -> Event {
        Event::Metering(MeteringEvent {
            usage,
            unit_plural: "credits".to_string(),
            unit: String::new(),
            cache_read_input_tokens: None,
            cache_creation_input_tokens: None,
        })
    }

    /// 取出事件序列里所有 text_delta 拼接后的文本
    fn collect_text(events: &[crate::anthropic::stream::SseEvent]) -> String {
        events
            .iter()
            .filter(|e| e.event == "content_block_delta")
            .filter_map(|e| e.data["delta"]["text"].as_str())
            .collect()
    }

    fn make_ctx(conv: &str, footer: Option<CreditsFooterRequest>) -> StreamContext {
        let mut ctx = StreamContext::new_with_thinking("test-model", 10, false)
            .with_conversation_id(Some(conv.to_string()))
            .with_credits_footer(footer, std::time::Instant::now());
        let _ = ctx.generate_initial_events();
        ctx
    }

    fn request(new_turn: bool) -> Option<CreditsFooterRequest> {
        Some(CreditsFooterRequest {
            style: ThinkingTextStyle::Ansi,
            new_turn,
            chain: 1,
        })
    }

    fn message_delta_usage(events: &[crate::anthropic::stream::SseEvent]) -> serde_json::Value {
        events
            .iter()
            .find(|e| e.event == "message_delta")
            .map(|e| e.data["usage"].clone())
            .expect("应有 message_delta")
    }

    #[test]
    fn test_message_delta_usage_carries_credits() {
        let mut ctx = make_ctx("ctx-usage-credits", None);
        ctx.process_kiro_event(&text_event("完成了"));
        ctx.process_kiro_event(&metering_event(0.86));
        let usage = message_delta_usage(&ctx.generate_final_events());
        assert_eq!(usage["credits"].as_f64(), Some(0.86));
    }

    #[test]
    fn test_message_delta_usage_omits_credits_without_metering() {
        let mut ctx = make_ctx("ctx-usage-no-credits", None);
        ctx.process_kiro_event(&text_event("完成了"));
        let usage = message_delta_usage(&ctx.generate_final_events());
        assert!(usage.get("credits").is_none(), "usage={usage}");
    }

    #[test]
    fn test_credits_sum_across_continuation_rounds() {
        let mut ctx = make_ctx("ctx-usage-continuation", None);
        ctx.process_kiro_event(&text_event("第一轮"));
        ctx.process_kiro_event(&metering_event(0.25));
        ctx.mark_continuation();
        ctx.process_kiro_event(&text_event("第二轮"));
        ctx.process_kiro_event(&metering_event(0.5));
        let usage = message_delta_usage(&ctx.generate_final_events());
        assert_eq!(usage["credits"].as_f64(), Some(0.75));
    }

    #[test]
    fn test_credits_footer_appended_on_end_turn() {
        let mut ctx = make_ctx("ctx-footer-end", request(true));
        let mut out = ctx.process_kiro_event(&text_event("完成了"));
        ctx.process_kiro_event(&metering_event(0.86));
        out.extend(ctx.generate_final_events());

        let text = collect_text(&out);
        assert!(text.starts_with("完成了\n\n"), "text={text:?}");
        assert!(
            text.contains("▸ Credits: turn 0.86 • session 0.86 | Time: "),
            "text={text:?}"
        );
        // 汇总行是最后一个文本增量，位于 message_delta 之前
        let last_text = out
            .iter()
            .rposition(|e| e.event == "content_block_delta")
            .unwrap();
        let msg_delta = out.iter().position(|e| e.event == "message_delta").unwrap();
        assert!(last_text < msg_delta);
    }

    #[test]
    fn test_credits_footer_not_counted_as_model_output() {
        let mut with_footer = make_ctx("ctx-footer-tokens-a", request(true));
        with_footer.process_kiro_event(&text_event("完成了"));
        with_footer.process_kiro_event(&metering_event(0.5));
        let before = with_footer.visible_output_tokens();
        let _ = with_footer.generate_final_events();
        assert_eq!(with_footer.visible_output_tokens(), before);
        assert_eq!(with_footer.visible_full_text, "完成了");
    }

    #[test]
    fn test_credits_footer_skipped_on_tool_use_but_still_accumulates() {
        let conv = "ctx-footer-tool-loop";
        // 第 1 个请求：以 tool_use 结束，不输出汇总行，但 credits 计入 turn / session
        let mut first = make_ctx(conv, request(true));
        first.process_kiro_event(&text_event("我先看一下"));
        first.process_tool_use(&ToolUseEvent {
            name: "Bash".to_string(),
            tool_use_id: "toolu_1".to_string(),
            input: "{}".to_string(),
            stop: true,
        });
        first.process_kiro_event(&metering_event(0.25));
        let out = first.generate_final_events();
        assert!(!collect_text(&out).contains("Credits:"));

        // 第 2 个请求：工具结果回传（同一轮），以 end_turn 结束，turn 累加两次请求
        let mut second = make_ctx(conv, request(false));
        let mut out = second.process_kiro_event(&text_event("搞定"));
        second.process_kiro_event(&metering_event(0.5));
        out.extend(second.generate_final_events());
        assert!(
            collect_text(&out).contains("turn 0.75 • session 0.75"),
            "text={:?}",
            collect_text(&out)
        );

        // 第 3 个请求：用户新一轮，turn 清零，session 继续累计
        let mut third = make_ctx(conv, request(true));
        let mut out = third.process_kiro_event(&text_event("好的"));
        third.process_kiro_event(&metering_event(1.0));
        out.extend(third.generate_final_events());
        assert!(
            collect_text(&out).contains("turn 1.00 • session 1.75"),
            "text={:?}",
            collect_text(&out)
        );
    }

    #[test]
    fn test_end_turn_without_metering_still_closes_turn() {
        let conv = "ctx-footer-close-without-metering";
        // 主对话以 end_turn 结束但上游没有 metering：不输出汇总行，turn 仍须关闭
        let mut first = make_ctx(conv, request(true));
        let mut out = first.process_kiro_event(&text_event("完成了"));
        out.extend(first.generate_final_events());
        assert_eq!(collect_text(&out), "完成了");

        // 换链的新请求（如 /compact 改写首条消息）不应被误判为子代理，应正常输出汇总行
        let other_chain = Some(CreditsFooterRequest {
            style: ThinkingTextStyle::Ansi,
            new_turn: true,
            chain: 2,
        });
        let mut second = make_ctx(conv, other_chain);
        let mut out = second.process_kiro_event(&text_event("好的"));
        second.process_kiro_event(&metering_event(0.5));
        out.extend(second.generate_final_events());
        assert!(
            collect_text(&out).contains("turn 0.50 • session 0.50"),
            "text={:?}",
            collect_text(&out)
        );
    }

    #[test]
    fn test_credits_footer_disabled_or_without_metering_adds_nothing() {
        // 未开启
        let mut off = make_ctx("ctx-footer-off", None);
        let mut out = off.process_kiro_event(&text_event("hi"));
        off.process_kiro_event(&metering_event(0.5));
        out.extend(off.generate_final_events());
        assert_eq!(collect_text(&out), "hi");

        // 开启但上游没有 metering：没有可累计的数据，不输出
        let mut no_metering = make_ctx("ctx-footer-no-metering", request(true));
        let mut out = no_metering.process_kiro_event(&text_event("hi"));
        out.extend(no_metering.generate_final_events());
        assert_eq!(collect_text(&out), "hi");

        // 开启但没有 conversationId：无法按会话累计，不输出
        let mut no_conv = StreamContext::new_with_thinking("test-model", 10, false)
            .with_credits_footer(request(true), std::time::Instant::now());
        let _ = no_conv.generate_initial_events();
        let mut out = no_conv.process_kiro_event(&text_event("hi"));
        no_conv.process_kiro_event(&metering_event(0.5));
        out.extend(no_conv.generate_final_events());
        assert_eq!(collect_text(&out), "hi");
    }

    #[test]
    fn test_credits_footer_subagent_merges_into_main_turn_without_footer() {
        let conv = "ctx-footer-subagent";
        let chain = |new_turn: bool, chain: u64| {
            Some(CreditsFooterRequest {
                style: ThinkingTextStyle::Ansi,
                new_turn,
                chain,
            })
        };

        // 主对话先以 tool_use 结束（调用 Task 工具）
        let mut main1 = make_ctx(conv, chain(true, 1));
        main1.process_kiro_event(&text_event("派个子代理"));
        main1.process_tool_use(&ToolUseEvent {
            name: "Task".to_string(),
            tool_use_id: "toolu_1".to_string(),
            input: "{}".to_string(),
            stop: true,
        });
        main1.process_kiro_event(&metering_event(0.25));
        let _ = main1.generate_final_events();

        // 子代理以 end_turn 结束：记账但不输出汇总行
        let mut sub = make_ctx(conv, chain(true, 2));
        let mut out = sub.process_kiro_event(&text_event("子代理结果"));
        sub.process_kiro_event(&metering_event(0.5));
        out.extend(sub.generate_final_events());
        assert_eq!(collect_text(&out), "子代理结果");

        // 主对话收到工具结果后 end_turn：turn 含子代理的消耗
        let mut main2 = make_ctx(conv, chain(false, 1));
        let mut out = main2.process_kiro_event(&text_event("汇总完毕"));
        main2.process_kiro_event(&metering_event(0.25));
        out.extend(main2.generate_final_events());
        assert!(
            collect_text(&out).contains("turn 1.00 • session 1.00"),
            "text={:?}",
            collect_text(&out)
        );
    }

    #[test]
    fn test_credits_footer_stop_hook_continuation_stays_in_same_turn() {
        let conv = "ctx-footer-stop-hook";
        // 用户发消息，模型调用工具后以 end_turn 收尾（此时输出的汇总行只含已发生的部分）
        let mut first = make_ctx(conv, request(true));
        first.process_kiro_event(&text_event("改好了"));
        first.process_kiro_event(&metering_event(0.5));
        let out = first.generate_final_events();
        assert!(collect_text(&out).contains("turn 0.50 • session 0.50"));

        // Stop hook 拦截收尾，Claude Code 在同一轮里带着 hook 反馈再次请求（new_turn = false）：
        // turn 必须接着前面累计，而不是从零开始
        let mut second = make_ctx(conv, request(false));
        let mut out = second.process_kiro_event(&text_event("是否执行 Code Review？"));
        second.process_kiro_event(&metering_event(0.25));
        out.extend(second.generate_final_events());
        assert!(
            collect_text(&out).contains("turn 0.75 • session 0.75"),
            "text={:?}",
            collect_text(&out)
        );
    }

    #[test]
    fn test_credits_footer_plain_style_has_no_escape_codes() {
        let mut ctx = make_ctx(
            "ctx-footer-plain",
            Some(CreditsFooterRequest {
                style: ThinkingTextStyle::Plain,
                new_turn: true,
                chain: 1,
            }),
        );
        let mut out = ctx.process_kiro_event(&text_event("done"));
        ctx.process_kiro_event(&metering_event(0.1));
        out.extend(ctx.generate_final_events());
        let text = collect_text(&out);
        assert!(!text.contains('\x1b'), "text={text:?}");
        assert!(text.contains("*▸ Credits: turn 0.10"), "text={text:?}");
    }

    #[test]
    fn test_credits_footer_repeated_finalize_records_once() {
        let conv = "ctx-footer-idempotent";
        let mut ctx = make_ctx(conv, request(true));
        let mut out = ctx.process_kiro_event(&text_event("done"));
        ctx.process_kiro_event(&metering_event(0.5));
        out.extend(ctx.generate_final_events());
        // 桥接兜底路径再次收尾：不得再记账，也不得再追加汇总行
        let repeated = ctx.generate_final_events();
        assert!(
            collect_text(&repeated).is_empty(),
            "{:?}",
            collect_text(&repeated)
        );
        assert_eq!(collect_text(&out).matches("Credits:").count(), 1);

        // 下一个请求的 session 只含一次 0.5，而不是 1.0
        let mut next = make_ctx(conv, request(false));
        let mut out = next.process_kiro_event(&text_event("again"));
        next.process_kiro_event(&metering_event(0.25));
        out.extend(next.generate_final_events());
        assert!(
            collect_text(&out).contains("session 0.75"),
            "text={:?}",
            collect_text(&out)
        );
    }

    #[test]
    fn stream_context_per_round_settlement_and_drop_flush() {
        use crate::kiro::model::credentials::KiroCredentials;
        use crate::kiro::model::usage_limits::{UsageBreakdown, UsageLimitsResponse};
        use crate::kiro::token_manager::MultiTokenManager;
        use crate::model::config::Config;
        use std::sync::Arc;

        let mock_usage = |limit: f64, used: f64| UsageLimitsResponse {
            next_date_reset: None,
            subscription_info: None,
            user_info: None,
            overage_configuration: None,
            usage_breakdown_list: vec![UsageBreakdown {
                resource_type: Some("CREDIT".to_string()),
                display_name: None,
                currency: None,
                unit: None,
                overage_rate: None,
                overage_cap: None,
                current_usage: used as i64,
                current_usage_with_precision: Some(used),
                bonuses: Vec::new(),
                free_trial_info: None,
                next_date_reset: None,
                usage_limit: limit as i64,
                usage_limit_with_precision: Some(limit),
            }],
        };

        let c1 = KiroCredentials {
            id: Some(1),
            reserve_credits: Some(1_000.0),
            ..Default::default()
        };
        let c2 = KiroCredentials {
            id: Some(2),
            reserve_credits: Some(1_000.0),
            ..Default::default()
        };

        let manager = Arc::new(
            MultiTokenManager::new(Config::default(), vec![c1, c2], None, None, true).unwrap(),
        );
        manager.update_balance_snapshot_for_identity(1, 0, 0.0, 0, &mock_usage(5_000.0, 3_950.0));
        manager.update_balance_snapshot_for_identity(2, 0, 0.0, 0, &mock_usage(5_000.0, 3_950.0));

        {
            let mut ctx = StreamContext::new_with_thinking("claude-sonnet-4", 100, false)
                .with_token_manager(Arc::clone(&manager))
                .with_round_identity(1, 0)
                .with_usage_tracking(None, None, Some(1), None, None);

            // 第一轮在账号 #1 上重复收到 metering（30 -> 60，以最新值 60 为准）
            ctx.process_kiro_event(&metering_event(30.0));
            ctx.process_kiro_event(&metering_event(60.0));

            // 续轮切换至账号 #2：先将 #1 的 60 结算给 #1（触线停用），不影响 #2
            ctx.set_round_credential(2, 0);
            let snap_mid = manager.snapshot();
            assert!(
                snap_mid
                    .entries
                    .iter()
                    .find(|e| e.id == 1)
                    .unwrap()
                    .disabled
            );
            assert!(
                !snap_mid
                    .entries
                    .iter()
                    .find(|e| e.id == 2)
                    .unwrap()
                    .disabled
            );

            // 第二轮在账号 #2 上收到 70，模拟客户端断开不调 generate_final_events 直接 Drop
            ctx.process_kiro_event(&metering_event(70.0));
            assert_eq!(ctx.metering_usage, Some(130.0));
        }

        // Drop 后 #2 的 70 应恰好结算一次（剩余 980 <= 1000 -> #2 停用）
        let snap_end = manager.snapshot();
        assert!(
            snap_end
                .entries
                .iter()
                .find(|e| e.id == 2)
                .unwrap()
                .disabled
        );
    }
}
