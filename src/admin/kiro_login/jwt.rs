// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! JWT payload 提取：仅读取 claim，**不验签**。
//!
//! 这些 token 直接来自上游 token 端点，来源可信；此处只用于读取邮箱等展示字段，
//! 不参与任何鉴权决策，因此无需验签（也无需引入 JWT crate）。

use base64::Engine;

/// idToken payload 中可能承载邮箱的 claim，按优先级排列
///
/// AWS SSO 的 idToken 在 Builder ID 场景下常以 `email` 提供；
/// `preferred_username` / `upn` 作为其他 IdP 形态的兜底。
const EMAIL_CLAIMS: [&str; 3] = ["email", "preferred_username", "upn"];

/// 从 JWT 中提取邮箱（小写归一化），失败返回 None。
///
/// 只做展示与去重用途：解析失败、claim 缺失或不含 `@` 一律返回 None，
/// 由调用方按「无邮箱」处理，不影响登录与建号。
pub(crate) fn extract_email(jwt: &str) -> Option<String> {
    let payload = jwt.split('.').nth(1)?;
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .ok()?;
    let value: serde_json::Value = serde_json::from_slice(&decoded).ok()?;

    EMAIL_CLAIMS.iter().find_map(|key| {
        value
            .get(key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty() && v.contains('@'))
            .map(|v| v.to_ascii_lowercase())
    })
}

#[cfg(test)]
mod tests {
    use super::extract_email;
    use base64::Engine;

    /// 构造一个 payload 任意、签名随便填的 JWT（不验签，签名为占位）
    fn jwt_with_payload(payload: &str) -> String {
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(payload.as_bytes());
        format!("header.{encoded}.signature")
    }

    #[test]
    fn extracts_email_claim() {
        let jwt = jwt_with_payload(r#"{"email":"User@Example.com","sub":"x"}"#);
        assert_eq!(extract_email(&jwt).as_deref(), Some("user@example.com"));
    }

    #[test]
    fn falls_back_to_preferred_username() {
        let jwt = jwt_with_payload(r#"{"preferred_username":"a@b.com"}"#);
        assert_eq!(extract_email(&jwt).as_deref(), Some("a@b.com"));
    }

    #[test]
    fn rejects_values_without_at_sign() {
        let jwt = jwt_with_payload(r#"{"email":"not-an-email"}"#);
        assert!(extract_email(&jwt).is_none());
    }

    #[test]
    fn returns_none_for_malformed_input() {
        assert!(extract_email("not-a-jwt").is_none());
        assert!(extract_email("header.!!!invalid!!!.sig").is_none());
        assert!(extract_email("").is_none());
    }

    #[test]
    fn returns_none_when_no_email_claim() {
        let jwt = jwt_with_payload(r#"{"sub":"abc","aud":"kiro"}"#);
        assert!(extract_email(&jwt).is_none());
    }
}
