// Copyright (c) 2026 Harllan He. Licensed under MIT.
// thinking 标签检测与跨 chunk 行为测试（自 stream/tests.rs 拆出，纯代码搬移）
#[cfg(test)]
mod tests {
    use crate::anthropic::stream::{
        SseEvent, StreamContext, find_real_thinking_end_tag, find_real_thinking_start_tag,
    };

    fn upstream_event(name: &str, payload: serde_json::Value) -> crate::kiro::model::events::Event {
        use crate::kiro::parser::frame::Frame;
        use crate::kiro::parser::header::{HeaderValue, Headers};

        let mut headers = Headers::new();
        headers.insert(":event-type".into(), HeaderValue::String(name.into()));
        crate::kiro::model::events::Event::from_frame(Frame {
            headers,
            payload: serde_json::to_vec(&payload).unwrap().into(),
        })
        .unwrap()
    }

    #[test]
    fn thinking_boundaries_preserve_visible_bytes_at_every_split() {
        use crate::anthropic::stream::split_thinking_and_visible;

        for (raw, thinking, visible) in [
            (
                "请使用 **<thinking>** 标签",
                "",
                "请使用 **<thinking>** 标签",
            ),
            (
                "请使用 (<thinking>) 标签，然后继续",
                "",
                "请使用 (<thinking>) 标签，然后继续",
            ),
            ("请使用 [<thinking>] 标签", "", "请使用 [<thinking>] 标签"),
            ("请使用 {<thinking>} 标签", "", "请使用 {<thinking>} 标签"),
            ("请使用 _<thinking>_ 标签", "", "请使用 _<thinking>_ 标签"),
            ("请使用 '<thinking>' 标签", "", "请使用 '<thinking>' 标签"),
            ("(<thinking>x</thinking>.", "x", "(."),
            ("请使用 `<thinking>` 标签", "", "请使用 `<thinking>` 标签"),
            (
                "请使用 \"<thinking>\" 标签",
                "",
                "请使用 \"<thinking>\" 标签",
            ),
            ("<thinking>x</thinking>.", "x", "."),
            ("<thinking>x</thinking>\r\n\r\nOK", "x", "OK"),
        ] {
            assert_eq!(
                split_thinking_and_visible(raw),
                (thinking.into(), visible.into())
            );
            for (cut, _) in raw.char_indices().chain(std::iter::once((raw.len(), ' '))) {
                let mut ctx = StreamContext::new_with_thinking("test", 1, true);
                let mut events = ctx.generate_initial_events();
                events.extend(ctx.process_assistant_response(&raw[..cut]));
                events.extend(ctx.process_assistant_response(&raw[cut..]));
                events.extend(ctx.generate_final_events());
                for (field, expected) in [("text", visible), ("thinking", thinking)] {
                    let actual: String = events
                        .iter()
                        .filter_map(|e| e.data["delta"][field].as_str())
                        .collect();
                    assert_eq!(actual, expected, "{field} at {cut} in {raw:?}");
                }
            }
        }
    }

    #[test]
    fn test_native_reasoning_frames_preserve_text_signature_and_boundaries() {
        use serde_json::json;

        for model in ["claude-opus-4.6", "claude-opus-5", "claude-sonnet-5"] {
            for boundary in ["text", "tool", "eof"] {
                let mut ctx = StreamContext::new_with_thinking(model, 100, true);
                let mut events = ctx.generate_initial_events();
                for payload in [
                    json!({"text": "\n推理"}),
                    json!({"text": "<thinking>原样</thinking>\n", "signature": "real-"}),
                    json!({"signature": "signature"}),
                ] {
                    events.extend(
                        ctx.process_kiro_event(&upstream_event("reasoningContentEvent", payload)),
                    );
                }
                assert!(ctx.visible_full_text.is_empty());
                assert!(!ctx.output_full_text.is_empty());

                match boundary {
                    "text" => events.extend(ctx.process_kiro_event(&upstream_event(
                        "assistantResponseEvent",
                        json!({"content": "答案"}),
                    ))),
                    "tool" => events.extend(ctx.process_kiro_event(&upstream_event(
                        "toolUseEvent",
                        json!({
                            "toolUseId": "tool-1", "name": "Read",
                            "input": "{}", "stop": true
                        }),
                    ))),
                    _ => {}
                }
                events.extend(ctx.generate_final_events());

                let thinking: String = events
                    .iter()
                    .filter_map(|e| e.data["delta"]["thinking"].as_str())
                    .collect();
                let signature: String = events
                    .iter()
                    .filter_map(|e| e.data["delta"]["signature"].as_str())
                    .collect();
                assert_eq!(thinking, "\n推理<thinking>原样</thinking>\n");
                assert_eq!(signature, "real-signature");

                let stop = events
                    .iter()
                    .position(|e| e.event == "content_block_stop" && e.data["index"] == 0)
                    .unwrap();
                let last_signature = events
                    .iter()
                    .rposition(|e| e.data["delta"]["type"] == "signature_delta")
                    .unwrap();
                let next_start = events
                    .iter()
                    .position(|e| e.event == "content_block_start" && e.data["index"] == 1)
                    .unwrap();
                assert!(last_signature < stop && stop < next_start);
                assert!(
                    !events[stop + 1..]
                        .iter()
                        .any(|e| { e.event == "content_block_delta" && e.data["index"] == 0 })
                );
                assert_eq!(
                    events.iter().filter(|e| e.event == "message_stop").count(),
                    1
                );
            }
        }
    }

    #[test]
    fn test_native_reasoning_respects_disabled_thinking() {
        let mut ctx = StreamContext::new_with_thinking("claude-opus-5", 100, false);
        ctx.generate_initial_events();
        let events = ctx.process_kiro_event(&upstream_event(
            "reasoningContentEvent",
            serde_json::json!({"text": "不应暴露", "signature": "real-signature"}),
        ));
        assert!(events.is_empty());
        assert!(ctx.visible_full_text.is_empty());
    }

    #[test]
    fn test_find_real_thinking_start_tag_basic() {
        // 基本情况：正常的开始标签
        assert_eq!(find_real_thinking_start_tag("<thinking>"), Some(0));
        assert_eq!(find_real_thinking_start_tag("prefix<thinking>"), Some(6));
    }

    #[test]
    fn test_find_real_thinking_start_tag_with_backticks() {
        // 被反引号包裹的应该被跳过
        assert_eq!(find_real_thinking_start_tag("`<thinking>`"), None);
        assert_eq!(find_real_thinking_start_tag("use `<thinking>` tag"), None);

        // 先有被包裹的，后有真正的开始标签
        assert_eq!(
            find_real_thinking_start_tag("about `<thinking>` tag<thinking>content"),
            Some(22)
        );
    }

    #[test]
    fn test_find_real_thinking_start_tag_with_quotes() {
        // 被双引号包裹的应该被跳过
        assert_eq!(find_real_thinking_start_tag("\"<thinking>\""), None);
        assert_eq!(find_real_thinking_start_tag("the \"<thinking>\" tag"), None);

        // 被单引号包裹的应该被跳过
        assert_eq!(find_real_thinking_start_tag("'<thinking>'"), None);

        // 混合情况
        assert_eq!(
            find_real_thinking_start_tag("about \"<thinking>\" and '<thinking>' then<thinking>"),
            Some(40)
        );
    }

    #[test]
    fn test_find_real_thinking_end_tag_basic() {
        // 基本情况：正常的结束标签后面有双换行符
        assert_eq!(find_real_thinking_end_tag("</thinking>\n\n"), Some((0, 2)));
        assert_eq!(
            find_real_thinking_end_tag("content</thinking>\n\n"),
            Some((7, 2))
        );
        assert_eq!(
            find_real_thinking_end_tag("some text</thinking>\n\nmore text"),
            Some((9, 2))
        );

        // 没有双换行符的情况
        assert_eq!(find_real_thinking_end_tag("</thinking>"), None);
        assert_eq!(find_real_thinking_end_tag("</thinking>\n"), None);
        assert_eq!(find_real_thinking_end_tag("</thinking> more"), None);
    }

    #[test]
    fn test_find_real_thinking_end_tag_with_backticks() {
        // 被反引号包裹的应该被跳过
        assert_eq!(find_real_thinking_end_tag("`</thinking>`\n\n"), None);
        assert_eq!(
            find_real_thinking_end_tag("mention `</thinking>` in code\n\n"),
            None
        );

        // 只有前面有反引号
        assert_eq!(find_real_thinking_end_tag("`</thinking>\n\n"), None);

        // 只有后面有反引号
        assert_eq!(find_real_thinking_end_tag("</thinking>`\n\n"), None);
    }

    #[test]
    fn test_find_real_thinking_end_tag_with_quotes() {
        // 被双引号包裹的应该被跳过
        assert_eq!(find_real_thinking_end_tag("\"</thinking>\"\n\n"), None);
        assert_eq!(
            find_real_thinking_end_tag("the string \"</thinking>\" is a tag\n\n"),
            None
        );

        // 被单引号包裹的应该被跳过
        assert_eq!(find_real_thinking_end_tag("'</thinking>'\n\n"), None);
        assert_eq!(
            find_real_thinking_end_tag("use '</thinking>' as marker\n\n"),
            None
        );

        // 混合情况：双引号包裹后有真正的标签
        assert_eq!(
            find_real_thinking_end_tag("about \"</thinking>\" tag</thinking>\n\n"),
            Some((23, 2))
        );

        // 混合情况：单引号包裹后有真正的标签
        assert_eq!(
            find_real_thinking_end_tag("about '</thinking>' tag</thinking>\n\n"),
            Some((23, 2))
        );
    }

    #[test]
    fn test_find_real_thinking_end_tag_mixed() {
        // 先有被包裹的，后有真正的结束标签
        assert_eq!(
            find_real_thinking_end_tag("discussing `</thinking>` tag</thinking>\n\n"),
            Some((28, 2))
        );

        // 多个被包裹的，最后一个是真正的
        assert_eq!(
            find_real_thinking_end_tag("`</thinking>` and `</thinking>` done</thinking>\n\n"),
            Some((36, 2))
        );

        // 多种引用字符混合
        assert_eq!(
            find_real_thinking_end_tag(
                "`</thinking>` and \"</thinking>\" and '</thinking>' done</thinking>\n\n"
            ),
            Some((54, 2))
        );
    }

    #[test]
    fn test_tool_use_immediately_after_thinking_filters_end_tag_and_closes_thinking_block() {
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, true);
        let _initial_events = ctx.generate_initial_events();

        let mut all_events = Vec::new();

        // thinking 内容以 `</thinking>` 结尾，但后面没有 `\n\n`（模拟紧跟 tool_use 的场景）
        all_events.extend(ctx.process_assistant_response("<thinking>abc</thinking>"));

        let tool_events = ctx.process_tool_use(&crate::kiro::model::events::ToolUseEvent {
            name: "Write".to_string(),
            tool_use_id: "tool_1".to_string(),
            input: "{}".to_string(),
            stop: false,
        });
        all_events.extend(tool_events);

        all_events.extend(ctx.generate_final_events());

        // 不应把 `</thinking>` 当作 thinking 内容输出
        assert!(
            all_events.iter().all(|e| {
                !(e.event == "content_block_delta"
                    && e.data["delta"]["type"] == "thinking_delta"
                    && e.data["delta"]["thinking"] == "</thinking>")
            }),
            "`</thinking>` should be filtered from output"
        );

        // thinking block 必须在 tool_use block 之前关闭
        let thinking_index = ctx
            .thinking_block_index
            .expect("thinking block index should exist");
        let pos_thinking_stop = all_events.iter().position(|e| {
            e.event == "content_block_stop"
                && e.data["index"].as_i64() == Some(thinking_index as i64)
        });
        let pos_tool_start = all_events.iter().position(|e| {
            e.event == "content_block_start" && e.data["content_block"]["type"] == "tool_use"
        });
        assert!(
            pos_thinking_stop.is_some(),
            "thinking block should be stopped"
        );
        assert!(pos_tool_start.is_some(), "tool_use block should be started");
        assert!(
            pos_thinking_stop.unwrap() < pos_tool_start.unwrap(),
            "thinking block should stop before tool_use block starts"
        );
    }

    #[test]
    fn test_final_flush_filters_standalone_thinking_end_tag() {
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, true);
        let _initial_events = ctx.generate_initial_events();

        let mut all_events = Vec::new();
        all_events.extend(ctx.process_assistant_response("<thinking>abc</thinking>"));
        all_events.extend(ctx.generate_final_events());

        assert!(
            all_events.iter().all(|e| {
                !(e.event == "content_block_delta"
                    && e.data["delta"]["type"] == "thinking_delta"
                    && e.data["delta"]["thinking"] == "</thinking>")
            }),
            "`</thinking>` should be filtered during final flush"
        );
    }

    #[test]
    fn test_thinking_strips_leading_newline_same_chunk() {
        // <thinking>\n 在同一个 chunk 中，\n 应被剥离
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, true);
        let _initial_events = ctx.generate_initial_events();

        let events = ctx.process_assistant_response("<thinking>\nHello world");

        // 找到所有 thinking_delta 事件
        let thinking_deltas: Vec<_> = events
            .iter()
            .filter(|e| {
                e.event == "content_block_delta" && e.data["delta"]["type"] == "thinking_delta"
            })
            .collect();

        // 拼接所有 thinking 内容
        let full_thinking: String = thinking_deltas
            .iter()
            .map(|e| e.data["delta"]["thinking"].as_str().unwrap_or(""))
            .collect();

        assert!(
            !full_thinking.starts_with('\n'),
            "thinking content should not start with \\n, got: {:?}",
            full_thinking
        );
    }

    #[test]
    fn test_thinking_strips_leading_newline_cross_chunk() {
        // <thinking> 在第一个 chunk 末尾，\n 在第二个 chunk 开头
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, true);
        let _initial_events = ctx.generate_initial_events();

        let events1 = ctx.process_assistant_response("<thinking>");
        let events2 = ctx.process_assistant_response("\nHello world");

        let mut all_events = Vec::new();
        all_events.extend(events1);
        all_events.extend(events2);

        let thinking_deltas: Vec<_> = all_events
            .iter()
            .filter(|e| {
                e.event == "content_block_delta" && e.data["delta"]["type"] == "thinking_delta"
            })
            .collect();

        let full_thinking: String = thinking_deltas
            .iter()
            .map(|e| e.data["delta"]["thinking"].as_str().unwrap_or(""))
            .collect();

        assert!(
            !full_thinking.starts_with('\n'),
            "thinking content should not start with \\n across chunks, got: {:?}",
            full_thinking
        );
    }

    #[test]
    fn test_thinking_no_strip_when_no_leading_newline() {
        // <thinking> 后直接跟内容（无 \n），内容应完整保留
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, true);
        let _initial_events = ctx.generate_initial_events();

        let events = ctx.process_assistant_response("<thinking>abc</thinking>\n\ntext");

        let thinking_deltas: Vec<_> = events
            .iter()
            .filter(|e| {
                e.event == "content_block_delta" && e.data["delta"]["type"] == "thinking_delta"
            })
            .collect();

        let full_thinking: String = thinking_deltas
            .iter()
            .filter(|e| {
                !e.data["delta"]["thinking"]
                    .as_str()
                    .unwrap_or("")
                    .is_empty()
            })
            .map(|e| e.data["delta"]["thinking"].as_str().unwrap_or(""))
            .collect();

        assert_eq!(full_thinking, "abc", "thinking content should be 'abc'");
    }

    #[test]
    fn test_text_after_thinking_strips_leading_newlines() {
        // `</thinking>\n\n` 后的文本不应以 \n\n 开头
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, true);
        let _initial_events = ctx.generate_initial_events();

        let events = ctx.process_assistant_response("<thinking>\nabc</thinking>\n\n你好");

        let text_deltas: Vec<_> = events
            .iter()
            .filter(|e| e.event == "content_block_delta" && e.data["delta"]["type"] == "text_delta")
            .collect();

        let full_text: String = text_deltas
            .iter()
            .map(|e| e.data["delta"]["text"].as_str().unwrap_or(""))
            .collect();

        assert!(
            !full_text.starts_with('\n'),
            "text after thinking should not start with \\n, got: {:?}",
            full_text
        );
        assert_eq!(full_text, "你好");
    }

    /// 辅助函数：从事件列表中提取所有 thinking_delta 的拼接内容
    fn collect_thinking_content(events: &[SseEvent]) -> String {
        events
            .iter()
            .filter(|e| {
                e.event == "content_block_delta" && e.data["delta"]["type"] == "thinking_delta"
            })
            .map(|e| e.data["delta"]["thinking"].as_str().unwrap_or(""))
            .filter(|s| !s.is_empty())
            .collect()
    }

    /// 辅助函数：从事件列表中提取所有 text_delta 的拼接内容
    fn collect_text_content(events: &[SseEvent]) -> String {
        events
            .iter()
            .filter(|e| e.event == "content_block_delta" && e.data["delta"]["type"] == "text_delta")
            .map(|e| e.data["delta"]["text"].as_str().unwrap_or(""))
            .collect()
    }

    #[test]
    fn test_end_tag_newlines_split_across_events() {
        // `</thinking>\n` 在 chunk 1，`\n` 在 chunk 2，`text` 在 chunk 3
        // 确保 `</thinking>` 不会被部分当作 thinking 内容发出
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, true);
        let _initial_events = ctx.generate_initial_events();

        let mut all = Vec::new();
        all.extend(ctx.process_assistant_response("<thinking>\nabc</thinking>\n"));
        all.extend(ctx.process_assistant_response("\n"));
        all.extend(ctx.process_assistant_response("你好"));
        all.extend(ctx.generate_final_events());

        let thinking = collect_thinking_content(&all);
        assert_eq!(
            thinking, "abc",
            "thinking should be 'abc', got: {:?}",
            thinking
        );

        let text = collect_text_content(&all);
        assert_eq!(text, "你好", "text should be '你好', got: {:?}", text);
    }

    #[test]
    fn test_end_tag_alone_in_chunk_then_newlines_in_next() {
        // `</thinking>` 单独在一个 chunk，`\n\ntext` 在下一个 chunk
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, true);
        let _initial_events = ctx.generate_initial_events();

        let mut all = Vec::new();
        all.extend(ctx.process_assistant_response("<thinking>\nabc</thinking>"));
        all.extend(ctx.process_assistant_response("\n\n你好"));
        all.extend(ctx.generate_final_events());

        let thinking = collect_thinking_content(&all);
        assert_eq!(
            thinking, "abc",
            "thinking should be 'abc', got: {:?}",
            thinking
        );

        let text = collect_text_content(&all);
        assert_eq!(text, "你好", "text should be '你好', got: {:?}", text);
    }

    #[test]
    fn test_start_tag_newline_split_across_events() {
        // `\n\n` 在 chunk 1，`<thinking>` 在 chunk 2，`\n` 在 chunk 3
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, true);
        let _initial_events = ctx.generate_initial_events();

        let mut all = Vec::new();
        all.extend(ctx.process_assistant_response("\n\n"));
        all.extend(ctx.process_assistant_response("<thinking>"));
        all.extend(ctx.process_assistant_response("\n"));
        all.extend(ctx.process_assistant_response("abc</thinking>\n\ntext"));
        all.extend(ctx.generate_final_events());

        let thinking = collect_thinking_content(&all);
        assert_eq!(
            thinking, "abc",
            "thinking should be 'abc', got: {:?}",
            thinking
        );

        let text = collect_text_content(&all);
        assert_eq!(text, "text", "text should be 'text', got: {:?}", text);
    }

    #[test]
    fn test_full_flow_maximally_split() {
        // 极端拆分：每个关键边界都在不同 chunk
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, true);
        let _initial_events = ctx.generate_initial_events();

        let mut all = Vec::new();
        // \n\n<thinking>\n 拆成多段
        all.extend(ctx.process_assistant_response("\n"));
        all.extend(ctx.process_assistant_response("\n"));
        all.extend(ctx.process_assistant_response("<thin"));
        all.extend(ctx.process_assistant_response("king>"));
        all.extend(ctx.process_assistant_response("\n"));
        all.extend(ctx.process_assistant_response("hello"));
        // </thinking>\n\n 拆成多段
        all.extend(ctx.process_assistant_response("</thi"));
        all.extend(ctx.process_assistant_response("nking>"));
        all.extend(ctx.process_assistant_response("\n"));
        all.extend(ctx.process_assistant_response("\n"));
        all.extend(ctx.process_assistant_response("world"));
        all.extend(ctx.generate_final_events());

        let thinking = collect_thinking_content(&all);
        assert_eq!(
            thinking, "hello",
            "thinking should be 'hello', got: {:?}",
            thinking
        );

        let text = collect_text_content(&all);
        assert_eq!(text, "world", "text should be 'world', got: {:?}", text);
    }

    #[test]
    fn test_thinking_only_sets_max_tokens_stop_reason() {
        // 整个流只有 thinking 块，没有 text 也没有 tool_use，stop_reason 应为 max_tokens
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, true);
        let _initial_events = ctx.generate_initial_events();

        let mut all_events = Vec::new();
        all_events.extend(ctx.process_assistant_response("<thinking>\nabc</thinking>"));
        all_events.extend(ctx.generate_final_events());

        let message_delta = all_events
            .iter()
            .find(|e| e.event == "message_delta")
            .expect("should have message_delta event");

        assert_eq!(
            message_delta.data["delta"]["stop_reason"], "max_tokens",
            "stop_reason should be max_tokens when only thinking is produced"
        );

        // 应补发一套完整的 text 事件（content_block_start + delta 空格 + content_block_stop）
        assert!(
            all_events.iter().any(|e| {
                e.event == "content_block_start" && e.data["content_block"]["type"] == "text"
            }),
            "should emit text content_block_start"
        );
        assert!(
            all_events.iter().any(|e| {
                e.event == "content_block_delta"
                    && e.data["delta"]["type"] == "text_delta"
                    && e.data["delta"]["text"] == " "
            }),
            "should emit text_delta with a single space"
        );
        // text block 应被 generate_final_events 自动关闭
        let text_block_index = all_events
            .iter()
            .find_map(|e| {
                if e.event == "content_block_start" && e.data["content_block"]["type"] == "text" {
                    e.data["index"].as_i64()
                } else {
                    None
                }
            })
            .expect("text block should exist");
        assert!(
            all_events.iter().any(|e| {
                e.event == "content_block_stop"
                    && e.data["index"].as_i64() == Some(text_block_index)
            }),
            "text block should be stopped"
        );
    }

    #[test]
    fn test_thinking_with_text_keeps_end_turn_stop_reason() {
        // thinking + text 的情况，stop_reason 应为 end_turn
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, true);
        let _initial_events = ctx.generate_initial_events();

        let mut all_events = Vec::new();
        all_events.extend(ctx.process_assistant_response("<thinking>\nabc</thinking>\n\nHello"));
        all_events.extend(ctx.generate_final_events());

        let message_delta = all_events
            .iter()
            .find(|e| e.event == "message_delta")
            .expect("should have message_delta event");

        assert_eq!(
            message_delta.data["delta"]["stop_reason"], "end_turn",
            "stop_reason should be end_turn when text is also produced"
        );
    }

    #[test]
    fn test_content_length_exception_sets_max_tokens_without_error() {
        // 上游输出触达长度上限：正常收尾为 max_tokens，不下发 error 事件
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, false);
        let _initial_events = ctx.generate_initial_events();

        let mut all_events = Vec::new();
        all_events.extend(ctx.process_assistant_response("Hello"));
        all_events.extend(
            ctx.process_kiro_event(&crate::kiro::model::events::Event::Exception {
                exception_type: "ContentLengthExceededException".to_string(),
                message: "too long".to_string(),
            }),
        );
        all_events.extend(ctx.generate_final_events());

        assert!(all_events.iter().all(|e| e.event != "error"));
        let message_delta = all_events
            .iter()
            .find(|e| e.event == "message_delta")
            .expect("should have message_delta event");
        assert_eq!(message_delta.data["delta"]["stop_reason"], "max_tokens");
    }

    #[test]
    fn test_thinking_with_tool_use_keeps_tool_use_stop_reason() {
        // thinking + tool_use 的情况，stop_reason 应为 tool_use
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, true);
        let _initial_events = ctx.generate_initial_events();

        let mut all_events = Vec::new();
        all_events.extend(ctx.process_assistant_response("<thinking>\nabc</thinking>"));
        all_events.extend(
            ctx.process_tool_use(&crate::kiro::model::events::ToolUseEvent {
                name: "test_tool".to_string(),
                tool_use_id: "tool_1".to_string(),
                input: "{}".to_string(),
                stop: true,
            }),
        );
        all_events.extend(ctx.generate_final_events());

        let message_delta = all_events
            .iter()
            .find(|e| e.event == "message_delta")
            .expect("should have message_delta event");

        assert_eq!(
            message_delta.data["delta"]["stop_reason"], "tool_use",
            "stop_reason should be tool_use when tool_use is present"
        );
    }

    /// 复现 bug: max_tokens 先被设置，随后出现 tool_use。
    /// 期望 stop_reason == "tool_use"（tool_use 优先级最高），
    /// 当前实现会错误地保留 "max_tokens"，导致客户端只渲染不执行工具。
    #[test]
    fn repro_max_tokens_then_tool_use_must_be_tool_use() {
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, false);
        let _ = ctx.generate_initial_events();

        // 单独验证 stop_reason 的优先级。显式上游异常会立即终止事件流。
        ctx.state_manager.set_stop_reason("max_tokens");
        // 随后模型仍发起了工具调用
        ctx.process_tool_use(&crate::kiro::model::events::ToolUseEvent {
            name: "Write".to_string(),
            tool_use_id: "toolu_Z".to_string(),
            input: r#"{"file_path":"/tmp/x.py","content":"print(1)"}"#.to_string(),
            stop: true,
        });
        let finals = ctx.generate_final_events();
        let md = finals
            .iter()
            .find(|e| e.event == "message_delta")
            .expect("message_delta");
        assert_eq!(
            md.data["delta"]["stop_reason"], "tool_use",
            "存在 tool_use 时 stop_reason 必须是 tool_use，不能被 max_tokens 覆盖"
        );
    }

    /// 复现 bug: context 100% 先被设置（model_context_window_exceeded），随后 tool_use。
    #[test]
    fn repro_context_exceeded_then_tool_use_must_be_tool_use() {
        let mut ctx = StreamContext::new_with_thinking("test-model", 1, false);
        let _ = ctx.generate_initial_events();

        ctx.process_kiro_event(&crate::kiro::model::events::Event::ContextUsage(
            crate::kiro::model::events::ContextUsageEvent {
                context_usage_percentage: 100.0,
            },
        ));
        ctx.process_tool_use(&crate::kiro::model::events::ToolUseEvent {
            name: "Read".to_string(),
            tool_use_id: "toolu_W".to_string(),
            input: r#"{"file_path":"/a"}"#.to_string(),
            stop: true,
        });
        let finals = ctx.generate_final_events();
        let md = finals
            .iter()
            .find(|e| e.event == "message_delta")
            .expect("message_delta");
        assert_eq!(
            md.data["delta"]["stop_reason"], "tool_use",
            "存在 tool_use 时 stop_reason 必须是 tool_use，不能被 model_context_window_exceeded 覆盖"
        );
    }

    /// Issue #59：本地估算 input_tokens ≥ 1M 且上游正常完成时，stop_reason 必须保持 end_turn，
    /// 不能被改写成 model_context_window_exceeded（否则客户端把完整回复当作截断而死循环续写）。
    #[test]
    fn local_estimate_over_1m_keeps_end_turn() {
        let mut ctx = StreamContext::new_with_thinking("claude-opus-5.5", 1_500_000, false);
        let _ = ctx.generate_initial_events();
        let _ = ctx.process_assistant_response("done");
        let finals = ctx.generate_final_events();
        let md = finals
            .iter()
            .find(|e| e.event == "message_delta")
            .expect("message_delta");
        assert_eq!(md.data["delta"]["stop_reason"], "end_turn");
    }

    /// 上游 contextUsage 100% 的真实信号仍应映射为 model_context_window_exceeded。
    #[test]
    fn upstream_context_usage_100_still_reports_exceeded() {
        let mut ctx = StreamContext::new_with_thinking("claude-opus-5.5", 1000, false);
        let _ = ctx.generate_initial_events();
        let _ = ctx.process_assistant_response("partial");
        ctx.process_kiro_event(&crate::kiro::model::events::Event::ContextUsage(
            crate::kiro::model::events::ContextUsageEvent {
                context_usage_percentage: 100.0,
            },
        ));
        let finals = ctx.generate_final_events();
        let md = finals
            .iter()
            .find(|e| e.event == "message_delta")
            .expect("message_delta");
        assert_eq!(
            md.data["delta"]["stop_reason"],
            "model_context_window_exceeded"
        );
    }

    /// 任务 1：native reasoning 路径的 thinking token 统计（>0 且不含 signature/可见文本）
    #[test]
    fn test_thinking_token_count_native_reasoning_path() {
        use serde_json::json;

        let mut ctx = StreamContext::new_with_thinking("claude-opus-4.6", 100, true);
        let _ = ctx.generate_initial_events();
        assert_eq!(ctx.thinking_token_count(), 0, "未收到思考内容前计数为 0");

        let mut events = ctx.process_kiro_event(&upstream_event(
            "reasoningContentEvent",
            json!({"text": "Step one: analyze the request carefully."}),
        ));
        assert!(!events.is_empty(), "thinking_delta 应发往客户端");
        assert!(
            ctx.thinking_token_count() > 0,
            "native 路径应累计 thinking 计数"
        );

        // 与标签路径同款防重计/漏计断言：实际发出的 thinking 文案 BPE 真值
        // 必须与 thinking_token_count 严格相等
        let emitted: String = events
            .iter()
            .filter_map(|e| e.data["delta"]["thinking"].as_str())
            .collect();
        assert!(!emitted.is_empty());
        assert_eq!(
            ctx.thinking_token_count(),
            crate::token::count_tokens(&emitted) as i32,
            "native 路径 BPE 真值必须与实际发出的 thinking 内容严格等值"
        );

        // 纯 thinking 响应：visible（不含 thinking）保持 0，output（含 thinking）> 0
        assert!(ctx.visible_full_text.is_empty());
        assert!(!ctx.output_full_text.is_empty());

        // 已收到的内容不因后续空 delta/收尾而重复累计
        let before = ctx.thinking_token_count();
        events.extend(ctx.process_kiro_event(&upstream_event(
            "reasoningContentEvent",
            json!({"signature": "sig"}),
        )));
        events.extend(ctx.generate_final_events());
        assert_eq!(
            ctx.thinking_token_count(),
            before,
            "signature 与收尾不改变计数"
        );
    }

    /// 任务 1：<thinking> 标签解析路径的 thinking token 统计（flush 兜底覆盖）
    #[test]
    fn test_thinking_token_count_label_parse_path() {
        let mut ctx = StreamContext::new_with_thinking("test-model", 100, true);
        let _ = ctx.generate_initial_events();
        assert_eq!(ctx.thinking_token_count(), 0);

        let mut all_events = Vec::new();
        // 思考内容不在同一 chunk 闭合，flush 兜底路径也要计入
        all_events.extend(ctx.process_assistant_response("<thinking>思考内容 "));
        all_events.extend(ctx.generate_final_events());

        assert!(
            ctx.thinking_token_count() > 0,
            "标签解析+flush 兜底应累计 thinking 计数"
        );
        // 发出的 thinking_delta 内容合计与计数一致（不含结束标签与空串收尾）
        let emitted: String = all_events
            .iter()
            .filter_map(|e| e.data["delta"]["thinking"].as_str())
            .collect();
        assert!(!emitted.is_empty());
        assert!(emitted.contains("思考内容"));
        // 精确等值防重计/漏计：实际发出的 thinking 文案 BPE 真值必须与
        // thinking_token_count 严格相等（若存在增量发射与 flush 残留重叠，
        // 缓存全文会比实际发出的内容多出重复片段，此处会因多计而失败）
        assert_eq!(
            ctx.thinking_token_count(),
            crate::token::count_tokens(&emitted) as i32,
            "BPE 真值必须与实际发出的 thinking 内容严格等值"
        );
    }

    /// 任务 1：非 thinking 路径（纯文本）不产生 thinking 计数
    #[test]
    fn test_thinking_token_count_zero_for_plain_text() {
        let mut ctx = StreamContext::new_with_thinking("test-model", 100, true);
        let _ = ctx.generate_initial_events();
        ctx.process_assistant_response("普通回复，无思考");
        ctx.generate_final_events();
        assert_eq!(
            ctx.thinking_token_count(),
            0,
            "纯文本回复不应产生 thinking 计数"
        );
    }
}
