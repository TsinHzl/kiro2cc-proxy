//! 按模型确定计量窗口、空响应阈值及输出 Token 口径。
/// https://kiro.dev/docs/models/（2026-12-24）。按实际路由 ID 查标称窗口，
/// 不作为请求准入条件或上游报错中的最大输入量。
pub(crate) fn context_window_for_model(model: &str) -> i32 {
    match crate::anthropic::converter::map_model(model).as_deref() {
        Some("deepseek-3.2") => 128_000,
        Some(
            "claude-opus-4.5" | "claude-sonnet-4.5" | "claude-sonnet-4" | "claude-haiku-4.5"
            | "minimax-m2.5" | "minimax-m2.1" | "glm-5",
        ) => 200_000,
        Some("qwen3-coder-next") => 256_000,
        Some("grok-4.7") => 500_000,
        // 其余已公布型号均为 1M；Auto 和未公布型号沿用原有 1M 兜底。
        _ => 1_000_000,
    }
}

/// 空响应判定为「上下文过大」的输入 token 阈值（取窗口的 28%）。
///
/// 实测 input≈297K 时上游已频繁返回空/极短响应（4~13 tokens 无工具调用），
/// 取窗口的 28%（≈280K for 1M 窗口）作为判定阈值。
pub(crate) fn empty_response_oversized_threshold(model: &str) -> i32 {
    context_window_for_model(model) * 28 / 100
}

/// "近似空响应"的 output token 阈值。
///
/// 当上下文压力大时，模型可能返回极短的无意义文本（如 4~13 tokens）而非工具调用，
/// 导致客户端 agentic 循环卡住。output < 此阈值且无工具调用时，视为近似空响应。
pub(crate) const NEAR_EMPTY_OUTPUT_THRESHOLD: i32 = 30;

/// 对客户端上报的 output_tokens 是否包含 thinking（config `outputTokensIncludeThinking`）。
///
/// Anthropic 官方 `usage.output_tokens` 含 thinking 并按输出单价计费；下游按 usage
/// 计费的网关（如 sub2api）只取上报值，不含 thinking 会系统性少算。默认 false 保持既有行为。
static OUTPUT_TOKENS_INCLUDE_THINKING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// 设置 output_tokens 是否含 thinking（main.rs 启动时按 config 调用）。
pub fn set_output_tokens_include_thinking(enabled: bool) {
    OUTPUT_TOKENS_INCLUDE_THINKING.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

/// 读取 output_tokens 是否含 thinking。
pub fn output_tokens_include_thinking() -> bool {
    OUTPUT_TOKENS_INCLUDE_THINKING.load(std::sync::atomic::Ordering::Relaxed)
}

pub(crate) fn cap_input_tokens(
    context_input_tokens: i32,
    _local_estimate: i32,
    model: &str,
) -> i32 {
    let cap = context_window_for_model(model);
    // #59：达到本地窗口只告警，不改写上游正常完成的 stop_reason。
    if context_input_tokens >= cap {
        tracing::warn!(
            model,
            estimated = context_input_tokens,
            window = cap,
            "本地估算输入已达模型窗口，仅限制计量值"
        );
    }
    context_input_tokens.clamp(1, cap)
}

pub fn cap_input_tokens_pub(context_input_tokens: i32, local_estimate: i32, model: &str) -> i32 {
    cap_input_tokens(context_input_tokens, local_estimate, model)
}
