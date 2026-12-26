// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Codex 专用 Key 可请求的模型表，不决定 Key 的账号池。

use std::collections::HashMap;

use futures::StreamExt;
use serde::{Deserialize, Serialize};

use crate::admin::{codex_model_pricing, types::AdminModelItem};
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
pub const DEFAULT_TEST_MODEL: &str = "gpt-6-luna";

pub fn is_codex_model(model: &str) -> bool {
    MODELS.iter().any(|m| m.eq_ignore_ascii_case(model.trim()))
}

/// 在 OpenAI 别名转换前拦住 Codex 独有型号，避免被兜底映射成别的 Kiro 模型。
pub(crate) fn codex_exclusive(model: &str) -> bool {
    let model = model.trim();
    is_codex_model(model)
        && ![
            "gpt-5.6-sol",
            "gpt-5.6-terra",
            "gpt-5.6-luna",
            "gpt-6-luna",
            "gpt-6.2-astra",
        ]
        .iter()
        .any(|id| model.eq_ignore_ascii_case(id))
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

#[derive(Deserialize)]
pub(super) struct Manifest {
    models: Vec<ManifestModel>,
}

#[derive(Deserialize)]
struct ManifestModel {
    slug: String,
    #[serde(default)]
    input_modalities: serde_json::Value,
    #[serde(default)]
    max_output_tokens: serde_json::Value,
}

pub(super) async fn read_manifest(response: reqwest::Response) -> anyhow::Result<Manifest> {
    const MAX_BYTES: usize = 4 * 1024 * 1024;
    let mut chunks = response.error_for_status()?.bytes_stream();
    let mut body = Vec::new();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk?;
        anyhow::ensure!(body.len() + chunk.len() <= MAX_BYTES, "模型清单过大");
        body.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&body)?)
}

#[derive(Default)]
pub(super) struct Catalog(HashMap<String, (Vec<String>, i32)>);

impl Catalog {
    pub fn merge(&mut self, manifest: Manifest) {
        for item in manifest.models {
            let id = item.slug.trim().to_ascii_lowercase();
            if !is_codex_model(&id) {
                continue;
            }
            let modes = item.input_modalities.as_array();
            let inputs: Vec<_> = ["text", "image"]
                .into_iter()
                .filter(|mode| {
                    modes.is_some_and(|values| {
                        values
                            .iter()
                            .filter_map(|v| v.as_str())
                            .any(|v| v.trim().eq_ignore_ascii_case(mode))
                    })
                })
                .map(str::to_owned)
                .collect();
            let limit = item
                .max_output_tokens
                .as_i64()
                .filter(|n| (1..=100_000_000).contains(n))
                .unwrap_or(0) as i32;
            self.0
                .entry(id)
                .and_modify(|(common, max)| {
                    common.retain(|mode| inputs.contains(mode));
                    *max = (*max).min(limit);
                })
                .or_insert((inputs, limit));
        }
    }
}

#[derive(Serialize)]
pub(super) struct AccountModels {
    pub data: Vec<AdminModelItem>,
    pub succeeded: usize,
    pub failed: usize,
}

impl AccountModels {
    pub fn from_catalog(mut catalog: Catalog, succeeded: usize, failed: usize) -> Self {
        Self {
            data: model_entries()
                .into_iter()
                .filter_map(|mut model| {
                    let (input_types, limit) = catalog.0.remove(&model.id)?;
                    model.max_tokens = limit;
                    Some(AdminModelItem {
                        pricing: codex_model_pricing(&model.id),
                        released_at: (model.id == "gpt-6.3-astra").then(|| "2026-12-20".to_owned()),
                        model,
                        input_types,
                        rate_multiplier: None,
                        description: None,
                    })
                })
                .collect(),
            succeeded,
            failed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_catalog_merges_only_declared_capabilities() {
        let mut catalog = Catalog::default();
        for items in [
            serde_json::json!([
                {"slug":"gpt-5.5","input_modalities":["text","image"],"max_output_tokens":64000},
                {"slug":"gpt-6.3-astra","context_window":1000000},
                {"slug":"gpt-6-sol","max_output_tokens":32000,"input_modalities":["image","text"]}
            ]),
            serde_json::json!([
                {"slug":" GPT-5.5 ","input_modalities":["TEXT"],"max_output_tokens":32000},
                {"slug":"gpt-6.3-astra","max_output_tokens":128000,"input_modalities":["text"]}
            ]),
        ] {
            let raw = serde_json::json!({"models":items});
            catalog.merge(serde_json::from_value(raw).unwrap());
        }
        let result = AccountModels::from_catalog(catalog, 2, 0);
        let data = serde_json::to_value(&result.data).unwrap();
        assert_eq!(data.as_array().unwrap().len(), 3);
        assert_eq!(data[0]["id"], "gpt-6.3-astra");
        assert_eq!(data[0]["released_at"], "2026-12-20");
        assert_eq!(data[0]["max_tokens"], 0);
        assert_eq!(data[0]["input_types"], serde_json::json!([]));
        assert_eq!(data[0]["pricing"]["cacheRead"], 0.4);
        assert!(data[1]["released_at"].is_null());
        assert_eq!(data[1]["input_types"], serde_json::json!(["text", "image"]));
        assert_eq!(data[2]["id"], "gpt-5.5");
        assert_eq!(data[2]["max_tokens"], 32000);
        assert_eq!(data[2]["input_types"], serde_json::json!(["text"]));
    }

    #[test]
    fn matching_is_exact_and_case_insensitive() {
        assert!(is_codex_model("gpt-5.5"));
        assert!(is_codex_model(" GPT-5.6-Terra "));
        assert!(!is_codex_model("gpt-5.5-thinking"));
        assert!(!is_codex_model("claude-sonnet-4.5"));
        assert!(!is_codex_model("gpt-5-codex"));
    }
}
