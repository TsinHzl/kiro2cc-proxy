// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 「支持模型」页面的公开定价表
//!
//! 数值移植自 codex2api 仓库的 `database/billing.go`（`claudeFamilyPricing`、
//! `modelPricingRules`、`defaultModelPricing`），单位美元 / 百万 tokens，只用于页面展示。
//!
//! 与 `crate::model::usage::pricing` 相互独立：后者是结合 Kiro credits 反推费用的估算口径，
//! 服务于用量报表；本表不参与计费，也不影响任何请求链路。

#[cfg(test)]
use serde::Deserialize;
use serde::Serialize;

/// 单个模型的公开定价（美元 / 百万 tokens）
#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(test, derive(Deserialize))]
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

/// codex2api 的 `defaultModelPricing`：未命中任何规则的模型兜底 $1 / $2；
/// 该仓库未为兜底档声明缓存读取价，故按 0 展示。
const DEFAULT_PRICING: ModelPricing = p(1.0, 0.0, 2.0);

/// 返回模型公开定价；`auto` 是本代理的智能路由伪模型，没有对应的上游模型，返回 `None`。
pub fn model_pricing(model_id: &str) -> Option<ModelPricing> {
    let model = model_id.trim().to_lowercase();
    if model.is_empty() || model == "auto" {
        return None;
    }
    if let Some(pricing) = rule_pricing(&model) {
        return Some(pricing);
    }
    Some(claude_family_pricing(&model).unwrap_or(DEFAULT_PRICING))
}

/// 逐模型定价规则（对应 codex2api 的 `modelPricingRules`），只收录本仓库模型清单里出现的型号。
fn rule_pricing(model: &str) -> Option<ModelPricing> {
    if model.starts_with("gpt-5.6-sol") {
        return Some(p(5.0, 0.5, 30.0));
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
    if model.starts_with("grok-4.7") {
        return Some(p(2.0, 0.5, 6.0));
    }
    None
}

/// Claude 家族定价（对应 codex2api 的 `claudeFamilyPricing`）。
///
/// 判定顺序与上游一致：fable/mythos 5.1 先于 fable/mythos 5（前者是后者的前缀子串），
/// 各家族内再按代际分档；未命中返回 `None`，交由默认兜底价。
fn claude_family_pricing(model: &str) -> Option<ModelPricing> {
    if model.contains("fable-5.1")
        || model.contains("fable-5-1")
        || model.contains("mythos-5.1")
        || model.contains("mythos-5-1")
    {
        return Some(p(10.0, 0.25, 50.0));
    }
    if model.contains("fable-5") || model.contains("mythos-5") {
        return Some(p(10.0, 1.0, 50.0));
    }
    if model.contains("opus") {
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
        return Some(if model.contains("sonnet-5") {
            p(2.0, 0.2, 10.0)
        } else {
            p(3.0, 0.3, 15.0)
        });
    }
    if model.contains("haiku") {
        if model.contains("3-5") || model.contains("3.5") {
            return Some(p(0.8, 0.08, 4.0));
        }
        if model.contains("4-5")
            || model.contains("4.5")
            || model.contains("4-6")
            || model.contains("4.6")
            || model.contains("4-7")
            || model.contains("4.7")
        {
            return Some(p(1.0, 0.1, 5.0));
        }
        // 含 haiku 5.5：codex2api 未单独建条目，落到本档
        return Some(p(0.25, 0.0, 1.25));
    }
    if model.contains("claude") {
        return Some(p(3.0, 0.0, 15.0));
    }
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
    fn opus_uses_modern_tier_except_legacy_versions() {
        assert_eq!(price("claude-opus-4-6"), (5.0, 0.5, 25.0));
        assert_eq!(price("claude-opus-4.6"), (5.0, 0.5, 25.0));
        assert_eq!(price("claude-opus-5.5"), (5.0, 0.5, 25.0));
        assert_eq!(price("claude-opus-4.1"), (15.0, 1.5, 75.0));
        assert_eq!(price("claude-opus-4-20250514"), (15.0, 1.5, 75.0));
        assert_eq!(price("claude-3-opus-20240229"), (15.0, 1.5, 75.0));
    }

    #[test]
    fn sonnet_hai_ku_and_fable_match_upstream_tiers() {
        assert_eq!(price("claude-sonnet-5"), (2.0, 0.2, 10.0));
        assert_eq!(price("claude-sonnet-5.5"), (2.0, 0.2, 10.0));
        assert_eq!(price("claude-sonnet-4-6"), (3.0, 0.3, 15.0));
        assert_eq!(price("claude-sonnet-4.5"), (3.0, 0.3, 15.0));
        assert_eq!(price("claude-haiku-4-5-20251001"), (1.0, 0.1, 5.0));
        assert_eq!(price("claude-haiku-5.5"), (0.25, 0.0, 1.25));
        assert_eq!(price("claude-3-5-haiku-20241022"), (0.8, 0.08, 4.0));
        assert_eq!(price("claude-fable-5-1"), (10.0, 0.25, 50.0));
        assert_eq!(price("claude-fable-5-2"), (10.0, 1.0, 50.0));
        assert_eq!(price("claude-fable-5"), (10.0, 1.0, 50.0));
    }

    #[test]
    fn gpt_and_grok_rules_take_precedence() {
        assert_eq!(price("gpt-5.6-sol"), (5.0, 0.5, 30.0));
        assert_eq!(price("gpt-5.6-terra"), (2.0, 0.2, 12.0));
        assert_eq!(price("gpt-5.6-luna"), (0.2, 0.02, 1.2));
        assert_eq!(price("gpt-6.2-astra"), (8.0, 0.4, 40.0));
        assert_eq!(price("gpt-6-luna"), (0.1, 0.01, 0.5));
        assert_eq!(price("grok-4.7"), (2.0, 0.5, 6.0));
    }

    #[test]
    fn unknown_models_fall_back_to_default_pricing() {
        assert_eq!(price("glm-5"), (1.0, 0.0, 2.0));
        assert_eq!(price("deepseek-3.2"), (1.0, 0.0, 2.0));
        assert_eq!(price("minimax-m2.5"), (1.0, 0.0, 2.0));
        assert_eq!(price("qwen3-coder-next"), (1.0, 0.0, 2.0));
        assert_eq!(price("kimi-k3"), (1.0, 0.0, 2.0));
    }

    #[test]
    fn auto_pseudo_model_has_no_pricing() {
        assert!(model_pricing("auto").is_none());
        assert!(model_pricing("AUTO").is_none());
        assert!(model_pricing("   ").is_none());
    }

    #[test]
    fn pricing_is_case_insensitive() {
        assert_eq!(price("Claude-Opus-4-6"), (5.0, 0.5, 25.0));
        assert_eq!(price("GPT-5.6-SOL"), (5.0, 0.5, 30.0));
    }
}
