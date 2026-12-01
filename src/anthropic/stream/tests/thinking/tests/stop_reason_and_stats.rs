//! stop_reason 优先级（tool_use / max_tokens / 上下文窗口）与 thinking token 统计（自 thinking.rs 拆分，纯代码搬移）。

use super::*;

/// 复现 bug: max_tokens 先被设置，随后出现 tool_use。
/// 期望 stop_reason == "tool_use"（tool_use 优先级最高），
/// 当前实现会错误地保留 "max_tokens"，导致客户端只渲染不执行工具。
#[test]
fn repro_max_tokens_then_tool_use_must_be_tool_use() {
    let mut ctx = StreamContext::new_with_thinking("test-model", 1, false);
    let _ = ctx.generate_initial_events();

    // 先收到 ContentLengthExceededException → 设 max_tokens
    ctx.process_kiro_event(&crate::kiro::model::events::Event::Exception {
        exception_type: "ContentLengthExceededException".to_string(),
        message: "too long".to_string(),
    });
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
