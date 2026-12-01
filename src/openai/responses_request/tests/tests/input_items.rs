//! Responses 请求转换：instructions / input item、函数调用与孤立输出、参数降级（自 tests.rs 拆分，纯代码搬移）。

use super::*;

#[test]
fn instructions_become_system_and_string_input_becomes_user_message() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "instructions": "You are Codex.",
        "input": "list files",
    }));
    assert_eq!(r.client_model, "gpt-5-codex");
    assert!(!r.stream);
    assert_eq!(r.anthropic_body["model"], "gpt-5.6-terra");
    assert_eq!(r.anthropic_body["max_tokens"], DEFAULT_MAX_TOKENS);
    assert_eq!(
        r.anthropic_body["system"],
        json!([{"type": "text", "text": "You are Codex."}])
    );
    assert_eq!(
        r.anthropic_body["messages"],
        json!([{"role": "user", "content": [{"type": "text", "text": "list files"}]}])
    );
    assert!(r.anthropic_body.get("tools").is_none());
    assert!(r.anthropic_body.get("thinking").is_none());
}

#[test]
fn freeform_tool_description_gets_adaptation_note() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "input": "hi",
        "tools": [{
            "type": "custom", "name": "shell",
            "description": "Send raw text, not JSON.",
        }],
    }));
    let tool = &r.anthropic_body["tools"][0];
    let desc = tool["description"].as_str().unwrap();
    assert!(
        desc.starts_with("Send raw text, not JSON."),
        "原描述须保留在前：{desc}"
    );
    assert!(
        desc.ends_with(FREEFORM_ADAPTATION_NOTE),
        "须追加适配说明：{desc}"
    );
    assert_eq!(tool["input_schema"]["additionalProperties"], false);
}

#[test]
fn max_output_tokens_maps_to_max_tokens() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "input": "hi",
        "max_output_tokens": 8192,
    }));
    assert_eq!(r.anthropic_body["max_tokens"], 8192);
}

#[test]
fn rejects_missing_model_and_input() {
    assert!(convert(&json!({"input": "hi"})).is_err());
    assert!(convert(&json!({"model": "  ", "input": "hi"})).is_err());
    assert!(convert(&json!({"model": "gpt-5-codex"})).is_err());
    assert!(convert(&json!({"model": "gpt-5-codex", "input": []})).is_err());
    // 只有 reasoning item：没有任何可转换内容
    assert!(
        convert(&json!({
            "model": "gpt-5-codex",
            "input": [{"type": "reasoning", "summary": []}],
        }))
        .is_err()
    );
}

#[test]
fn rejects_stateful_request_with_previous_response_id() {
    let err = convert(&json!({
        "model": "gpt-5-codex",
        "input": "hi",
        "previous_response_id": "resp_abc123",
    }))
    .expect_err("有状态请求应被拒绝");
    assert!(err.contains("previous_response_id"));
}

#[test]
fn empty_or_null_previous_response_id_is_accepted() {
    assert!(
        convert(&json!({"model": "gpt-5-codex", "input": "hi", "previous_response_id": null}))
            .is_ok()
    );
    assert!(
        convert(&json!({"model": "gpt-5-codex", "input": "hi", "previous_response_id": ""}))
            .is_ok()
    );
}

#[test]
fn message_items_carry_input_and_output_text() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "input": [
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "第一问"}]},
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "第一答"}]},
            {"role": "user", "content": "第二问"},
        ],
    }));
    assert_eq!(
        r.anthropic_body["messages"],
        json!([
            {"role": "user", "content": [{"type": "text", "text": "第一问"}]},
            {"role": "assistant", "content": [{"type": "text", "text": "第一答"}]},
            {"role": "user", "content": [{"type": "text", "text": "第二问"}]},
        ])
    );
}

#[test]
fn developer_message_item_goes_to_system() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "instructions": "base",
        "input": [
            {"type": "message", "role": "developer", "content": [{"type": "input_text", "text": "extra"}]},
            {"type": "message", "role": "user", "content": "go"},
        ],
    }));
    assert_eq!(
        r.anthropic_body["system"],
        json!([
            {"type": "text", "text": "base"},
            {"type": "text", "text": "extra"},
        ])
    );
}

#[test]
fn function_call_and_output_form_tool_roundtrip() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "input": [
            {"type": "message", "role": "user", "content": "读一下 README"},
            {
                "type": "function_call",
                "call_id": "call_1",
                "name": "read_file",
                "arguments": "{\"path\":\"README.md\"}",
            },
            {"type": "function_call_output", "call_id": "call_1", "output": "# Title"},
        ],
    }));
    assert_eq!(
        r.anthropic_body["messages"],
        json!([
            {"role": "user", "content": [{"type": "text", "text": "读一下 README"}]},
            {"role": "assistant", "content": [{
                "type": "tool_use",
                "id": "call_1",
                "name": "read_file",
                "input": {"path": "README.md"},
            }]},
            {"role": "user", "content": [{
                "type": "tool_result",
                "tool_use_id": "call_1",
                "content": "# Title",
            }]},
        ])
    );
}

#[test]
fn parallel_function_calls_merge_into_one_assistant_message() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "input": [
            {"type": "message", "role": "user", "content": "go"},
            {"type": "function_call", "call_id": "c1", "name": "a", "arguments": "{}"},
            {"type": "function_call", "call_id": "c2", "name": "b", "arguments": "{}"},
            {"type": "function_call_output", "call_id": "c1", "output": "ra"},
            {"type": "function_call_output", "call_id": "c2", "output": "rb"},
        ],
    }));
    let messages = r.anthropic_body["messages"].as_array().unwrap();
    // user / assistant(2 个 tool_use) / user(2 个 tool_result)
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[1]["content"].as_array().unwrap().len(), 2);
    assert_eq!(messages[2]["content"].as_array().unwrap().len(), 2);
}

#[test]
fn custom_tool_call_wraps_free_text_input() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "input": [
            {"type": "message", "role": "user", "content": "跑个命令"},
            {"type": "custom_tool_call", "call_id": "call_x", "name": "shell", "input": "ls -la"},
            {"type": "custom_tool_call_output", "call_id": "call_x", "output": "total 0"},
        ],
    }));
    let messages = r.anthropic_body["messages"].as_array().unwrap();
    assert_eq!(
        messages[1]["content"][0],
        json!({
            "type": "tool_use",
            "id": "call_x",
            "name": "shell",
            "input": {"input": "ls -la"},
        })
    );
    assert_eq!(
        messages[2]["content"][0],
        json!({
            "type": "tool_result",
            "tool_use_id": "call_x",
            "content": "total 0",
        })
    );
}

#[test]
fn tool_items_missing_call_id_or_name_are_skipped() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "input": [
            {"type": "message", "role": "user", "content": "go"},
            {"type": "function_call", "name": "no_id", "arguments": "{}"},
            {"type": "function_call", "call_id": "c1", "arguments": "{}"},
            {"type": "function_call_output", "output": "orphan"},
        ],
    }));
    // 缺 call_id 的 function_call 被跳过；没有配对调用的输出降级为 user 文本，不丢上下文
    assert_eq!(
        r.anthropic_body["messages"],
        json!([{"role": "user", "content": [
            {"type": "text", "text": "go"},
            {"type": "text", "text": "<tool_output>orphan</tool_output>"},
        ]}])
    );
}

// ---------- 孤立 function_call_output（issue #66：Codex Desktop 0.167 的界面状态注入） ----------

#[test]
fn orphan_function_call_output_becomes_user_text_in_history() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "input": [
            {"type": "message", "role": "user", "content": "跑 ls"},
            {
                "type": "function_call_output",
                "id": "fco_1",
                "name": "codex_apps_open_page",
                "namespace": "agent",
                "output": "{\"page_id\":null}",
            },
            {"type": "function_call", "call_id": "call_1", "name": "shell", "arguments": "{}"},
            {"type": "function_call_output", "call_id": "call_1", "output": "total 0"},
            {
                "type": "function_call_output",
                "id": "fco_2",
                "name": "browser_tabs",
                "namespace": "agent",
                "output": "tabs",
            },
        ],
    }));
    assert_eq!(
        r.anthropic_body["messages"],
        json!([
            {"role": "user", "content": [
                {"type": "text", "text": "跑 ls"},
                {"type": "text", "text": "<codex_apps_open_page>{\"page_id\":null}</codex_apps_open_page>"},
            ]},
            {"role": "assistant", "content": [{
                "type": "tool_use", "id": "call_1", "name": "shell", "input": {},
            }]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "call_1", "content": "total 0"},
                {"type": "text", "text": "<browser_tabs>tabs</browser_tabs>"},
            ]},
        ])
    );
}

#[test]
fn orphan_output_with_unknown_call_id_is_text_not_tool_result() {
    // 有 call_id 但前文没有对应调用（历史被截断等），同样不能发成 tool_result
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "input": [
            {"type": "message", "role": "user", "content": "go"},
            {"type": "function_call_output", "call_id": "call_gone", "output": "late"},
        ],
    }));
    let text = r.anthropic_body["messages"].to_string();
    assert!(!text.contains("tool_result"), "{text}");
    assert!(text.contains("<tool_output>late</tool_output>"), "{text}");
}

#[test]
fn orphan_output_with_empty_content_is_dropped() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "input": [
            {"type": "message", "role": "user", "content": "go"},
            {"type": "function_call_output", "id": "fco_1", "name": "x", "output": ""},
        ],
    }));
    assert_eq!(
        r.anthropic_body["messages"],
        json!([{"role": "user", "content": [{"type": "text", "text": "go"}]}])
    );
}

#[test]
fn orphan_output_label_is_sanitized() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "input": [
            {"type": "message", "role": "user", "content": "go"},
            {"type": "function_call_output", "name": "a</b> <c>", "output": "x"},
        ],
    }));
    assert!(
        r.anthropic_body["messages"]
            .to_string()
            .contains("<abc>x</abc>")
    );
}

#[test]
fn invalid_arguments_json_degrades_to_empty_object() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "input": [
            {"type": "message", "role": "user", "content": "go"},
            {"type": "function_call", "call_id": "c1", "name": "t", "arguments": "{not json"},
        ],
    }));
    assert_eq!(
        r.anthropic_body["messages"][1]["content"][0]["input"],
        json!({})
    );
}
