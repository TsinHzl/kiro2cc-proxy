use super::*;

fn convert_ok(body: Value) -> ConvertedChatRequest {
    convert(&body).expect("转换应成功")
}

#[test]
fn maps_model_and_defaults() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "messages": [{"role": "user", "content": "hi"}],
    }));
    assert_eq!(r.client_model, "gpt-5-codex");
    assert!(!r.stream);
    assert!(!r.include_usage);
    assert_eq!(r.anthropic_body["model"], "gpt-5.6-terra");
    assert_eq!(r.anthropic_body["max_tokens"], DEFAULT_MAX_TOKENS);
    assert_eq!(r.anthropic_body["stream"], false);
    assert_eq!(
        r.anthropic_body["messages"],
        json!([{"role": "user", "content": [{"type": "text", "text": "hi"}]}])
    );
    assert!(r.anthropic_body.get("system").is_none());
    assert!(r.anthropic_body.get("tools").is_none());
}

#[test]
fn rejects_missing_model_and_messages() {
    assert!(convert(&json!({"messages": [{"role": "user", "content": "x"}]})).is_err());
    assert!(convert(&json!({"model": "", "messages": []})).is_err());
    assert!(convert(&json!({"model": "gpt-5-codex"})).is_err());
    assert!(convert(&json!({"model": "gpt-5-codex", "messages": []})).is_err());
}

#[test]
fn rejects_messages_that_convert_to_nothing() {
    // 非空入参但转换后无任何 user/assistant 消息，须在本层拒绝而非把空 messages 发给下游
    for messages in [
        json!([{"role": "system", "content": "only system"}]),
        json!([{"role": "user", "content": ""}]),
        json!([{"role": "unknown_role", "content": "x"}]),
    ] {
        let err = convert(&json!({"model": "gpt-5-codex", "messages": messages}))
            .expect_err("应拒绝转换后为空的 messages");
        assert!(err.contains("messages"), "错误信息应指向 messages：{err}");
    }
}

#[test]
fn max_completion_tokens_wins_over_max_tokens() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "max_tokens": 100,
        "max_completion_tokens": 4096,
        "messages": [{"role": "user", "content": "hi"}],
    }));
    assert_eq!(r.anthropic_body["max_tokens"], 4096);
}

#[test]
fn legacy_max_tokens_still_honored() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "max_tokens": 256,
        "messages": [{"role": "user", "content": "hi"}],
    }));
    assert_eq!(r.anthropic_body["max_tokens"], 256);
}

#[test]
fn system_and_developer_go_to_system_field() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "messages": [
            {"role": "system", "content": "be brief"},
            {"role": "developer", "content": "use rust"},
            {"role": "user", "content": "hi"},
        ],
    }));
    assert_eq!(
        r.anthropic_body["system"],
        json!([
            {"type": "text", "text": "be brief"},
            {"type": "text", "text": "use rust"},
        ])
    );
    // system / developer 不得出现在 messages 中
    let messages = r.anthropic_body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["role"], "user");
}

#[test]
fn stream_options_include_usage_is_read() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "stream": true,
        "stream_options": {"include_usage": true},
        "messages": [{"role": "user", "content": "hi"}],
    }));
    assert!(r.stream);
    assert!(r.include_usage);
    assert_eq!(r.anthropic_body["stream"], true);
}

#[test]
fn converts_nested_function_tool_declaration() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "messages": [{"role": "user", "content": "hi"}],
        "tools": [{
            "type": "function",
            "function": {
                "name": "get_weather",
                "description": "查天气",
                "parameters": {"type": "object", "properties": {"city": {"type": "string"}}},
            },
        }],
    }));
    assert_eq!(
        r.anthropic_body["tools"],
        json!([{
            "name": "get_weather",
            "description": "查天气",
            "input_schema": {"type": "object", "properties": {"city": {"type": "string"}}},
        }])
    );
}

#[test]
fn converts_flat_function_tool_declaration() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "messages": [{"role": "user", "content": "hi"}],
        "tools": [{"type": "function", "name": "ls", "parameters": {"type": "object"}}],
    }));
    assert_eq!(r.anthropic_body["tools"][0]["name"], "ls");
    assert_eq!(r.anthropic_body["tools"][0]["description"], "");
    assert_eq!(
        r.anthropic_body["tools"][0]["input_schema"],
        json!({"type": "object"})
    );
}

#[test]
fn tool_without_parameters_gets_empty_object_schema() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "messages": [{"role": "user", "content": "hi"}],
        "tools": [{"type": "function", "function": {"name": "noop"}}],
    }));
    assert_eq!(
        r.anthropic_body["tools"][0]["input_schema"],
        json!({"type": "object", "properties": {}})
    );
}

#[test]
fn tool_message_becomes_user_tool_result() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "messages": [
            {"role": "user", "content": "天气?"},
            {"role": "assistant", "tool_calls": [{
                "id": "toolu_x",
                "type": "function",
                "function": {"name": "get_weather", "arguments": "{\"city\":\"SH\"}"},
            }]},
            {"role": "tool", "tool_call_id": "toolu_x", "content": "18°C"},
        ],
    }));
    assert_eq!(
        r.anthropic_body["messages"],
        json!([
            {"role": "user", "content": [{"type": "text", "text": "天气?"}]},
            {"role": "assistant", "content": [
                {"type": "tool_use", "id": "toolu_x", "name": "get_weather", "input": {"city": "SH"}},
            ]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "toolu_x", "content": "18°C"},
            ]},
        ])
    );
}

#[test]
fn parallel_tool_results_merge_into_one_user_message() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "messages": [
            {"role": "user", "content": "go"},
            {"role": "assistant", "tool_calls": [
                {"id": "a", "type": "function", "function": {"name": "f", "arguments": "{}"}},
                {"id": "b", "type": "function", "function": {"name": "g", "arguments": "{}"}},
            ]},
            {"role": "tool", "tool_call_id": "a", "content": "1"},
            {"role": "tool", "tool_call_id": "b", "content": "2"},
        ],
    }));
    let messages = r.anthropic_body["messages"].as_array().unwrap();
    // 两条 tool 消息必须合并为一条 user 消息，否则上游会拒绝非交替结构
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[2]["role"], "user");
    assert_eq!(messages[2]["content"].as_array().unwrap().len(), 2);
    assert_eq!(messages[1]["content"].as_array().unwrap().len(), 2);
}

#[test]
fn assistant_text_and_tool_call_coexist() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "messages": [
            {"role": "user", "content": "hi"},
            {"role": "assistant", "content": "让我查一下", "tool_calls": [{
                "id": "t1", "type": "function",
                "function": {"name": "f", "arguments": "{\"k\":1}"},
            }]},
        ],
    }));
    assert_eq!(
        r.anthropic_body["messages"][1]["content"],
        json!([
            {"type": "text", "text": "让我查一下"},
            {"type": "tool_use", "id": "t1", "name": "f", "input": {"k": 1}},
        ])
    );
}

#[test]
fn malformed_tool_arguments_degrade_to_empty_input() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "messages": [
            {"role": "user", "content": "hi"},
            {"role": "assistant", "tool_calls": [{
                "id": "t1", "type": "function",
                "function": {"name": "f", "arguments": "{broken"},
            }]},
        ],
    }));
    assert_eq!(
        r.anthropic_body["messages"][1]["content"][0]["input"],
        json!({})
    );
}

#[test]
fn multimodal_data_url_image_converts_to_base64_source() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "messages": [{"role": "user", "content": [
            {"type": "text", "text": "这是什么"},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,QUJD"}},
        ]}],
    }));
    assert_eq!(
        r.anthropic_body["messages"][0]["content"],
        json!([
            {"type": "text", "text": "这是什么"},
            {"type": "image", "source": {
                "type": "base64", "media_type": "image/png", "data": "QUJD",
            }},
        ])
    );
}

#[test]
fn remote_image_url_degrades_to_text_placeholder() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "messages": [{"role": "user", "content": [
            {"type": "image_url", "image_url": {"url": "https://x/y.png"}},
        ]}],
    }));
    assert_eq!(
        r.anthropic_body["messages"][0]["content"],
        json!([{"type": "text", "text": "[image: https://x/y.png]"}])
    );
}

#[test]
fn reasoning_effort_maps_to_thinking() {
    for (effort, budget) in [("low", 4096), ("medium", 12000), ("high", 24576)] {
        let r = convert_ok(json!({
            "model": "gpt-5-codex",
            "reasoning_effort": effort,
            "messages": [{"role": "user", "content": "hi"}],
        }));
        assert_eq!(
            r.anthropic_body["thinking"],
            json!({"type": "enabled", "budget_tokens": budget}),
            "effort={effort}"
        );
    }
}

#[test]
fn thinking_budget_is_clamped_below_max_tokens() {
    // max_tokens=8192 容不下 high 的 24576，须下调到 8191 而不是原样发给上游
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "max_tokens": 8192,
        "reasoning_effort": "high",
        "messages": [{"role": "user", "content": "hi"}],
    }));
    assert_eq!(
        r.anthropic_body["thinking"],
        json!({"type": "enabled", "budget_tokens": 8191})
    );
}

#[test]
fn thinking_omitted_when_max_tokens_too_small_for_budget() {
    // 收敛后不足 MIN_THINKING_BUDGET，整体不开推理
    for max_tokens in [1, 512, MIN_THINKING_BUDGET] {
        let r = convert_ok(json!({
            "model": "gpt-5-codex",
            "max_tokens": max_tokens,
            "reasoning_effort": "high",
            "messages": [{"role": "user", "content": "hi"}],
        }));
        assert!(
            r.anthropic_body.get("thinking").is_none(),
            "max_tokens={max_tokens} 时不应带 thinking"
        );
    }
}

#[test]
fn minimal_and_unknown_reasoning_effort_omit_thinking() {
    for effort in ["minimal", "none", "ultra"] {
        let r = convert_ok(json!({
            "model": "gpt-5-codex",
            "reasoning_effort": effort,
            "messages": [{"role": "user", "content": "hi"}],
        }));
        assert!(
            r.anthropic_body.get("thinking").is_none(),
            "effort={effort} 不应产生 thinking"
        );
    }
}

#[test]
fn tool_choice_never_reaches_anthropic_body() {
    // 非 auto 时只记 WARN，不写入下游请求（下游无读取点）
    for choice in [
        json!("required"),
        json!("none"),
        json!({"type": "function"}),
    ] {
        let r = convert_ok(json!({
            "model": "gpt-5-codex",
            "tool_choice": choice,
            "messages": [{"role": "user", "content": "hi"}],
        }));
        assert!(r.anthropic_body.get("tool_choice").is_none());
    }
}

#[test]
fn user_field_maps_to_metadata_user_id() {
    // user 非空 → 写入 metadata.user_id（下游 converter 据此派生稳定 conversationId）
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "user": "8bb5523b-ec7c-4540-a9ca-beb6d79f1552",
        "messages": [{"role": "user", "content": "hi"}],
    }));
    assert_eq!(
        r.anthropic_body["metadata"]["user_id"],
        "8bb5523b-ec7c-4540-a9ca-beb6d79f1552"
    );

    // user 缺失 / 空串 / 纯空白 → 不产生 metadata
    for user in [None, Some(""), Some("   ")] {
        let mut body = json!({
            "model": "gpt-5-codex",
            "messages": [{"role": "user", "content": "hi"}],
        });
        if let Some(u) = user {
            body["user"] = json!(u);
        }
        let r = convert_ok(body);
        assert!(
            r.anthropic_body.get("metadata").is_none(),
            "user={user:?} 不应产生 metadata"
        );
    }

    // 超长 user（> 256 字符）→ 截断到 256 字符（防止异常客户端传入超大字符串）
    let long_user = "a".repeat(300);
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "user": long_user,
        "messages": [{"role": "user", "content": "hi"}],
    }));
    assert_eq!(
        r.anthropic_body["metadata"]["user_id"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        256,
        "超长 user 应截断到 256 字符"
    );
}

#[test]
fn non_uuid_user_keeps_stable_conversation_id_across_calls() {
    // 非 UUID user（如 user-123）无法走 metadata 解析路径，落到 fallback 派生；
    // fallback 依赖首条消息，同一请求体连续两次转换必须得到相同 conversationId
    // （旧实现 metadata 解析失败退化为随机 UUID，导致每轮全价）
    let body = json!({
        "model": "gpt-5-codex",
        "user": "user-123",
        "messages": [{"role": "user", "content": "hi"}],
    });
    let r1 = convert_ok(body.clone());
    let r2 = convert_ok(body);
    assert_eq!(
        r1.anthropic_body["metadata"]["user_id"],
        json!("user-123"),
        "非 UUID user 也应原样透传为 metadata.user_id"
    );
    // 经下游 converter 验证 fallback 兜底链路：同 body 两次转换 conversationId 一致
    let anthropic1: crate::anthropic::types::MessagesRequest =
        serde_json::from_value(r1.anthropic_body.clone()).expect("anthropic body 应可反序列化");
    let anthropic2: crate::anthropic::types::MessagesRequest =
        serde_json::from_value(r2.anthropic_body).expect("anthropic body 应可反序列化");
    let kiro1 = crate::anthropic::convert_request(&anthropic1).expect("转换 Kiro 请求应成功");
    let kiro2 = crate::anthropic::convert_request(&anthropic2).expect("转换 Kiro 请求应成功");
    assert_eq!(
        kiro1.conversation_state.conversation_id, kiro2.conversation_state.conversation_id,
        "非 UUID user 同一请求体连续两次转换必须派生相同 conversationId"
    );
}

#[test]
fn unknown_role_is_skipped() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "messages": [
            {"role": "user", "content": "hi"},
            {"role": "mystery", "content": "???"},
        ],
    }));
    assert_eq!(r.anthropic_body["messages"].as_array().unwrap().len(), 1);
}

#[test]
fn tool_message_without_call_id_degrades_to_user_text() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "messages": [{"role": "tool", "content": "orphan"}],
    }));
    assert_eq!(
        r.anthropic_body["messages"],
        json!([{"role": "user", "content": [{"type": "text", "text": "orphan"}]}])
    );
}
