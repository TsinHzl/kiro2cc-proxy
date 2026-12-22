// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 「支持模型」页面的公开定价表
//!
//! 数值取自各模型厂商官方定价（经 models.dev 官方 provider 数据与厂商官网交叉核对），
//! 单位美元 / 百万 tokens，只用于页面展示。
//!
//! 未收录的模型一律返回 `None`，页面显示「—」——**不设兜底价**：兜底价会被误读为官方定价，
//! 而缓存读取为 0 更会被误读为「缓存免费」。
//!
//! 与 `crate::model::usage::pricing` 相互独立：后者是结合 Kiro credits 反推费用的估算口径，
//! 服务于用量报表；本表不参与计费，也不影响任何请求链路。

#[cfg(test)]
use serde::Deserialize;
use serde::Serialize;

/// 单个模型的公开定价（美元 / 百万 tokens）
#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(test, derive(Deserialize))]
#[serde(rename_all = "camelCase")]
pub struct ModelPricing {
    /// 未命中缓存的输入单价
    pub input: f64,
    /// 命中缓存的输入（缓存读取）单价
    pub cache_read: f64,
    /// 输出单价
    pub output: f64,
}

const fn p(input: f64, cache_read: f64, output: f64) -> ModelPricing {
    ModelPricing {
        input,
        cache_read,
        output,
    }
}

/// Codex 标准档参考价，用于管理端展示和用量费用估算。
pub(crate) fn codex_model_pricing(id: &str) -> Option<ModelPricing> {
    match id {
        "gpt-6.3-astra" | "gpt-6.2-astra" => Some(p(8.0, 0.4, 40.0)),
        "gpt-6.2-sol" => Some(p(2.0, 0.1, 10.0)),
        "gpt-6-astra" => Some(p(10.0, 1.0, 50.0)),
        "gpt-6-sol" => Some(p(2.0, 0.2, 10.0)),
        "gpt-6-luna" => Some(p(0.1, 0.01, 0.5)),
        "gpt-5.6-sol" | "gpt-5.5" => Some(p(5.0, 0.5, 30.0)),
        "gpt-5.6-terra" => Some(p(2.0, 0.2, 12.0)),
        "gpt-5.6-luna" => Some(p(0.2, 0.02, 1.2)),
        "gpt-5.3-codex-spark" => Some(p(1.25, 0.125, 10.0)),
        "codex-auto-review" => Some(p(2.5, 0.25, 15.0)),
        "gpt-reserve" => Some(p(1.0, 0.0, 2.0)), // CodexProxy 默认参考价
        _ => None,
    }
}

/// 返回模型公开定价；`auto` 是本代理的智能路由伪模型，没有对应的上游模型，返回 `None`。
/// 未收录的模型同样返回 `None`（页面显示「—」），不填充兜底价。
pub fn model_pricing(model_id: &str) -> Option<ModelPricing> {
    let model = model_id.trim().to_lowercase();
    if model.is_empty() || model == "auto" {
        return None;
    }
    rule_pricing(&model).or_else(|| claude_family_pricing(&model))
}

/// 逐模型定价规则（非 Claude 家族），只收录本仓库模型清单里出现的型号。
/// 数值为标准档官方价（OpenAI 的 272K 长上下文档、Grok 的 200K 长档不在表格展示）。
fn rule_pricing(model: &str) -> Option<ModelPricing> {
    // OpenAI 官方
    if model.starts_with("gpt-5.6-sol") {
        return Some(p(4.0, 0.4, 20.0));
    }
    if model.starts_with("gpt-5.6-terra") {
        return Some(p(2.0, 0.2, 12.0));
    }
    if model.starts_with("gpt-5.6-luna") {
        return Some(p(0.2, 0.02, 1.2));
    }
    if model.starts_with("gpt-6.2-astra") {
        return Some(p(8.0, 0.4, 40.0));
    }
    if model.starts_with("gpt-6-luna") {
        return Some(p(0.1, 0.01, 0.5));
    }
    // xAI 官方
    if model.starts_with("grok-4.7") {
        return Some(p(2.0, 0.5, 6.0));
    }
    // 智谱（z.ai 官方）
    if model.starts_with("glm-5") {
        return Some(p(1.0, 0.2, 3.2));
    }
    // 月之暗面（Moonshot 官方）
    if model.starts_with("kimi-k3") {
        return Some(p(3.0, 0.3, 15.0));
    }
    // MiniMax 官方（M2.1 / M2.5 同价）
    if model.starts_with("minimax-m2.5") || model.starts_with("minimax-m2.1") {
        return Some(p(0.3, 0.03, 1.2));
    }
    // 阿里云百炼 Qwen3-Coder-Next
    if model.starts_with("qwen3-coder-next") {
        return Some(p(0.12, 0.07, 0.8));
    }
    // DeepSeek 3.2 官方已下线、无公开定价；此处采用 DigitalOcean 第三方报价（来源非官方）
    if model.starts_with("deepseek-3.2") {
        return Some(p(0.5, 0.15, 1.6));
    }
    None
}

/// Claude 家族定价（Anthropic 官方价）。
///
/// 判定顺序：更具体的代际必须先判，否则会被更宽的前缀子串抢先命中
/// （fable-5.2 → fable-5、opus-5.5 → opus、sonnet-5.5 → sonnet-5、haiku-5.5 → haiku）。
/// 入口先把 `.` / 空格归一化为 `-`（与 `map_model` 别名口径一致），`Claude Opus 5.6`、
/// `claude-opus.5.6` 等写法与连字符形式命中同一档。
/// 未识别的代际返回 `None`，不猜测价格。
fn claude_family_pricing(model: &str) -> Option<ModelPricing> {
    let normalized = model.replace(['.', ' '], "-");
    let model = normalized.as_str();
    // fable/mythos 5.2：$8 / $0.2 / $40（官方独立档）
    if model.contains("fable-5.2")
        || model.contains("fable-5-2")
        || model.contains("mythos-5.2")
        || model.contains("mythos-5-2")
    {
        return Some(p(8.0, 0.2, 40.0));
    }
    // fable/mythos 5.1：缓存 $0.25
    if model.contains("fable-5.1")
        || model.contains("fable-5-1")
        || model.contains("mythos-5.1")
        || model.contains("mythos-5-1")
    {
        return Some(p(10.0, 0.25, 50.0));
    }
    // fable/mythos 5：缓存 $1
    if model.contains("fable-5") || model.contains("mythos-5") {
        return Some(p(10.0, 1.0, 50.0));
    }
    if model.contains("opus") {
        // opus 5.5 官方降至 $4 / $0.2 / $20，独立于 4.5+ 的 $5/$25 档；5.6 与 5.5 同价
        if model.contains("opus-5.5")
            || model.contains("opus-5-5")
            || model.contains("opus-5.6")
            || model.contains("opus-5-6")
        {
            return Some(p(4.0, 0.2, 20.0));
        }
        // 传统 Opus（3 / 4 / 4.1）为 $15/$75；自 4.5 起降至 $5/$25，更新版本沿用现代档
        let legacy = model.contains("opus-3")
            || model.contains("3-opus")
            || model.contains("opus-4-1")
            || model.contains("opus-4.1")
            || model.contains("opus-4-0")
            || model.contains("opus-4-2025")
            || model.ends_with("opus-4");
        return Some(if legacy {
            p(15.0, 1.5, 75.0)
        } else {
            p(5.0, 0.5, 25.0)
        });
    }
    if model.contains("sonnet") {
        // sonnet 5.5 缓存读取降到 $0.1，其余同 sonnet 5；5.6 与 5.5 同价
        if model.contains("sonnet-5.5")
            || model.contains("sonnet-5-5")
            || model.contains("sonnet-5.6")
            || model.contains("sonnet-5-6")
        {
            return Some(p(2.0, 0.1, 10.0));
        }
        return Some(if model.contains("sonnet-5") {
            p(2.0, 0.2, 10.0)
        } else {
            p(3.0, 0.3, 15.0)
        });
    }
    if model.contains("haiku") {
        // haiku 3.5 有两种命名：新式 `claude-haiku-3.5` / 旧式 `claude-3-5-haiku-...`
        if model.contains("haiku-3.5") || model.contains("haiku-3-5") || model.contains("3-5-haiku")
        {
            return Some(p(0.8, 0.08, 4.0));
        }
        // haiku 5.5：上游实际模型 ID 是点号形式 `claude-haiku-5.5`，
        // 必须显式判定，否则会掉进下方 haiku 3 档显示成 $0.25/$0/$1.25
        if model.contains("haiku-5.5") || model.contains("haiku-5-5") {
            return Some(p(0.1, 0.01, 0.5));
        }
        if model.contains("haiku-4-5")
            || model.contains("haiku-4.5")
            || model.contains("haiku-4-6")
            || model.contains("haiku-4.6")
            || model.contains("haiku-4-7")
            || model.contains("haiku-4.7")
        {
            return Some(p(1.0, 0.1, 5.0));
        }
        // haiku 3 / 3.0：$0.25 / $1.25，官方未公布缓存读取价
        if model.contains("haiku-3") || model.contains("3-haiku") {
            return Some(p(0.25, 0.0, 1.25));
        }
        // 未识别的 haiku 代际不猜测
        return None;
    }
    // 其余 claude 型号（如 claude-instant / claude-2）不猜测价格，页面显示「—」
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn price(id: &str) -> (f64, f64, f64) {
        let p = model_pricing(id).unwrap_or_else(|| panic!("{id} 应有定价"));
        (p.input, p.cache_read, p.output)
    }

    #[test]
    fn codex_prices_do_not_change_kiro_or_guess_unknown_models() {
        let sol = codex_model_pricing("gpt-5.6-sol").unwrap();
        assert_eq!((sol.input, sol.cache_read, sol.output), (5.0, 0.5, 30.0));
        assert_eq!(price("gpt-5.6-sol"), (4.0, 0.4, 20.0));
        let r = codex_model_pricing("gpt-reserve").unwrap();
        assert_eq!((r.input, r.cache_read, r.output), (1.0, 0.0, 2.0));
        assert!(codex_model_pricing("unknown-model").is_none());
    }

    #[test]
    fn opus_uses_modern_tier_except_legacy_versions() {
        assert_eq!(price("claude-opus-4-6"), (5.0, 0.5, 25.0));
        assert_eq!(price("claude-opus-4.6"), (5.0, 0.5, 25.0));
        assert_eq!(price("claude-opus-4.8"), (5.0, 0.5, 25.0));
        assert_eq!(price("claude-opus-5"), (5.0, 0.5, 25.0));
        assert_eq!(price("claude-opus-4.1"), (15.0, 1.5, 75.0));
        assert_eq!(price("claude-opus-4-20250514"), (15.0, 1.5, 75.0));
        assert_eq!(price("claude-3-opus-20240229"), (15.0, 1.5, 75.0));
    }

    /// opus 5.5 官方独立档 $4 / $0.2 / $20，必须先于现代 opus 档判定
    #[test]
    fn opus_5_5_has_its_own_tier() {
        assert_eq!(price("claude-opus-5.5"), (4.0, 0.2, 20.0));
        assert_eq!(price("claude-opus-5-5"), (4.0, 0.2, 20.0));
    }

    #[test]
    fn version_5_6_uses_5_5_pricing() {
        assert_eq!(price("claude-opus-5.6"), (4.0, 0.2, 20.0));
        assert_eq!(price("claude-opus-5-6"), (4.0, 0.2, 20.0));
        assert_eq!(price("claude-sonnet-5.6"), (2.0, 0.1, 10.0));
        assert_eq!(price("claude-sonnet-5-6"), (2.0, 0.1, 10.0));
    }

    #[test]
    fn spaced_and_dotted_5_6_aliases_use_5_5_pricing() {
        assert_eq!(price("Claude Opus 5.6"), (4.0, 0.2, 20.0));
        assert_eq!(price("claude-opus.5.6"), (4.0, 0.2, 20.0));
        assert_eq!(price("Claude Sonnet 5.6"), (2.0, 0.1, 10.0));
        assert_eq!(price("claude-sonnet.5.6"), (2.0, 0.1, 10.0));
        // 回归：5.5 空格/点号别名同样保持与 5.5 同价，且 5 / 4.x 别名不受影响
        assert_eq!(price("Claude Opus 5.5"), (4.0, 0.2, 20.0));
        assert_eq!(price("Claude Sonnet 5.5"), (2.0, 0.1, 10.0));
        assert_eq!(price("Claude Opus 4.6"), (5.0, 0.5, 25.0));
        assert_eq!(price("claude-sonnet-4.5"), (3.0, 0.3, 15.0));
    }

    #[test]
    fn sonnet_tiers_match_official_pricing() {
        assert_eq!(price("claude-sonnet-5"), (2.0, 0.2, 10.0));
        assert_eq!(price("claude-sonnet-4-6"), (3.0, 0.3, 15.0));
        assert_eq!(price("claude-sonnet-4.5"), (3.0, 0.3, 15.0));
    }

    /// sonnet 5.5 缓存读取价降到 $0.1，不能掉进 sonnet-5 的 $0.2 档
    #[test]
    fn sonnet_5_5_has_lower_cache_read_price() {
        assert_eq!(price("claude-sonnet-5.5"), (2.0, 0.1, 10.0));
        assert_eq!(price("claude-sonnet-5-5"), (2.0, 0.1, 10.0));
    }

    /// 回归：上游实际模型 ID 是点号形式 `claude-haiku-5.5`，
    /// 曾因只判 `haiku-4-5` 等而掉进 haiku 3 档，页面显示 $0.25 / $0 / $1.25
    #[test]
    fn haiku_5_5_dot_id_uses_official_pricing() {
        assert_eq!(price("claude-haiku-5.5"), (0.1, 0.01, 0.5));
        assert_eq!(price("claude-haiku-5-5"), (0.1, 0.01, 0.5));
        assert_eq!(price("claude-haiku-4-5-20251001"), (1.0, 0.1, 5.0));
        assert_eq!(price("claude-haiku-3"), (0.25, 0.0, 1.25));
        assert_eq!(price("claude-3-5-haiku-20241022"), (0.8, 0.08, 4.0));
    }

    #[test]
    fn fable_tiers_are_ordered_newest_first() {
        assert_eq!(price("claude-fable-5-2"), (8.0, 0.2, 40.0));
        assert_eq!(price("claude-fable-5-1"), (10.0, 0.25, 50.0));
        assert_eq!(price("claude-fable-5"), (10.0, 1.0, 50.0));
    }

    #[test]
    fn gpt_and_grok_use_official_pricing() {
        assert_eq!(price("gpt-5.6-sol"), (4.0, 0.4, 20.0));
        assert_eq!(price("gpt-5.6-terra"), (2.0, 0.2, 12.0));
        assert_eq!(price("gpt-5.6-luna"), (0.2, 0.02, 1.2));
        assert_eq!(price("gpt-6.2-astra"), (8.0, 0.4, 40.0));
        assert_eq!(price("gpt-6-luna"), (0.1, 0.01, 0.5));
        assert_eq!(price("grok-4.7"), (2.0, 0.5, 6.0));
    }

    /// 回归：这些模型曾统一落到兜底价 $1 / $0 / $2，
    /// 页面把缓存读取显示成 $0（被误读为免费），输出价也全部偏低
    #[test]
    fn non_claude_models_use_vendor_pricing() {
        assert_eq!(price("glm-5"), (1.0, 0.2, 3.2));
        assert_eq!(price("kimi-k3"), (3.0, 0.3, 15.0));
        assert_eq!(price("minimax-m2.5"), (0.3, 0.03, 1.2));
        assert_eq!(price("minimax-m2.1"), (0.3, 0.03, 1.2));
        assert_eq!(price("qwen3-coder-next"), (0.12, 0.07, 0.8));
        // DeepSeek 3.2 官方下线，用 DigitalOcean 第三方报价
        assert_eq!(price("deepseek-3.2"), (0.5, 0.15, 1.6));
    }

    #[test]
    fn auto_pseudo_model_has_no_pricing() {
        assert!(model_pricing("auto").is_none());
        assert!(model_pricing("AUTO").is_none());
        assert!(model_pricing("   ").is_none());
    }

    /// 未收录模型不设兜底价，页面显示「—」
    #[test]
    fn unknown_models_have_no_pricing() {
        assert!(model_pricing("some-future-model").is_none());
        assert!(model_pricing("claude-haiku-9.9").is_none());
        assert!(model_pricing("claude-instant-1.2").is_none());
        assert!(model_pricing("claude-2.1").is_none());
        assert!(model_pricing("claude-sonnet-unknown").is_some()); // sonnet 有兜底档
    }

    #[test]
    fn pricing_is_case_insensitive() {
        assert_eq!(price("Claude-Opus-4-6"), (5.0, 0.5, 25.0));
        assert_eq!(price("GPT-5.6-SOL"), (4.0, 0.4, 20.0));
    }
}
