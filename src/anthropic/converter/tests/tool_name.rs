//! 超长工具名缩短/还原测试（issue #84：上游工具名上限 64 字符，65 字符起 400）
#![cfg(test)]

use super::super::convert::convert_request;
use super::super::tool_name::{MAX_TOOL_NAME_LEN, restore_tool_name, shorten_tool_name};
use crate::anthropic::types::MessagesRequest;

/// issue #84 中真实出现的 MCP 工具名前缀（44 个字符）
const MCP_PREFIX: &str = "mcp__plugin_optimus-frontend_avalonia-docs__";

fn long_name(suffix: &str) -> String {
    format!("{MCP_PREFIX}{suffix}")
}

#[test]
fn test_names_within_limit_are_unchanged() {
    assert_eq!(shorten_tool_name("Read"), "Read");
    let exact = "a".repeat(MAX_TOOL_NAME_LEN);
    assert_eq!(shorten_tool_name(&exact), exact);
    // 恰好 64 个字符的真实名（issue 实测可通过上游）
    let real = long_name("search_avalonia_docs");
    assert_eq!(real.chars().count(), 64);
    assert_eq!(shorten_tool_name(&real), real);
}

#[test]
fn test_long_name_is_shortened_to_limit_and_restorable() {
    // issue #84 中 74 / 71 / 69 个字符的真实工具名
    for suffix in [
        "lookup_wpf_to_avalonia_mapping",
        "setup_avalonia_devtools_mcp",
        "get_avalonia_licensing_info",
        "get_avalonia_expert_rules",
    ] {
        let original = long_name(suffix);
        assert!(original.chars().count() > MAX_TOOL_NAME_LEN);

        let short = shorten_tool_name(&original);
        assert_eq!(short.chars().count(), MAX_TOOL_NAME_LEN, "{short}");
        assert!(
            short
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
            "{short}"
        );
        // 保留可读前缀，便于日志和排障
        assert!(short.starts_with(&original[..MAX_TOOL_NAME_LEN - 9]));
        assert_eq!(restore_tool_name(&short), original);
    }
}

#[test]
fn test_shortening_is_deterministic() {
    // 跨请求逐字节稳定，是 prompt cache 前缀不漂移的前提
    let original = long_name("lookup_wpf_to_avalonia_mapping");
    assert_eq!(shorten_tool_name(&original), shorten_tool_name(&original));
}

#[test]
fn test_long_names_sharing_prefix_do_not_collide() {
    // 前 55 个字符完全相同，只在尾部不同
    let a = format!("{}A", "x".repeat(70));
    let b = format!("{}B", "x".repeat(70));
    let (sa, sb) = (shorten_tool_name(&a), shorten_tool_name(&b));
    assert_ne!(sa, sb);
    assert_eq!(restore_tool_name(&sa), a);
    assert_eq!(restore_tool_name(&sb), b);
}

#[test]
fn test_oversized_name_is_shortened_but_not_registered() {
    // 超过登记上限的原名不进还原表，避免请求方用超长名撑大常驻内存
    let huge = format!("{MCP_PREFIX}{}", "z".repeat(4096));
    let short = shorten_tool_name(&huge);
    assert_eq!(short.chars().count(), MAX_TOOL_NAME_LEN);
    assert_eq!(restore_tool_name(&short), short);
}

#[test]
fn test_restore_leaves_unknown_names_untouched() {
    assert_eq!(restore_tool_name("Read"), "Read");
    // 恰好 64 个字符但不是缩短产物（未登记）：原样返回
    let exact = long_name("search_avalonia_docs");
    assert_eq!(restore_tool_name(&exact), exact);
}

fn request_with_messages(tools: &[String], messages: serde_json::Value) -> MessagesRequest {
    let tools: Vec<_> = tools
        .iter()
        .map(|n| {
            serde_json::json!({
                "name": n,
                "description": "test tool",
                "input_schema": {"type": "object", "properties": {}}
            })
        })
        .collect();
    serde_json::from_value(serde_json::json!({
        "model": "claude-sonnet-4",
        "max_tokens": 1024,
        "messages": messages,
        "tools": tools
    }))
    .unwrap()
}

#[test]
fn test_convert_request_shortens_tool_definitions() {
    let long = long_name("lookup_wpf_to_avalonia_mapping");
    let ok = long_name("migrate_to_xpf");
    let req = request_with_messages(
        &[long.clone(), ok.clone()],
        serde_json::json!([{"role": "user", "content": "hi"}]),
    );

    let state = convert_request(&req).unwrap().conversation_state;
    let names: Vec<_> = state
        .current_message
        .user_input_message
        .user_input_message_context
        .tools
        .iter()
        .map(|t| t.tool_specification.name.clone())
        .collect();

    assert_eq!(names.len(), 2);
    assert!(names.iter().all(|n| n.chars().count() <= MAX_TOOL_NAME_LEN));
    assert_eq!(names[0], shorten_tool_name(&long));
    // 未超限的工具名不动
    assert_eq!(names[1], ok);
}

#[test]
fn test_convert_request_shortens_history_tool_use_consistently() {
    // 历史里用过超长工具：history 中的名字必须与 tools 定义里的缩短名一致，
    // 且不能因名字对不上而额外生成占位工具
    let long = long_name("lookup_wpf_to_avalonia_mapping");
    let req = request_with_messages(
        std::slice::from_ref(&long),
        serde_json::json!([
            {"role": "user", "content": "look it up"},
            {"role": "assistant", "content": [
                {"type": "tool_use", "id": "toolu_1", "name": long, "input": {"q": "x"}}
            ]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "toolu_1", "content": "done"}
            ]}
        ]),
    );

    let state = convert_request(&req).unwrap().conversation_state;
    let short = shorten_tool_name(&long);

    let tools = &state
        .current_message
        .user_input_message
        .user_input_message_context
        .tools;
    assert_eq!(tools.len(), 1, "不应生成多余的占位工具");
    assert_eq!(tools[0].tool_specification.name, short);

    let used: Vec<_> = state
        .history
        .iter()
        .filter_map(|m| match m {
            crate::kiro::model::requests::conversation::Message::Assistant(a) => {
                a.assistant_response_message.tool_uses.as_ref()
            }
            _ => None,
        })
        .flatten()
        .map(|u| u.name.clone())
        .collect();
    assert_eq!(used, vec![short]);
}

#[test]
fn test_convert_request_history_only_long_tool_gets_short_placeholder() {
    // 历史里引用了 tools 列表中不存在的超长工具：占位工具也要用缩短名
    let long = long_name("get_avalonia_licensing_info");
    let req = request_with_messages(
        &["Read".to_string()],
        serde_json::json!([
            {"role": "user", "content": "go"},
            {"role": "assistant", "content": [
                {"type": "tool_use", "id": "toolu_9", "name": long, "input": {}}
            ]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "toolu_9", "content": "ok"}
            ]}
        ]),
    );

    let state = convert_request(&req).unwrap().conversation_state;
    let names: Vec<_> = state
        .current_message
        .user_input_message
        .user_input_message_context
        .tools
        .iter()
        .map(|t| t.tool_specification.name.clone())
        .collect();
    assert!(names.contains(&shorten_tool_name(&long)));
    assert!(names.iter().all(|n| n.chars().count() <= MAX_TOOL_NAME_LEN));
}
