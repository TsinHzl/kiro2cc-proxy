//! Responses 请求转换：reasoning / stream / user 等选项映射，以及工具输出中的图片处理（自 tests.rs 拆分，纯代码搬移）。

use super::*;

#[test]
fn reasoning_effort_maps_to_thinking() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "input": "hi",
        "reasoning": {"effort": "high", "summary": "auto"},
    }));
    assert_eq!(
        r.anthropic_body["thinking"],
        json!({"type": "enabled", "budget_tokens": 24576})
    );

    let minimal = convert_ok(json!({
        "model": "gpt-5-codex",
        "input": "hi",
        "reasoning": {"effort": "minimal"},
    }));
    assert!(minimal.anthropic_body.get("thinking").is_none());
}

#[test]
fn encrypted_content_include_is_ignored() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "input": "hi",
        "include": ["reasoning.encrypted_content"],
        "store": false,
        "parallel_tool_calls": false,
    }));
    // include / store / parallel_tool_calls 都不该出现在下游请求体里
    let obj = r.anthropic_body.as_object().unwrap();
    assert!(!obj.contains_key("include"));
    assert!(!obj.contains_key("store"));
    assert!(!obj.contains_key("parallel_tool_calls"));
    assert_eq!(obj.len(), 4); // model / max_tokens / messages / stream
}

#[test]
fn tool_choice_other_than_auto_still_converts() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "input": "hi",
        "tool_choice": {"type": "function", "name": "read_file"},
    }));
    // tool_choice 下游无读取点，只 WARN 留痕，不写入请求体
    assert!(r.anthropic_body.get("tool_choice").is_none());
}

#[test]
fn input_image_data_url_becomes_image_block() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "input": [{
            "type": "message",
            "role": "user",
            "content": [
                {"type": "input_text", "text": "看图"},
                {"type": "input_image", "image_url": "data:image/png;base64,AAAA"},
            ],
        }],
    }));
    assert_eq!(
        r.anthropic_body["messages"][0]["content"][1],
        json!({
            "type": "image",
            "source": {"type": "base64", "media_type": "image/png", "data": "AAAA"},
        })
    );
}

#[test]
fn stream_flag_is_propagated() {
    let r = convert_ok(json!({"model": "gpt-5-codex", "input": "hi", "stream": true}));
    assert!(r.stream);
    assert_eq!(r.anthropic_body["stream"], true);
}

#[test]
fn user_field_maps_to_metadata_user_id() {
    // user 非空 → 写入 metadata.user_id（下游 converter 据此派生稳定 conversationId）
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "user": "8bb5523b-ec7c-4540-a9ca-beb6d79f1552",
        "input": "hi",
    }));
    assert_eq!(
        r.anthropic_body["metadata"]["user_id"],
        "8bb5523b-ec7c-4540-a9ca-beb6d79f1552"
    );

    // user 缺失 / 空串 / 纯空白 → 不产生 metadata
    for user in [None, Some(""), Some("   ")] {
        let mut body = json!({
            "model": "gpt-5-codex",
            "input": "hi",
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
}

#[test]
fn non_uuid_user_keeps_stable_conversation_id_across_calls() {
    // 非 UUID user（如 user-123）无法走 metadata 解析路径，落到 fallback 派生；
    // fallback 依赖首条消息，同一请求体连续两次转换必须得到相同 conversationId
    let body = json!({
        "model": "gpt-5-codex",
        "user": "user-123",
        "input": "hi",
    });
    let r1 = convert_ok(body.clone());
    let r2 = convert_ok(body);
    assert_eq!(
        r1.anthropic_body["metadata"]["user_id"],
        json!("user-123"),
        "非 UUID user 也应原样透传为 metadata.user_id"
    );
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
fn unknown_item_types_and_parts_are_skipped() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "input": [
            {"type": "brand_new_item", "foo": 1},
            {"type": "message", "role": "user", "content": [
                {"type": "input_audio", "data": "x"},
                {"type": "input_text", "text": "still here"},
            ]},
        ],
    }));
    assert_eq!(
        r.anthropic_body["messages"],
        json!([{"role": "user", "content": [{"type": "text", "text": "still here"}]}])
    );
}

// ---------- function_call_output 内嵌图片（Codex view_image / 截图类工具） ----------

fn tool_output_request(output: Value) -> Value {
    json!({
        "model": "gpt-5-codex",
        "input": [
            {"type": "message", "role": "user", "content": "看一下截图"},
            {"type": "function_call", "call_id": "call_img", "name": "view_image", "arguments": "{}"},
            {"type": "function_call_output", "call_id": "call_img", "output": output},
        ],
    })
}

fn tool_result_content(r: &ConvertedResponsesRequest) -> Value {
    r.anthropic_body["messages"][2]["content"][0]["content"].clone()
}

#[test]
fn function_call_output_image_only_becomes_image_block() {
    let r = convert_ok(tool_output_request(json!([
        {"type": "input_image", "image_url": "data:image/png;base64,QUJD"},
    ])));
    assert_eq!(
        tool_result_content(&r),
        json!([{
            "type": "image",
            "source": {"type": "base64", "media_type": "image/png", "data": "QUJD"},
        }])
    );
}

#[test]
fn function_call_output_mixed_text_and_image_keeps_order() {
    let r = convert_ok(tool_output_request(json!([
        {"type": "input_text", "text": "before"},
        {"type": "input_image", "image_url": "data:image/jpeg;base64,REVG"},
        "after",
    ])));
    assert_eq!(
        tool_result_content(&r),
        json!([
            {"type": "text", "text": "before"},
            {"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": "REVG"}},
            {"type": "text", "text": "after"},
        ])
    );
}

#[test]
fn function_call_output_remote_image_url_degrades_to_text_placeholder() {
    let r = convert_ok(tool_output_request(json!([
        {"type": "input_image", "image_url": "https://example.com/a.png"},
    ])));
    assert_eq!(
        tool_result_content(&r),
        json!([{"type": "text", "text": "[image: https://example.com/a.png]"}])
    );
}

#[test]
fn function_call_output_unconvertible_image_leaves_placeholder_not_empty_content() {
    // 缺 image_url / image_url 为空串：不能被静默丢弃成空 content 数组
    let r = convert_ok(tool_output_request(json!([
        {"type": "input_image"},
        {"type": "input_image", "image_url": ""},
    ])));
    let placeholder =
        json!({"type": "text", "text": "[image omitted: missing or empty image_url]"});
    assert_eq!(tool_result_content(&r), json!([placeholder, placeholder]));
}

#[test]
fn function_call_output_text_only_array_stays_flattened_string() {
    let r = convert_ok(tool_output_request(json!([
        {"type": "input_text", "text": "a"},
        {"type": "output_text", "text": "b"},
        {"output": "c"},
    ])));
    assert_eq!(tool_result_content(&r), json!("a\nb\nc"));
}

#[test]
fn function_call_output_image_reaches_kiro_images() {
    let r = convert_ok(tool_output_request(json!([
        {"type": "input_image", "image_url": "data:image/png;base64,QUJD"},
    ])));
    let anthropic: crate::anthropic::types::MessagesRequest =
        serde_json::from_value(r.anthropic_body).expect("anthropic body 应可反序列化");
    let kiro = crate::anthropic::convert_request(&anthropic).expect("转换 Kiro 请求应成功");
    let current = &kiro.conversation_state.current_message.user_input_message;
    assert_eq!(current.images.len(), 1, "工具图片应进入 Kiro images");
    assert_eq!(current.images[0].source.bytes, "QUJD");
    let results = &current.user_input_message_context.tool_results;
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].tool_use_id, "call_img");
}
