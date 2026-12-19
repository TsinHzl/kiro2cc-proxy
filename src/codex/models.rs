// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Codex 模型表：开关开启后，请求这些模型名的流量走 Codex 账号池。

use crate::anthropic::types::Model;

/// ChatGPT 账号可调用的 Codex 模型（与 codex2api 内置清单一致，不含生图模型）
pub const MODELS: [&str; 13] = [
    "gpt-6.3-astra",
    "gpt-6.2-astra",
    "gpt-6.2-sol",
    "gpt-6-astra",
    "gpt-6-sol",
    "gpt-6-luna",
    "gpt-5.6-sol",
    "gpt-5.6-terra",
    "gpt-5.6-luna",
    "gpt-5.5",
    "gpt-5.3-codex-spark",
    "codex-auto-review",
    "gpt-reserve",
];

/// 「测试连接」缺省使用的模型
pub const DEFAULT_TEST_MODEL: &str = "gpt-5.5";

pub fn is_codex_model(model: &str) -> bool {
    MODELS.iter().any(|m| m.eq_ignore_ascii_case(model.trim()))
}

/// `/v1/models` 里追加的条目
pub fn model_entries() -> Vec<Model> {
    MODELS
        .iter()
        .map(|id| Model {
            id: id.to_string(),
            object: "model".to_string(),
            created: 0,
            owned_by: "openai".to_string(),
            display_name: id.to_string(),
            model_type: "chat".to_string(),
            max_tokens: 128_000,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_is_exact_and_case_insensitive() {
        assert!(is_codex_model("gpt-5.5"));
        assert!(is_codex_model(" GPT-5.6-Terra "));
        assert!(!is_codex_model("gpt-5.5-thinking"));
        assert!(!is_codex_model("claude-sonnet-4.5"));
        assert!(!is_codex_model("gpt-5-codex"));
    }
}
