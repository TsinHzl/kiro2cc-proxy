//! Responses 流式转换：事件序列、文本 / 工具 / 推理 item、截断与中断收尾（自 tests.rs 拆分，纯代码搬移）。

use super::*;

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
