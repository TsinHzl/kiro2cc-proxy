//! Responses 非流式转换：message / function_call / reasoning item 组装与 usage、状态映射（自 tests.rs 拆分，纯代码搬移）。

use super::*;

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
