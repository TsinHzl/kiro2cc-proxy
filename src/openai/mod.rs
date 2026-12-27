// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! OpenAI 协议兼容层
//!
//! 把 OpenAI 协议的请求转换为 Anthropic Messages 请求，复用现有
//! [`crate::anthropic::handlers::post_messages`] 走完整下游链路（多账号故障转移、
//! RPM 计数、用量追踪、prompt cache），再把返回的 Anthropic 响应转回 OpenAI 格式。
//!
//! # 支持的端点
//!
//! - `POST /v1/chat/completions` — OpenAI Chat Completions 协议（流式 + 非流式）
//! - `POST /v1/responses` — OpenAI Responses 协议（Codex CLI 默认 `wire_api`）
//!
//! # 设计要点
//!
//! 本模块是**外挂适配器**：不改动 `anthropic` 模块的任何实现，只在其外层做协议翻译。
//! 代价是响应侧要把 Anthropic SSE 解析一遍再重新编码为 OpenAI SSE（多一次序列化往返），
//! 换来的是对下游 900 行核心逻辑的零侵入。这是有意的取舍，不是疏漏。
//!
//! 详见 `openspec/changes/add-openai-compatible-endpoints/design.md`。

mod chat_request;
mod chat_response;
pub(crate) mod error;
mod handlers;
mod model_map;
mod responses_request;
mod responses_response;
pub(crate) mod sse;

pub(crate) use handlers::{parse_json_body, post_chat_completions, post_responses};

/// 请求是否声明了结构化输出：Chat 的 `response_format` 或 Responses 的 `text.format`，
/// 类型为 `json_schema` / `json_object`（`text` 为普通文本）。
///
/// 这类请求的响应会被客户端直接 `JSON.parse`，不能追加 credits 汇总行。
pub(crate) fn is_structured_output_format(format: Option<&serde_json::Value>) -> bool {
    matches!(
        format
            .and_then(|f| f.get("type"))
            .and_then(serde_json::Value::as_str),
        Some("json_schema" | "json_object")
    )
}

/// 把 OpenAI 请求里的会话身份透传为 Anthropic `metadata.user_id`
///
/// 优先级：`prompt_cache_key` > `user`。
/// - `prompt_cache_key` 是会话粒度的缓存路由键（Codex 默认取线程 ID），经
///   [`crate::anthropic::converter::explicit_session_uuid`] 归一为稳定 UUID，
///   能让 Codex 等不带 metadata 的客户端稳定命中上游 prompt cache；
/// - `user` 是终端用户粒度，同一用户的多个会话会共用同一标识，因此只在没有
///   `prompt_cache_key` 时回退使用（原有行为）。
pub(crate) fn pass_through_session_identity(
    body: &serde_json::Value,
    anthropic: &mut serde_json::Value,
) {
    let session = body
        .get("prompt_cache_key")
        .and_then(serde_json::Value::as_str)
        .and_then(crate::anthropic::converter::explicit_session_uuid);
    match session {
        Some(id) => anthropic["metadata"] = serde_json::json!({"user_id": id}),
        None => pass_through_user(body, anthropic),
    }
}

/// `user` 字段长度上限：客户端可控值，截断防止异常客户端传入超大字符串
const MAX_USER_FIELD_LEN: usize = 256;

/// 将 OpenAI 请求的 `user` 字段（终端用户标识）透传为 Anthropic `metadata.user_id`
///
/// 下游 converter 用它派生稳定 conversationId，命中上游 prompt cache。
/// 值不可解析时（如 user-123、邮箱）由 fallback 派生兜底，不会退化为随机 UUID。
pub(crate) fn pass_through_user(body: &serde_json::Value, anthropic: &mut serde_json::Value) {
    if let Some(user) = body.get("user").and_then(serde_json::Value::as_str) {
        let trimmed = user.trim();
        if !trimmed.is_empty() {
            let capped: String = trimmed.chars().take(MAX_USER_FIELD_LEN).collect();
            anthropic["metadata"] = serde_json::json!({"user_id": capped});
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{is_structured_output_format, pass_through_session_identity};
    use serde_json::json;

    #[test]
    fn structured_output_format_detection() {
        // Chat 的 response_format / Responses 的 text.format 同形
        assert!(is_structured_output_format(Some(
            &json!({"type": "json_schema"})
        )));
        assert!(is_structured_output_format(Some(
            &json!({"type": "json_object"})
        )));
        assert!(!is_structured_output_format(Some(&json!({"type": "text"}))));
        assert!(!is_structured_output_format(Some(&json!({}))));
        assert!(!is_structured_output_format(Some(&json!("json_schema"))));
        assert!(!is_structured_output_format(None));
    }

    fn identity_of(body: serde_json::Value) -> serde_json::Value {
        let mut anthropic = json!({"model": "x"});
        pass_through_session_identity(&body, &mut anthropic);
        anthropic["metadata"]["user_id"].clone()
    }

    #[test]
    fn prompt_cache_key_becomes_stable_session_uuid() {
        let a = identity_of(json!({"prompt_cache_key": "thread-1"}));
        let b = identity_of(json!({"prompt_cache_key": "thread-1"}));
        let c = identity_of(json!({"prompt_cache_key": "thread-2"}));
        assert!(a.is_string());
        assert_eq!(a, b);
        assert_ne!(a, c);
        // 产物必须能被下游会话提取识别，否则会静默退回 fallback 派生
        let id = a.as_str().unwrap();
        assert!(uuid::Uuid::parse_str(id).is_ok());
    }

    #[test]
    fn uuid_prompt_cache_key_passes_through_like_user_uuid() {
        // Codex 默认的 prompt_cache_key 就是线程 UUID：应与纯 UUID 直通同口径
        let uuid = "0b4445e1-f5be-49e1-87ce-62bbc28ad705";
        assert_eq!(identity_of(json!({"prompt_cache_key": uuid})), json!(uuid));
    }

    #[test]
    fn prompt_cache_key_takes_precedence_over_user() {
        let with_both = identity_of(json!({"prompt_cache_key": "thread-1", "user": "u-1"}));
        let key_only = identity_of(json!({"prompt_cache_key": "thread-1"}));
        assert_eq!(with_both, key_only);
    }

    #[test]
    fn falls_back_to_user_when_prompt_cache_key_absent_or_unusable() {
        // 回退行为必须与原 pass_through_user 完全一致
        assert_eq!(identity_of(json!({"user": "user-123"})), json!("user-123"));
        assert_eq!(
            identity_of(json!({"prompt_cache_key": "  ", "user": "user-123"})),
            json!("user-123")
        );
        assert_eq!(
            identity_of(json!({"prompt_cache_key": 42, "user": "user-123"})),
            json!("user-123"),
            "非字符串的 prompt_cache_key 视为未携带"
        );
    }

    #[test]
    fn no_identity_leaves_body_untouched() {
        let mut anthropic = json!({"model": "x"});
        pass_through_session_identity(&json!({}), &mut anthropic);
        assert!(anthropic.get("metadata").is_none());
    }
}
