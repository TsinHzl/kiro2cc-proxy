// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Codex 代理：把 ChatGPT Codex 账号（chatgpt.com/backend-api/codex）暴露为 Anthropic Messages、
//! OpenAI Chat Completions 与 OpenAI Responses 三种协议。
//!
//! 由配置项 `codexEnabled`（设置页可热切换）整体开关。关闭时本模块不参与任何请求路由，
//! 也不改变 Kiro 链路的任何行为。开启后，请求的模型名属于 [`models::MODELS`] 且账号池里
//! 至少有一个未禁用账号时，三个协议端点直接走 Codex，其余请求照旧走 Kiro。

mod account;
pub mod admin;
mod anthropic;
mod chat;
mod convert;
pub(crate) mod handlers;
pub(crate) mod image_gen;
pub mod models;
mod oauth;
mod service;
mod sse;
pub(crate) mod upstream;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub use handlers::Caller;
pub use service::CodexService;

use crate::anthropic::middleware::AppState;

static ENABLED: AtomicBool = AtomicBool::new(false);

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// 请求是否应交给 Codex：开关已开、请求模型属于 Codex 模型表、且账号池里有可用账号
pub fn route(state: &AppState, body: &[u8]) -> Option<Arc<CodexService>> {
    if !enabled() {
        return None;
    }
    let svc = state.codex.as_ref()?;
    #[derive(serde::Deserialize)]
    struct ModelOnly {
        model: Option<String>,
    }
    let model = serde_json::from_slice::<ModelOnly>(body).ok()?.model?;
    (models::is_codex_model(&model) && svc.has_accounts()).then(|| Arc::clone(svc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    fn fake_access_token() -> String {
        let enc = |v: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v);
        let claims =
            serde_json::json!({"https://api.openai.com/auth": {"chatgpt_account_id": "acct-1"}});
        format!("{}.{}.sig", enc(b"{}"), enc(claims.to_string().as_bytes()))
    }

    #[test]
    fn routing_requires_switch_codex_model_and_an_enabled_account() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let svc = CodexService::new(
            dir.join("codex_accounts.json"),
            None,
            crate::model::config::TlsBackend::Rustls,
        )
        .unwrap();
        let state = AppState::new().with_codex(svc.clone());
        let codex_body = br#"{"model":"gpt-5.5","messages":[]}"#;
        let kiro_body = br#"{"model":"claude-sonnet-4.5"}"#;

        set_enabled(false);
        assert!(
            route(&state, codex_body).is_none(),
            "开关关闭时不接管任何请求"
        );

        set_enabled(true);
        assert!(route(&state, codex_body).is_none(), "没有账号时回落到 Kiro");
        let account = svc.add_by_access_token(&fake_access_token()).unwrap();
        assert!(route(&state, codex_body).is_some());
        assert!(route(&state, kiro_body).is_none(), "非 Codex 模型仍走 Kiro");
        assert!(route(&state, b"not json").is_none());
        assert!(route(&AppState::new(), codex_body).is_none());

        svc.store.update(account.id, |a| a.disabled = true);
        assert!(
            route(&state, codex_body).is_none(),
            "账号全部禁用时回落到 Kiro"
        );
        set_enabled(false);
    }
}
