//! 非流式 content 组装：thinking/text/tool_use 块构建、原生推理聚合、output usage 收尾与 web_search 桥接单步状态转移。

use crate::kiro::model::events::{Event, ReasoningContentEvent};
use crate::token;
use serde_json::json;

use super::super::bridge::{PendingSearch, parse_bridge_query};

/// 组装非流式响应的 content 数组
///
/// 块顺序与流式路径一致：thinking → text → tool_use。
///
/// 返回 `(content, thinking_only)`。`thinking_only` 为 true 表示整段响应只有
/// thinking、既无可见文本也无工具调用 —— 此时补一个占位空格 text 块，避免客户端
/// 把 content 判定为空响应而卡住（流式路径在 `generate_final_events` 里有等价
/// 兜底）。调用方需据此把 `stop_reason` 调整为 `max_tokens`。
pub(crate) fn build_non_stream_content(
    thinking_content: &str,
    text_content: &str,
    tool_uses: Vec<serde_json::Value>,
) -> (Vec<serde_json::Value>, bool) {
    let thinking_only =
        !thinking_content.is_empty() && text_content.is_empty() && tool_uses.is_empty();

    let mut content: Vec<serde_json::Value> = Vec::new();

    // 旧文本标签路径没有真实签名，保留原有兼容实现。
    if !thinking_content.is_empty() {
        content.push(json!({
            "type": "thinking",
            "thinking": thinking_content,
            "signature": crate::anthropic::stream::generate_fake_signature()
        }));
    }

    let visible = if thinking_only { " " } else { text_content };
    if !visible.is_empty() {
        content.push(json!({
            "type": "text",
            "text": visible
        }));
    }

    content.extend(tool_uses);
    (content, thinking_only)
}

/// 剔除响应内容中的 thinking 块（账号关闭 thinking 时调用，须在构建内容之后）
pub(super) fn drop_thinking_blocks(content: &mut Vec<serde_json::Value>) {
    content.retain(|b| b["type"] != "thinking");
}

/// 统计传入内容中的 thinking 块 token（BPE 口径）。
/// 计费统计传入剔除前内容；落库观测统计传入剔除后内容。
/// 无 thinking 块或仅有 0 token 空块
/// （signature-only）时返回 None（未产生有效思考，与流式落库语义一致）。
pub(super) fn count_thinking_tokens(content: &[serde_json::Value]) -> Option<i32> {
    let mut total = 0i32;
    for block in content {
        if block["type"] == "thinking"
            && let Some(text) = block["thinking"].as_str()
        {
            total += token::count_tokens(text) as i32;
        }
    }
    // 与流式 `(tokens > 0).then_some(tokens)` 对齐：signature-only 空块（0 token）落 None
    (total > 0).then_some(total)
}

/// 分离客户端输出、计费输出与存留 thinking 观测值。
pub(super) fn finalize_non_stream_output_usage(
    mut content: Vec<serde_json::Value>,
    thinking_suppressed: bool,
    intercepted_input: &str,
    include_thinking: bool,
) -> (Vec<serde_json::Value>, i32, i32, Option<i32>) {
    let billed_thinking_tokens = count_thinking_tokens(&content).unwrap_or(0);
    if thinking_suppressed {
        drop_thinking_blocks(&mut content);
    }
    let thinking_token_count = count_thinking_tokens(&content);
    // BPE 真值，与流式 output_full_text 同口径；空串计 0
    let intercepted_output_tokens = token::count_tokens(intercepted_input) as i32;
    let visible_output_tokens = token::estimate_output_tokens(&content) + intercepted_output_tokens;
    let billed_output_tokens = visible_output_tokens + billed_thinking_tokens;
    let output_tokens = if include_thinking {
        visible_output_tokens + thinking_token_count.unwrap_or(0)
    } else {
        visible_output_tokens
    };
    (
        content,
        output_tokens,
        billed_output_tokens,
        thinking_token_count,
    )
}

pub(super) fn flush_native_reasoning(
    pending: &mut ReasoningContentEvent,
    blocks: &mut Vec<serde_json::Value>,
) {
    if pending.text.is_empty() && pending.signature.is_empty() {
        return;
    }
    let reasoning = std::mem::take(pending);
    blocks.push(json!({
        "type": "thinking",
        "thinking": reasoning.text,
        "signature": reasoning.signature
    }));
}

pub(super) fn collect_native_reasoning(
    event: &Event,
    pending: &mut ReasoningContentEvent,
    blocks: &mut Vec<serde_json::Value>,
) {
    match event {
        Event::ReasoningContent(reasoning) => {
            pending.text.push_str(&reasoning.text);
            pending.signature.push_str(&reasoning.signature);
        }
        Event::AssistantResponse(response) if !response.content.is_empty() => {
            flush_native_reasoning(pending, blocks);
        }
        Event::ToolUse(_) => flush_native_reasoning(pending, blocks),
        _ => {}
    }
}

pub(super) fn split_non_stream_thinking(
    text_content: &str,
    has_native_thinking: bool,
) -> (String, String) {
    if has_native_thinking {
        (String::new(), text_content.to_string())
    } else {
        crate::anthropic::stream::split_thinking_and_visible(text_content)
    }
}

pub(super) fn build_non_stream_content_with_native(
    mut native_blocks: Vec<serde_json::Value>,
    thinking_content: &str,
    text_content: &str,
    tool_uses: Vec<serde_json::Value>,
) -> (Vec<serde_json::Value>, bool) {
    let native_only = !native_blocks.is_empty() && text_content.is_empty() && tool_uses.is_empty();
    let (mut content, thinking_only) =
        build_non_stream_content(thinking_content, text_content, tool_uses);
    if native_only && content.is_empty() {
        content.push(json!({"type": "text", "text": " "}));
    }
    native_blocks.append(&mut content);
    (native_blocks, thinking_only || native_only)
}

/// 非流式桥接的单步状态转移（D4 非流式段）
///
/// 与流式 `bridge_handle_event` 的语义对齐，返回 `(intercepted, completed)`：
/// - `intercepted = true`：该 toolUse 被桥接截获，调用方不得再按普通 tool_use 处理
///   （不置 has_tool_use、不 push tool_uses，避免 stop_reason 误覆盖）
/// - `completed = Some(PendingSearch)`：本次 toolUse.stop 使截获完成，query 已解析，
///   调用方在事件循环读取完毕后统一执行 MCP → 续请求
///
/// `rounds_used >= max_rounds`（轮次耗尽）或 `max_rounds == 0`（非桥接请求）时
/// 不截获，web_search toolUse 按普通路径透传（D8）。
pub(crate) fn non_stream_bridge_step(
    collecting: &mut Option<(String, String)>,
    rounds_used: usize,
    max_rounds: usize,
    tu: &crate::kiro::model::events::ToolUseEvent,
) -> (bool, Option<PendingSearch>) {
    // 已在聚合中：继续累积（无论是否 web_search 名称，按 tool_use_id 归属判定）
    if let Some((id, buffer)) = collecting.as_mut() {
        if tu.tool_use_id == *id {
            buffer.push_str(&tu.input);
            if tu.stop {
                let (id, buf) = collecting.take().expect("collecting 已判定存在");
                let query = parse_bridge_query(&buf);
                return (
                    true,
                    Some(PendingSearch {
                        tool_use_id: id,
                        query,
                    }),
                );
            }
            return (true, None);
        }
        // 其他工具的事件不干扰当前聚合
        return (false, None);
    }

    // 新的 web_search toolUse 且轮次未达上限 → 开始截获
    if tu.name == "web_search" && rounds_used < max_rounds {
        if tu.stop {
            // 单事件完整调用，直接完成截获
            let query = parse_bridge_query(&tu.input);
            return (
                true,
                Some(PendingSearch {
                    tool_use_id: tu.tool_use_id.clone(),
                    query,
                }),
            );
        }
        *collecting = Some((tu.tool_use_id.clone(), tu.input.clone()));
        return (true, None);
    }

    (false, None)
}
