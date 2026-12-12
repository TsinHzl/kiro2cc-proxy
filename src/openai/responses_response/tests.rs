//! responses_response 测试（原内联测试整体迁移）
#![cfg(test)]

use serde_json::{Value, json};
use std::collections::HashSet;

use crate::openai::responses_request::NamespaceMap;

use super::nonstream::*;
use super::stream::*;

#[cfg(test)]
// 内层模块依赖外层的 glob 导入与同名函数遮蔽（见下方 convert_non_stream），不能直接展平
#[allow(clippy::module_inception)]
mod tests {
    use super::*;

    /// 绝大多数用例没有 custom 工具声明；本地定义遮蔽 glob 导入的同名函数，
    /// 需要 custom 语义的用例显式调 [`super::convert_non_stream`]
    fn convert_non_stream(anthropic: &Value, client_model: &str) -> Value {
        super::convert_non_stream(
            anthropic,
            client_model,
            &HashSet::new(),
            &NamespaceMap::new(),
        )
    }

    fn custom_names(names: &[&str]) -> HashSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    /// 把一帧 SSE 文本拆成 (事件名, data JSON)
    fn parse_frame(frame: &str) -> (String, Value) {
        let mut lines = frame.trim_end().lines();
        let name = lines
            .next()
            .and_then(|l| l.strip_prefix("event: "))
            .expect("缺少 event 行")
            .to_string();
        let data = lines
            .next()
            .and_then(|l| l.strip_prefix("data: "))
            .expect("缺少 data 行");
        (
            name,
            serde_json::from_str(data).expect("data 不是合法 JSON"),
        )
    }

    fn parse_all(frames: &[String]) -> Vec<(String, Value)> {
        frames.iter().map(|f| parse_frame(f)).collect()
    }

    fn event_names(frames: &[String]) -> Vec<String> {
        parse_all(frames).into_iter().map(|(n, _)| n).collect()
    }

    /// 依次喂入事件并收集所有下发帧，末尾自动 finish
    fn run_stream(events: &[(&str, Value)]) -> Vec<String> {
        run_stream_with_custom(events, HashSet::new())
    }

    fn run_stream_with_custom(events: &[(&str, Value)], custom: HashSet<String>) -> Vec<String> {
        let mut conv = ResponsesStreamConverter::new("gpt-5.6-terra", custom);
        let mut frames = Vec::new();
        for (name, data) in events {
            frames.extend(conv.on_event(name, data));
        }
        frames.extend(conv.finish());
        frames
    }

    /// 一轮完整的工具调用块事件（参数分两段发，覆盖增量拼装）
    fn tool_block_events(name: &'static str) -> Vec<(&'static str, Value)> {
        vec![
            (
                "content_block_start",
                json!({"index": 0, "content_block": {"type": "tool_use", "id": "toolu_1", "name": name}}),
            ),
            (
                "content_block_delta",
                json!({"index": 0, "delta": {"type": "input_json_delta", "partial_json": "{\"input\":\"ls "}}),
            ),
            (
                "content_block_delta",
                json!({"index": 0, "delta": {"type": "input_json_delta", "partial_json": "-la\"}"}}),
            ),
            ("content_block_stop", json!({"index": 0})),
            ("message_stop", json!({})),
        ]
    }

    fn text_block_events(text: &str) -> Vec<(&'static str, Value)> {
        vec![
            ("message_start", json!({"message": {"id": "msg_up"}})),
            (
                "content_block_start",
                json!({"index": 0, "content_block": {"type": "text", "text": ""}}),
            ),
            (
                "content_block_delta",
                json!({"index": 0, "delta": {"type": "text_delta", "text": text}}),
            ),
            ("content_block_stop", json!({"index": 0})),
            (
                "message_delta",
                json!({"delta": {"stop_reason": "end_turn"}, "usage": {"input_tokens": 5, "output_tokens": 2}}),
            ),
            ("message_stop", json!({})),
        ]
    }

    #[test]
    fn plain_text_stream_emits_full_event_sequence() {
        let frames = run_stream(&text_block_events("你好"));
        assert_eq!(
            event_names(&frames),
            vec![
                "response.created",
                "response.in_progress",
                "response.output_item.added",
                "response.content_part.added",
                "response.output_text.delta",
                "response.output_text.done",
                "response.content_part.done",
                "response.output_item.done",
                "response.completed",
            ]
        );

        let parsed = parse_all(&frames);
        // sequence_number 从 0 起严格递增
        for (i, (_, data)) in parsed.iter().enumerate() {
            assert_eq!(data["sequence_number"], json!(i as i64));
        }

        let (_, done) = &parsed[5];
        assert_eq!(done["text"], json!("你好"));
        assert_eq!(done["content_index"], json!(0));

        let (_, completed) = parsed.last().unwrap();
        let response = &completed["response"];
        assert_eq!(response["status"], json!("completed"));
        assert_eq!(response["model"], json!("gpt-5.6-terra"));
        assert_eq!(response["usage"]["input_tokens"], json!(5));
        assert_eq!(response["usage"]["total_tokens"], json!(7));
        assert_eq!(response["output"][0]["content"][0]["text"], json!("你好"));
    }

    #[test]
    fn created_snapshot_has_no_output_or_usage_yet() {
        let frames = run_stream(&text_block_events("hi"));
        let (name, created) = parse_frame(&frames[0]);
        assert_eq!(name, "response.created");
        assert_eq!(created["response"]["status"], json!("in_progress"));
        assert_eq!(created["response"]["output"], json!([]));
        assert_eq!(created["response"]["usage"], Value::Null);
    }

    #[test]
    fn estimate_is_hidden_until_terminal_usage_snapshot() {
        let frames = run_stream(&[
            (
                "message_start",
                json!({"message":{"usage":{"input_tokens":17, "output_tokens":1}}}),
            ),
            ("message_delta", json!({"usage":{"output_tokens":7}})),
            ("message_stop", json!({})),
        ]);
        let parsed = parse_all(&frames);
        assert_eq!(parsed[0].1["response"]["usage"], Value::Null);
        assert_eq!(parsed[1].1["response"]["usage"], Value::Null);
        let usage = &parsed[2].1["response"]["usage"];
        assert_eq!(usage["input_tokens"], 17);
        assert_eq!(usage["output_tokens"], 7);
    }

    #[test]
    fn invalid_and_valid_replacements_retire_old_tool_slot() {
        let mut c = ResponsesStreamConverter::new("model", HashSet::new());
        let start = |id: &str, name: &str| json!({"index":1,"content_block":{"type":"tool_use","id":id,"name":name}});
        c.on_event("content_block_start", &start("a", "foo"));
        let frames = c.on_event("content_block_start", &start("b", "bar"));
        let parsed = parse_all(&frames);
        assert_eq!(parsed.last().unwrap().1["item"]["call_id"], "b");
        assert_eq!(parsed.last().unwrap().1["output_index"], 1);
        assert_eq!(parsed[1].1["item"]["status"], "incomplete");
        let delta = json!({"index":1,"delta":{"type":"input_json_delta","partial_json":"1"}});
        assert_eq!(
            parse_frame(&c.on_event("content_block_delta", &delta)[0]).1["output_index"],
            1
        );
        c.on_event("content_block_start", &start("c", ""));
        assert!(c.on_event("content_block_delta", &delta).is_empty());
        c.on_event("error", &json!({}));
        assert!(
            c.on_event("content_block_stop", &json!({"index":1}))
                .is_empty()
        );
        assert!(
            c.on_event("content_block_start", &start("d", "late"))
                .is_empty()
        );
    }

    #[test]
    fn lazy_text_and_reasoning_reuse_tool_slot_in_order() {
        let mut c = ResponsesStreamConverter::new("model", HashSet::new());
        c.on_event(
            "content_block_start",
            &json!({"content_block":{"type":"tool_use","id":"a","name":"foo"}}),
        );
        for (expected_index, delta) in [
            (1, json!({"type":"text_delta","text":"a"})),
            (2, json!({"type":"thinking_delta","thinking":"b"})),
        ] {
            let frames = parse_all(&c.on_event("content_block_delta", &json!({"delta":delta})));
            assert!(
                frames
                    .iter()
                    .any(|(name, _)| name == "response.output_item.done")
            );
            assert_eq!(frames.last().unwrap().1["output_index"], expected_index);
        }
        let frames = parse_all(&c.finish());
        let output = frames.last().unwrap().1["response"]["output"]
            .as_array()
            .unwrap();
        let types: Vec<_> = output
            .iter()
            .map(|item| item["type"].as_str().unwrap())
            .collect();
        assert_eq!(types, ["function_call", "message", "reasoning"]);
    }

    #[test]
    fn compaction_summary_matches_nonstream_with_reversed_stop_order() {
        use base64::Engine as _;
        let mut c = ResponsesStreamConverter::new_compaction("model", HashSet::new());
        let first = json!({"type":"text","text":"前"});
        let second = json!({"type":"text","text":"后"});
        c.on_event(
            "content_block_start",
            &json!({"index":0,"content_block":first}),
        );
        c.on_event(
            "content_block_start",
            &json!({"index":1,"content_block":second}),
        );
        c.on_event("content_block_stop", &json!({"index":1}));
        let frames = parse_all(&c.finish());
        let wire = &frames.last().unwrap().1["response"]["output"][0]["encrypted_content"];
        let nonstream = convert_non_stream_compaction(
            &json!({"content":[first,second]}),
            "model",
            &HashSet::new(),
            &NamespaceMap::new(),
        );
        assert_eq!(wire, &nonstream["output"][0]["encrypted_content"]);
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(wire.as_str().unwrap())
                .unwrap(),
            "前后".as_bytes()
        );
    }

    #[test]
    fn empty_text_block_produces_no_output_item() {
        // 上游在工具调用前会先发一个空 text 块，不能因此给客户端塞空 message item
        let frames = run_stream(&[
            (
                "content_block_start",
                json!({"index": 0, "content_block": {"type": "text", "text": ""}}),
            ),
            ("content_block_stop", json!({"index": 0})),
            (
                "content_block_start",
                json!({"index": 1, "content_block": {"type": "tool_use", "id": "toolu_1", "name": "ls"}}),
            ),
            (
                "content_block_delta",
                json!({"index": 1, "delta": {"type": "input_json_delta", "partial_json": "{}"}}),
            ),
            ("content_block_stop", json!({"index": 1})),
            ("message_stop", json!({})),
        ]);

        assert_eq!(
            event_names(&frames),
            vec![
                "response.created",
                "response.in_progress",
                "response.output_item.added",
                "response.function_call_arguments.delta",
                "response.function_call_arguments.done",
                "response.output_item.done",
                "response.completed",
            ]
        );
        // 工具 item 占 output_index 0（空文本块没有占用编号）
        let parsed = parse_all(&frames);
        assert_eq!(parsed[2].1["output_index"], json!(0));
        let completed = &parsed.last().unwrap().1["response"];
        assert_eq!(completed["output"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn block_start_with_initial_text_keeps_it() {
        let frames = run_stream(&[
            (
                "content_block_start",
                json!({"index": 0, "content_block": {"type": "text", "text": "开头"}}),
            ),
            (
                "content_block_delta",
                json!({"index": 0, "delta": {"type": "text_delta", "text": "结尾"}}),
            ),
            ("content_block_stop", json!({"index": 0})),
            ("message_stop", json!({})),
        ]);

        let parsed = parse_all(&frames);
        let done = parsed
            .iter()
            .find(|(n, _)| n == "response.output_text.done")
            .expect("缺少 output_text.done");
        assert_eq!(done.1["text"], json!("开头结尾"));
    }

    #[test]
    fn tool_call_stream_emits_arguments_events() {
        let frames = run_stream(&[
            ("message_start", json!({"message": {"id": "msg_up"}})),
            (
                "content_block_start",
                json!({"index": 0, "content_block": {"type": "tool_use", "id": "toolu_1", "name": "read_file"}}),
            ),
            (
                "content_block_delta",
                json!({"index": 0, "delta": {"type": "input_json_delta", "partial_json": "{\"path\""}}),
            ),
            (
                "content_block_delta",
                json!({"index": 0, "delta": {"type": "input_json_delta", "partial_json": ":\"a.rs\"}"}}),
            ),
            ("content_block_stop", json!({"index": 0})),
            (
                "message_delta",
                json!({"delta": {"stop_reason": "tool_use"}}),
            ),
            ("message_stop", json!({})),
        ]);

        assert_eq!(
            event_names(&frames),
            vec![
                "response.created",
                "response.in_progress",
                "response.output_item.added",
                "response.function_call_arguments.delta",
                "response.function_call_arguments.delta",
                "response.function_call_arguments.done",
                "response.output_item.done",
                "response.completed",
            ]
        );

        let parsed = parse_all(&frames);
        let added = &parsed[2].1["item"];
        assert_eq!(added["type"], json!("function_call"));
        assert_eq!(added["call_id"], json!("toolu_1"));
        assert_eq!(added["name"], json!("read_file"));
        assert_eq!(added["status"], json!("in_progress"));

        assert_eq!(parsed[5].1["arguments"], json!("{\"path\":\"a.rs\"}"));
        let done_item = &parsed[6].1["item"];
        assert_eq!(done_item["arguments"], json!("{\"path\":\"a.rs\"}"));
        assert_eq!(done_item["status"], json!("completed"));
        // 工具调用不产生 message item
        let completed = &parsed.last().unwrap().1["response"];
        assert_eq!(completed["output"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn tool_call_without_arguments_yields_empty_json_object() {
        let frames = run_stream(&[
            (
                "content_block_start",
                json!({"index": 0, "content_block": {"type": "tool_use", "id": "toolu_1", "name": "now"}}),
            ),
            ("content_block_stop", json!({"index": 0})),
            ("message_stop", json!({})),
        ]);
        let parsed = parse_all(&frames);
        let done = parsed
            .iter()
            .find(|(n, _)| n == "response.function_call_arguments.done")
            .expect("缺少 arguments.done");
        assert_eq!(done.1["arguments"], json!("{}"));
    }

    #[test]
    fn reasoning_stream_uses_distinct_output_index_and_hides_signature() {
        let frames = run_stream(&[
            ("message_start", json!({"message": {"id": "msg_up"}})),
            (
                "content_block_start",
                json!({"index": 0, "content_block": {"type": "thinking", "thinking": ""}}),
            ),
            (
                "content_block_delta",
                json!({"index": 0, "delta": {"type": "thinking_delta", "thinking": "先看文件"}}),
            ),
            (
                "content_block_delta",
                json!({"index": 0, "delta": {"type": "signature_delta", "signature": "A".repeat(120)}}),
            ),
            ("content_block_stop", json!({"index": 0})),
            (
                "content_block_start",
                json!({"index": 1, "content_block": {"type": "text", "text": ""}}),
            ),
            (
                "content_block_delta",
                json!({"index": 1, "delta": {"type": "text_delta", "text": "结论"}}),
            ),
            ("content_block_stop", json!({"index": 1})),
            ("message_stop", json!({})),
        ]);

        assert_eq!(
            event_names(&frames),
            vec![
                "response.created",
                "response.in_progress",
                "response.output_item.added",
                "response.reasoning_summary_part.added",
                "response.reasoning_summary_text.delta",
                "response.reasoning_summary_text.done",
                "response.reasoning_summary_part.done",
                "response.output_item.done",
                "response.output_item.added",
                "response.content_part.added",
                "response.output_text.delta",
                "response.output_text.done",
                "response.content_part.done",
                "response.output_item.done",
                "response.completed",
            ]
        );

        let parsed = parse_all(&frames);
        // reasoning 与文本必须占不同的 output_index
        assert_eq!(parsed[2].1["output_index"], json!(0));
        assert_eq!(parsed[8].1["output_index"], json!(1));
        assert_eq!(parsed[4].1["summary_index"], json!(0));

        // 伪造签名不得出现在任何下发帧中
        let joined = frames.concat();
        assert!(!joined.contains(&"A".repeat(100)));
        assert!(!joined.contains("signature"));
    }

    #[test]
    fn sequence_numbers_strictly_increase_across_mixed_blocks() {
        let frames = run_stream(&[
            ("message_start", json!({"message": {"id": "msg_up"}})),
            (
                "content_block_start",
                json!({"index": 0, "content_block": {"type": "thinking", "thinking": ""}}),
            ),
            (
                "content_block_delta",
                json!({"index": 0, "delta": {"type": "thinking_delta", "thinking": "t"}}),
            ),
            ("content_block_stop", json!({"index": 0})),
            (
                "content_block_start",
                json!({"index": 1, "content_block": {"type": "text", "text": ""}}),
            ),
            (
                "content_block_delta",
                json!({"index": 1, "delta": {"type": "text_delta", "text": "a"}}),
            ),
            ("content_block_stop", json!({"index": 1})),
            (
                "content_block_start",
                json!({"index": 2, "content_block": {"type": "tool_use", "id": "toolu_1", "name": "ls"}}),
            ),
            (
                "content_block_delta",
                json!({"index": 2, "delta": {"type": "input_json_delta", "partial_json": "{}"}}),
            ),
            ("content_block_stop", json!({"index": 2})),
            ("message_stop", json!({})),
        ]);

        let parsed = parse_all(&frames);
        let seqs: Vec<i64> = parsed
            .iter()
            .map(|(_, d)| d["sequence_number"].as_i64().expect("缺少 sequence_number"))
            .collect();
        assert_eq!(seqs, (0..seqs.len() as i64).collect::<Vec<_>>());
        // 三个块占三个不同的 output_index
        let completed = &parsed.last().unwrap().1["response"];
        assert_eq!(completed["output"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn truncated_stream_ends_with_response_incomplete() {
        for reason in ["max_tokens", "model_context_window_exceeded"] {
            let frames = run_stream(&[
                (
                    "content_block_start",
                    json!({"index": 0, "content_block": {"type": "text", "text": ""}}),
                ),
                (
                    "content_block_delta",
                    json!({"index": 0, "delta": {"type": "text_delta", "text": "半截"}}),
                ),
                ("content_block_stop", json!({"index": 0})),
                (
                    "message_delta",
                    json!({"delta": {"stop_reason": reason}, "usage": {"input_tokens": 1, "output_tokens": 1}}),
                ),
                ("message_stop", json!({})),
            ]);

            let names = event_names(&frames);
            assert_eq!(names.last().unwrap(), "response.incomplete", "{}", reason);
            assert!(
                !names.iter().any(|n| n == "response.completed"),
                "{}",
                reason
            );

            let (_, last) = parse_frame(frames.last().unwrap());
            assert_eq!(last["response"]["status"], json!("incomplete"));
            assert_eq!(
                last["response"]["incomplete_details"]["reason"],
                json!("max_output_tokens")
            );
        }
    }

    #[test]
    fn compaction_summary_drops_credits_footer() {
        // showSessionCredits 开启时，代理会在 end_turn 的文本末尾追加汇总行；
        // 压缩摘要会被编码后回传并注入后续上下文，不能带着它
        use base64::Engine as _;
        let text = "摘要正文\n\n*▸ Credits: turn 0.86 • session 8.73 | Time: 12s*";
        let mut conv = ResponsesStreamConverter::new_compaction("gpt-5.6-terra", HashSet::new());
        let mut frames = Vec::new();
        for (name, data) in text_block_events(text) {
            frames.extend(conv.on_event(name, &data));
        }
        frames.extend(conv.finish());
        let done = parse_all(&frames)
            .into_iter()
            .find(|(n, d)| n == "response.output_item.done" && d["item"]["type"] == "compaction")
            .expect("应产出 compaction item");
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(done.1["item"]["encrypted_content"].as_str().unwrap())
            .unwrap();
        assert_eq!(String::from_utf8(decoded).unwrap(), "摘要正文");
    }

    #[test]
    fn finish_is_idempotent() {
        let mut conv = ResponsesStreamConverter::new("gpt-5.6-terra", HashSet::new());
        conv.on_event("message_start", &json!({"message": {"id": "msg_up"}}));
        let first = conv.finish();
        assert_eq!(event_names(&first), vec!["response.completed"]);
        assert!(conv.finish().is_empty());
    }

    #[test]
    fn interrupted_stream_closes_open_items() {
        // 上游断开：只有 start + delta，没有 content_block_stop / message_stop
        let mut conv = ResponsesStreamConverter::new("gpt-5.6-terra", HashSet::new());
        let mut frames = conv.on_event(
            "content_block_start",
            &json!({"index": 0, "content_block": {"type": "text", "text": ""}}),
        );
        frames.extend(conv.on_event(
            "content_block_delta",
            &json!({"index": 0, "delta": {"type": "text_delta", "text": "半"}}),
        ));
        frames.extend(conv.finish());

        assert_eq!(
            event_names(&frames),
            vec![
                "response.created",
                "response.in_progress",
                "response.output_item.added",
                "response.content_part.added",
                "response.output_text.delta",
                "response.output_text.done",
                "response.content_part.done",
                "response.output_item.done",
                "response.completed",
            ]
        );
    }

    #[test]
    fn empty_stream_still_yields_created_and_completed() {
        let frames = run_stream(&[("message_stop", json!({}))]);
        assert_eq!(
            event_names(&frames),
            vec![
                "response.created",
                "response.in_progress",
                "response.completed",
            ]
        );
        let (_, last) = parse_frame(frames.last().unwrap());
        assert_eq!(last["response"]["output"], json!([]));
    }

    #[test]
    fn delta_without_block_start_is_lazily_opened() {
        let frames = run_stream(&[
            (
                "content_block_delta",
                json!({"index": 3, "delta": {"type": "text_delta", "text": "裸增量"}}),
            ),
            ("message_stop", json!({})),
        ]);
        assert_eq!(
            event_names(&frames),
            vec![
                "response.created",
                "response.in_progress",
                "response.output_item.added",
                "response.content_part.added",
                "response.output_text.delta",
                "response.output_text.done",
                "response.content_part.done",
                "response.output_item.done",
                "response.completed",
            ]
        );
    }

    #[test]
    fn orphan_arguments_delta_and_unknown_events_are_skipped() {
        let frames = run_stream(&[
            // 没有 tool_use 块就来的参数增量：拿不到 call_id / name，只能丢弃
            (
                "content_block_delta",
                json!({"index": 0, "delta": {"type": "input_json_delta", "partial_json": "{}"}}),
            ),
            (
                "content_block_delta",
                json!({"index": 0, "delta": {"type": "citations_delta", "citation": {}}}),
            ),
            (
                "content_block_start",
                json!({"index": 1, "content_block": {"type": "redacted_thinking", "data": "x"}}),
            ),
            ("content_block_stop", json!({"index": 9})),
            ("unknown_event", json!({})),
            ("message_stop", json!({})),
        ]);
        assert_eq!(
            event_names(&frames),
            vec![
                "response.created",
                "response.in_progress",
                "response.completed",
            ]
        );
    }

    #[test]
    fn upstream_error_event_terminates_without_completed() {
        let mut conv = ResponsesStreamConverter::new("gpt-5.6-terra", HashSet::new());
        let mut frames = conv.on_event("message_start", &json!({"message": {"id": "msg_up"}}));
        frames.extend(conv.on_event(
            "error",
            &json!({"error": {"type": "overloaded_error", "message": "上游繁忙"}}),
        ));
        // 错误已终止流，后续 finish 不再补 completed
        frames.extend(conv.finish());

        let names = event_names(&frames);
        assert_eq!(
            names,
            vec!["response.created", "response.in_progress", "error"]
        );
        let (_, err) = parse_frame(frames.last().unwrap());
        assert_eq!(err["message"], json!("上游繁忙"));
    }

    #[test]
    fn upstream_error_closes_open_items_before_terminating() {
        let mut conv = ResponsesStreamConverter::new("gpt-5.6-terra", HashSet::new());
        let mut frames = conv.on_event("message_start", &json!({"message": {"id": "msg_up"}}));
        // 文本块已打开但未收到 content_block_stop 就报错
        frames.extend(conv.on_event(
            "content_block_start",
            &json!({"index": 0, "content_block": {"type": "text", "text": "半截"}}),
        ));
        frames.extend(conv.on_event(
            "error",
            &json!({"error": {"type": "overloaded_error", "message": "上游繁忙"}}),
        ));
        frames.extend(conv.finish());

        let names = event_names(&frames);
        // added 必须有配对的 done，且 error 是最后一个事件
        assert_eq!(
            names
                .iter()
                .filter(|n| *n == "response.output_item.added")
                .count(),
            names
                .iter()
                .filter(|n| *n == "response.output_item.done")
                .count(),
        );
        assert_eq!(names.last().unwrap(), "error");
        assert!(!names.iter().any(|n| n == "response.completed"));
        assert!(!names.iter().any(|n| n == "response.incomplete"));

        // sequence_number 仍严格递增无跳号
        let seqs: Vec<i64> = parse_all(&frames)
            .iter()
            .map(|(_, d)| d["sequence_number"].as_i64().expect("缺少 sequence_number"))
            .collect();
        assert_eq!(seqs, (0..seqs.len() as i64).collect::<Vec<_>>());
    }

    #[test]
    fn error_after_finish_emits_nothing() {
        let mut conv = ResponsesStreamConverter::new("gpt-5.6-terra", HashSet::new());
        let _ = conv.on_event("message_start", &json!({"message": {"id": "msg_up"}}));
        let _ = conv.finish();
        let extra = conv.on_event(
            "error",
            &json!({"error": {"type": "overloaded_error", "message": "迟到的错误"}}),
        );
        assert!(extra.is_empty(), "finish 之后不应再下发任何帧");
    }

    #[test]
    fn plain_text_response_has_single_message_item() {
        let out = convert_non_stream(
            &json!({
                "id": "msg_up",
                "type": "message",
                "role": "assistant",
                "content": [{"type": "text", "text": "你好"}],
                "stop_reason": "end_turn",
                "usage": {"input_tokens": 12, "output_tokens": 3},
            }),
            "gpt-5-codex",
        );

        assert!(out["id"].as_str().unwrap().starts_with("resp_"));
        assert_eq!(out["object"], "response");
        assert!(out["created_at"].as_i64().unwrap() > 0);
        assert_eq!(out["status"], "completed");
        assert_eq!(out["model"], "gpt-5-codex");
        assert!(out.get("incomplete_details").is_none());

        let output = out["output"].as_array().unwrap();
        assert_eq!(output.len(), 1);
        assert_eq!(output[0]["type"], "message");
        assert!(output[0]["id"].as_str().unwrap().starts_with("msg_"));
        assert_eq!(output[0]["status"], "completed");
        assert_eq!(output[0]["role"], "assistant");
        assert_eq!(
            output[0]["content"],
            json!([{"type": "output_text", "text": "你好", "annotations": []}])
        );

        assert_eq!(
            out["usage"],
            json!({
                "input_tokens": 12, "output_tokens": 3, "total_tokens": 15,
                "input_tokens_details": {"cached_tokens": 0},
            })
        );
    }

    #[test]
    fn multiple_text_blocks_are_concatenated() {
        let out = convert_non_stream(
            &json!({
                "content": [
                    {"type": "text", "text": "前半"},
                    {"type": "text", "text": "后半"},
                ],
                "stop_reason": "end_turn",
            }),
            "gpt-5-codex",
        );
        assert_eq!(out["output"][0]["content"][0]["text"], "前半后半");
    }

    #[test]
    fn tool_use_becomes_function_call_item_without_message() {
        let out = convert_non_stream(
            &json!({
                "content": [{
                    "type": "tool_use",
                    "id": "toolu_1",
                    "name": "shell",
                    "input": {"cmd": "ls"},
                }],
                "stop_reason": "tool_use",
                "usage": {"input_tokens": 5, "output_tokens": 7},
            }),
            "gpt-5-codex",
        );

        let output = out["output"].as_array().unwrap();
        assert_eq!(output.len(), 1);
        assert_eq!(output[0]["type"], "function_call");
        assert!(output[0]["id"].as_str().unwrap().starts_with("fc_"));
        assert_eq!(output[0]["call_id"], "toolu_1");
        assert_eq!(output[0]["name"], "shell");
        assert_eq!(output[0]["arguments"], r#"{"cmd":"ls"}"#);
        assert_eq!(output[0]["status"], "completed");
        // 工具调用轮次仍是 completed —— 截断才用 incomplete
        assert_eq!(out["status"], "completed");
    }

    #[test]
    fn text_and_tool_use_keep_message_before_function_call() {
        let out = convert_non_stream(
            &json!({
                "content": [
                    {"type": "text", "text": "我来跑一下"},
                    {"type": "tool_use", "id": "toolu_1", "name": "shell", "input": {}},
                ],
                "stop_reason": "tool_use",
            }),
            "gpt-5-codex",
        );
        let output = out["output"].as_array().unwrap();
        assert_eq!(output.len(), 2);
        assert_eq!(output[0]["type"], "message");
        assert_eq!(output[1]["type"], "function_call");
    }

    #[test]
    fn parallel_tools_closed_in_reverse_keep_snapshot_output_indices() {
        let frames = run_stream(&[
            (
                "content_block_start",
                json!({"index": 8, "content_block": {"type": "tool_use", "id": "A", "name": "a"}}),
            ),
            (
                "content_block_start",
                json!({"index": 4, "content_block": {"type": "tool_use", "id": "B", "name": "b"}}),
            ),
            ("content_block_stop", json!({"index": 4})),
            ("content_block_stop", json!({"index": 8})),
            ("message_stop", json!({})),
        ]);
        let parsed = parse_all(&frames);
        let (terminal, data) = parsed.last().unwrap();
        assert_eq!(terminal, "response.completed");
        let output = data["response"]["output"].as_array().unwrap();
        assert_eq!(output.len(), 2);
        assert_eq!(output[0]["call_id"], "A");
        assert_eq!(output[1]["call_id"], "B");
        for (_, done) in parsed
            .iter()
            .filter(|(event, _)| event == "response.output_item.done")
        {
            let index = done["output_index"].as_u64().unwrap() as usize;
            assert_eq!(output[index], done["item"]);
        }
    }

    #[test]
    fn parallel_tool_uses_keep_distinct_call_ids() {
        let out = convert_non_stream(
            &json!({
                "content": [
                    {"type": "tool_use", "id": "toolu_1", "name": "a", "input": {}},
                    {"type": "tool_use", "id": "toolu_2", "name": "b", "input": {}},
                ],
                "stop_reason": "tool_use",
            }),
            "gpt-5-codex",
        );
        let output = out["output"].as_array().unwrap();
        assert_eq!(output.len(), 2);
        assert_eq!(output[0]["call_id"], "toolu_1");
        assert_eq!(output[1]["call_id"], "toolu_2");
        assert_ne!(output[0]["id"], output[1]["id"]);
    }

    #[test]
    fn thinking_becomes_reasoning_item_ahead_of_message() {
        let out = convert_non_stream(
            &json!({
                "content": [
                    {"type": "thinking", "thinking": "先看目录", "signature": "A".repeat(120)},
                    {"type": "text", "text": "结论"},
                ],
                "stop_reason": "end_turn",
            }),
            "gpt-5-codex",
        );

        let output = out["output"].as_array().unwrap();
        assert_eq!(output.len(), 2);
        assert_eq!(output[0]["type"], "reasoning");
        assert!(output[0]["id"].as_str().unwrap().starts_with("rs_"));
        assert_eq!(
            output[0]["summary"],
            json!([{"type": "summary_text", "text": "先看目录"}])
        );
        assert_eq!(output[1]["type"], "message");

        // 伪造签名不得出现在任何位置
        let serialized = out.to_string();
        assert!(!serialized.contains(&"A".repeat(100)));
        assert!(!serialized.contains("signature"));
    }

    #[test]
    fn max_tokens_stop_reason_yields_incomplete_status() {
        for reason in ["max_tokens", "model_context_window_exceeded"] {
            let out = convert_non_stream(
                &json!({
                    "content": [{"type": "text", "text": "半句"}],
                    "stop_reason": reason,
                }),
                "gpt-5-codex",
            );
            assert_eq!(out["status"], "incomplete", "stop_reason={reason}");
            assert_eq!(
                out["incomplete_details"],
                json!({"reason": "max_output_tokens"}),
                "stop_reason={reason}"
            );
            // 已产出的内容仍要保留
            assert_eq!(out["output"][0]["content"][0]["text"], "半句");
        }
    }

    #[test]
    fn input_tokens_include_cached_input() {
        // 与 chat 侧同一口径：input_tokens 须为输入总量，命中部分另列 cached_tokens
        let out = convert_non_stream(
            &json!({
                "stop_reason": "end_turn",
                "usage": {
                    "input_tokens": 100, "output_tokens": 7,
                    "cache_creation_input_tokens": 300,
                    "cache_read_input_tokens": 600,
                },
            }),
            "gpt-5-codex",
        );
        assert_eq!(
            out["usage"],
            json!({
                "input_tokens": 1000, "output_tokens": 7, "total_tokens": 1007,
                "input_tokens_details": {"cached_tokens": 600},
            })
        );
    }

    #[test]
    fn missing_usage_and_content_still_yields_valid_response() {
        let out = convert_non_stream(&json!({"stop_reason": "end_turn"}), "gpt-5-codex");
        assert_eq!(out["status"], "completed");
        assert_eq!(out["output"], json!([]));
        assert_eq!(
            out["usage"],
            json!({
                "input_tokens": 0, "output_tokens": 0, "total_tokens": 0,
                "input_tokens_details": {"cached_tokens": 0},
            })
        );
    }

    #[test]
    fn unknown_block_type_is_skipped() {
        let out = convert_non_stream(
            &json!({
                "content": [
                    {"type": "brand_new_block", "foo": 1},
                    {"type": "text", "text": "ok"},
                ],
                "stop_reason": "end_turn",
            }),
            "gpt-5-codex",
        );
        let output = out["output"].as_array().unwrap();
        assert_eq!(output.len(), 1);
        assert_eq!(output[0]["content"][0]["text"], "ok");
    }

    #[test]
    fn tool_use_missing_id_or_name_is_skipped() {
        let out = convert_non_stream(
            &json!({
                "content": [
                    {"type": "tool_use", "name": "no_id", "input": {}},
                    {"type": "tool_use", "id": "toolu_1", "input": {}},
                ],
                "stop_reason": "tool_use",
            }),
            "gpt-5-codex",
        );
        assert_eq!(out["output"], json!([]));
    }

    #[test]
    fn custom_tool_call_is_restored_with_free_text_input() {
        let out = super::convert_non_stream(
            &json!({
                "content": [
                    {"type": "tool_use", "id": "toolu_1", "name": "exec",
                     "input": {"input": "tools.read_file({path: 'demo.txt'})"}},
                    {"type": "tool_use", "id": "toolu_2", "name": "wait", "input": {"ms": 100}},
                ],
                "stop_reason": "tool_use",
            }),
            "gpt-5.6-terra",
            &custom_names(&["exec"]),
            &NamespaceMap::new(),
        );
        let output = out["output"].as_array().unwrap();
        assert_eq!(output[0]["type"], "custom_tool_call");
        assert_eq!(output[0]["call_id"], "toolu_1");
        assert_eq!(output[0]["name"], "exec");
        // 降级 schema 的包装被剥掉，客户端拿到原始自由文本
        assert_eq!(output[0]["input"], "tools.read_file({path: 'demo.txt'})");
        assert!(output[0].get("arguments").is_none());
        assert!(output[0]["id"].as_str().unwrap().starts_with("ctc_"));
        // 未声明为 custom 的工具仍走 function_call
        assert_eq!(output[1]["type"], "function_call");
        assert_eq!(output[1]["arguments"], "{\"ms\":100}");
    }

    #[test]
    fn custom_tool_input_falls_back_to_raw_json_when_schema_ignored() {
        let out = super::convert_non_stream(
            &json!({
                "content": [{"type": "tool_use", "id": "toolu_1", "name": "exec",
                             "input": {"cmd": "ls", "cwd": "/tmp"}}],
                "stop_reason": "tool_use",
            }),
            "gpt-5.6-terra",
            &custom_names(&["exec"]),
            &NamespaceMap::new(),
        );
        // 模型没照降级 schema 作答时不能给空串，整段 JSON 原样交给客户端
        assert_eq!(
            out["output"][0]["input"],
            "{\"cmd\":\"ls\",\"cwd\":\"/tmp\"}"
        );
    }

    #[test]
    fn custom_tool_stream_emits_custom_tool_call_input_events() {
        let frames = run_stream_with_custom(&tool_block_events("exec"), custom_names(&["exec"]));
        assert_eq!(
            event_names(&frames),
            vec![
                "response.created",
                "response.in_progress",
                "response.output_item.added",
                // 参数增量是包装 JSON 的碎片，攒到收尾才下发解包后的原文
                "response.custom_tool_call_input.delta",
                "response.custom_tool_call_input.done",
                "response.output_item.done",
                "response.completed",
            ]
        );

        let parsed = parse_all(&frames);
        assert_eq!(parsed[2].1["item"]["type"], json!("custom_tool_call"));
        assert_eq!(parsed[2].1["item"]["input"], json!(""));
        assert_eq!(parsed[3].1["delta"], json!("ls -la"));
        assert_eq!(parsed[4].1["input"], json!("ls -la"));
        assert_eq!(parsed[5].1["item"]["type"], json!("custom_tool_call"));
        assert_eq!(parsed[5].1["item"]["call_id"], json!("toolu_1"));
        assert_eq!(parsed[5].1["item"]["input"], json!("ls -la"));
        assert_eq!(parsed[5].1["item"]["status"], json!("completed"));
        // 快照里也是 custom_tool_call
        assert_eq!(
            parsed[6].1["response"]["output"][0]["type"],
            json!("custom_tool_call")
        );
        for (i, (_, data)) in parsed.iter().enumerate() {
            assert_eq!(data["sequence_number"], json!(i as i64));
        }
    }

    #[test]
    fn non_custom_tool_stream_keeps_function_call_events() {
        // 同一组事件在未声明 custom 时必须仍走 function_call 事件族（零回归）
        let frames = run_stream(&tool_block_events("exec"));
        assert_eq!(
            event_names(&frames),
            vec![
                "response.created",
                "response.in_progress",
                "response.output_item.added",
                "response.function_call_arguments.delta",
                "response.function_call_arguments.delta",
                "response.function_call_arguments.done",
                "response.output_item.done",
                "response.completed",
            ]
        );
        let parsed = parse_all(&frames);
        assert_eq!(parsed[5].1["arguments"], json!("{\"input\":\"ls -la\"}"));
    }

    #[test]
    fn interrupted_custom_tool_stream_yields_partial_json_as_input() {
        let mut conv = ResponsesStreamConverter::new("gpt-5.6-terra", custom_names(&["exec"]));
        conv.on_event(
            "content_block_start",
            &json!({"index": 0, "content_block": {"type": "tool_use", "id": "toolu_1", "name": "exec"}}),
        );
        conv.on_event(
            "content_block_delta",
            &json!({"index": 0, "delta": {"type": "input_json_delta", "partial_json": "{\"input\":\"ls"}}),
        );
        let frames = conv.finish();
        let parsed = parse_all(&frames);
        // 半截 JSON 解不出 input 字段，原样下发而不是丢空串
        let done = parsed
            .iter()
            .find(|(n, _)| n == "response.custom_tool_call_input.done")
            .expect("应有 input.done 事件");
        assert_eq!(done.1["input"], json!("{\"input\":\"ls"));
    }

    fn dbhub_namespaces() -> NamespaceMap {
        [(
            "mcp__dbhub__execute_sql".to_string(),
            ("mcp__dbhub".to_string(), "execute_sql".to_string()),
        )]
        .into_iter()
        .collect()
    }

    #[test]
    fn namespaced_tool_use_is_restored_to_namespace_and_leaf_name() {
        let out = super::convert_non_stream(
            &json!({
                "content": [
                    {"type": "tool_use", "id": "toolu_1", "name": "mcp__dbhub__execute_sql",
                     "input": {"sql": "select 1"}},
                    {"type": "tool_use", "id": "toolu_2", "name": "wait", "input": {}},
                ],
                "stop_reason": "tool_use",
            }),
            "gpt-5.6-terra",
            &HashSet::new(),
            &dbhub_namespaces(),
        );
        let output = out["output"].as_array().unwrap();
        // Codex 按 {namespace, name} 严格匹配：name 必须是叶子名，namespace 单独成字段
        assert_eq!(output[0]["type"], "function_call");
        assert_eq!(output[0]["name"], "execute_sql");
        assert_eq!(output[0]["namespace"], "mcp__dbhub");
        assert_eq!(output[0]["call_id"], "toolu_1");
        // 不在映射里的工具保持原样，且不带 namespace 字段
        assert_eq!(output[1]["name"], "wait");
        assert!(output[1].get("namespace").is_none());
    }

    #[test]
    fn namespaced_tool_stream_carries_namespace_on_added_done_and_completed() {
        let mut conv = ResponsesStreamConverter::new("gpt-5.6-terra", HashSet::new())
            .with_namespaces(dbhub_namespaces());
        let mut frames = Vec::new();
        for (name, data) in [
            (
                "content_block_start",
                json!({"index": 0, "content_block": {"type": "tool_use", "id": "toolu_1",
                                                      "name": "mcp__dbhub__execute_sql"}}),
            ),
            (
                "content_block_delta",
                json!({"index": 0, "delta": {"type": "input_json_delta",
                                              "partial_json": "{\"sql\":\"select 1\"}"}}),
            ),
            ("content_block_stop", json!({"index": 0})),
            ("message_stop", json!({})),
        ] {
            frames.extend(conv.on_event(name, &data));
        }
        frames.extend(conv.finish());
        let parsed = parse_all(&frames);

        let fc_items: Vec<&Value> = parsed
            .iter()
            .filter(|(n, d)| {
                n.starts_with("response.output_item.") && d["item"]["type"] == "function_call"
            })
            .map(|(_, d)| &d["item"])
            .collect();
        assert_eq!(fc_items.len(), 2, "added + done 各一次");
        for item in fc_items {
            assert_eq!(item["name"], "execute_sql");
            assert_eq!(item["namespace"], "mcp__dbhub");
        }
        let completed = parsed
            .iter()
            .find(|(n, _)| n == "response.completed")
            .expect("应有 completed 事件");
        let output = &completed.1["response"]["output"][0];
        assert_eq!(output["name"], "execute_sql");
        assert_eq!(output["namespace"], "mcp__dbhub");
        assert_eq!(output["arguments"], "{\"sql\":\"select 1\"}");
    }

    #[test]
    fn namespaced_tool_call_round_trips_through_request_and_response() {
        use crate::openai::responses_request::convert;

        // 第一轮：Codex 声明 MCP namespace 工具
        let tools = json!([{"type": "namespace", "name": "mcp__dbhub", "tools": [
            {"type": "function", "name": "execute_sql",
             "parameters": {"type": "object", "properties": {}}},
        ]}]);
        let first = convert(&json!({
            "model": "gpt-5.6-terra", "input": "查一下", "tools": tools,
        }))
        .unwrap();
        let declared = first.anthropic_body["tools"][0]["name"]
            .as_str()
            .unwrap()
            .to_string();

        // 上游按声明的扁平名回调，响应侧拆回 {namespace, name}
        let resp = super::convert_non_stream(
            &json!({
                "content": [{"type": "tool_use", "id": "toolu_1", "name": declared, "input": {}}],
                "stop_reason": "tool_use",
            }),
            "gpt-5.6-terra",
            &first.custom_tools,
            &first.namespaced_tools,
        );
        let call = resp["output"][0].clone();
        assert_eq!(call["namespace"], "mcp__dbhub");
        assert_eq!(call["name"], "execute_sql");

        // 第二轮：Codex 把该 function_call 原样回放进 input，必须能还原成同一个扁平名
        let second = convert(&json!({
            "model": "gpt-5.6-terra",
            "input": [
                {"type": "message", "role": "user", "content": "查一下"},
                call,
                {"type": "function_call_output", "call_id": "toolu_1", "output": "ok"},
            ],
            "tools": tools,
        }))
        .unwrap();
        let replayed = second.anthropic_body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["content"].as_array())
            .flatten()
            .find(|b| b["type"] == "tool_use")
            .expect("回放的调用应转成 tool_use")["name"]
            .clone();
        assert_eq!(replayed, json!(declared));
    }

    #[test]
    fn compaction_stream_preserves_continuous_sequence_and_handles_missing_start_or_stop() {
        // 回归 Codex remote compaction v2 四重协议修复：
        // 1) 无 message_start 时不吞掉 response.created / response.in_progress
        // 2) sequence_number 严格从 0 连续递增 [0, 1, 2, 3, 4]
        // 3) 流结束前未收到 content_block_stop 时不泄漏普通 message 的 .done 帧
        // 4) max_tokens 截断时发出 response.incomplete 而非 response.completed
        let mut conv = ResponsesStreamConverter::new_compaction("gpt-5.6-terra", HashSet::new());
        let mut frames = Vec::new();
        for (name, data) in [
            (
                "content_block_start",
                json!({"index": 0, "content_block": {"type": "text", "text": "Part A "}}),
            ),
            (
                "content_block_delta",
                json!({"index": 0, "delta": {"type": "text_delta", "text": "Part B"}}),
            ),
            // 故意省略 content_block_stop 模拟流提前结束
            (
                "message_delta",
                json!({"delta": {"stop_reason": "max_tokens"}, "usage": {"output_tokens": 9}}),
            ),
            ("message_stop", json!({})),
        ] {
            frames.extend(conv.on_event(name, &data));
        }
        frames.extend(conv.finish());

        let parsed = parse_all(&frames);
        let names: Vec<&str> = parsed.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "response.created",
                "response.in_progress",
                "response.output_item.added",
                "response.output_item.done",
                "response.incomplete",
            ]
        );
        let seqs: Vec<i64> = parsed
            .iter()
            .map(|(_, d)| d["sequence_number"].as_i64().unwrap())
            .collect();
        assert_eq!(seqs, vec![0, 1, 2, 3, 4], "sequence_number 必须严格连续");
        assert_eq!(parsed[2].1["item"]["type"], "compaction");
        assert_eq!(parsed[3].1["item"]["type"], "compaction");
        assert_eq!(parsed[4].1["response"]["status"], "incomplete");
    }
}
