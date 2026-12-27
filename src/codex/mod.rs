// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Codex 代理：把 ChatGPT Codex 账号（chatgpt.com/backend-api/codex）暴露为 Anthropic Messages、
//! OpenAI Chat Completions 与 OpenAI Responses 三种协议。
//!
//! API Key 决定账号池。Codex 关闭或绑定账号不可用时拒绝请求，不跨池。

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

use crate::anthropic::middleware::{ApiKeyContext, AppState};
use crate::anthropic::types::{ApiProtocol, ErrorResponse};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

static ENABLED: AtomicBool = AtomicBool::new(false);

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// 只有 Ok(None) 可以进入 Kiro；确定为 Codex 后任何错误都不能回退。
pub(crate) fn route(
    state: &AppState,
    identity: Option<&ApiKeyContext>,
    body: &[u8],
    protocol: ApiProtocol,
) -> Result<Option<Arc<CodexService>>, Box<Response>> {
    let reject = |status: StatusCode, message: &'static str| {
        let kind = match (protocol, status) {
            (ApiProtocol::Anthropic, StatusCode::FORBIDDEN) => "permission_error",
            (_, StatusCode::SERVICE_UNAVAILABLE) => "overloaded_error",
            _ => "invalid_request_error",
        };
        Box::new(match protocol {
            ApiProtocol::Anthropic => {
                (status, axum::Json(ErrorResponse::new(kind, message))).into_response()
            }
            ApiProtocol::OpenAi => crate::openai::error::error_response(
                status,
                if status.is_server_error() {
                    "server_error"
                } else {
                    kind
                },
                message,
                (status == StatusCode::FORBIDDEN).then_some("permission_denied"),
            ),
        })
    };
    #[derive(serde::Deserialize)]
    struct ModelOnly {
        model: String,
    }
    let codex_key = identity.filter(|key| key.codex_only());
    let model = match serde_json::from_slice::<ModelOnly>(body) {
        Ok(parsed) => parsed.model,
        Err(_) => {
            // 只复用协议解析器的诊断，不允许解析失败的请求进入任一账号池。
            if codex_key.is_none() {
                match protocol {
                    ApiProtocol::Anthropic => {
                        if let Err(resp) = crate::anthropic::handlers::parse_messages_request(body)
                        {
                            return Err(Box::new(resp));
                        }
                    }
                    ApiProtocol::OpenAi => {
                        let json = crate::openai::parse_json_body(body)?;
                        if json.get("model").and_then(|m| m.as_str()).is_none() {
                            return Err(reject(StatusCode::BAD_REQUEST, "字段 'model' 缺失或为空"));
                        }
                    }
                }
            }
            return Err(reject(
                StatusCode::BAD_REQUEST,
                "Expected a JSON request with a model",
            ));
        }
    };
    let Some(key) = codex_key else {
        if models::codex_exclusive(&model) {
            return Err(reject(
                StatusCode::FORBIDDEN,
                "This model requires a Codex-bound API key",
            ));
        }
        return Ok(None);
    };
    if !models::is_codex_model(&model) {
        return Err(reject(
            StatusCode::FORBIDDEN,
            "Model not supported by this Codex-bound API key",
        ));
    }
    let ids = key.bound_codex_ids.as_deref().unwrap_or_default();
    let svc = state
        .codex
        .as_ref()
        .filter(|svc| enabled() && svc.has_accounts(ids))
        .ok_or_else(|| {
            reject(
                StatusCode::SERVICE_UNAVAILABLE,
                "Codex is disabled or no bound account is available",
            )
        })?;
    Ok(Some(Arc::clone(svc)))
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
    fn shared_model_follows_key_even_when_pool_availability_changes() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let svc = CodexService::new(
            dir.join("codex_accounts.json"),
            None,
            crate::model::config::TlsBackend::Rustls,
        )
        .unwrap();
        let state = AppState::new().with_codex(svc.clone());
        let shared = br#"{"model":"gpt-5.6-terra"}"#;
        let kiro_body = br#"{"model":"claude-sonnet-4.5"}"#;
        let key = |kiro, codex| ApiKeyContext {
            id: 1,
            bound_credential_ids: kiro,
            bound_codex_ids: codex,
        };
        let unbound = key(None, None);
        let codex = key(None, Some(vec![1]));
        let kiro = key(Some(vec![1]), None);
        let check = |key, body: &[u8]| route(&state, Some(key), body, ApiProtocol::OpenAi);
        set_enabled(true);
        assert!(check(&codex, shared).is_err());
        let account = svc.add_by_access_token(&fake_access_token()).unwrap();
        let codex = key(None, Some(vec![account.id]));
        for k in [&unbound, &kiro] {
            assert!(matches!(check(k, shared), Ok(None)));
            assert!(check(k, br#"{"model":"gpt-5.5"}"#).is_err());
        }
        assert!(matches!(check(&codex, shared), Ok(Some(_))));
        assert!(check(&codex, kiro_body).is_err());
        assert!(check(&codex, b"not json").is_err());
        let other = key(None, Some(vec![account.id + 1]));
        assert!(check(&other, shared).is_err());
        set_enabled(false);
        assert!(check(&codex, shared).is_err());
        assert!(matches!(check(&kiro, shared), Ok(None)));
        set_enabled(true);
        svc.store.update(account.id, |a| a.disabled = true);
        assert!(check(&codex, shared).is_err());
        set_enabled(false);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
