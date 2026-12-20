// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Codex OAuth：JWT 身份解析、refresh_token 续期、PKCE 授权链接与授权码兑换。

use base64::Engine;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
pub const AUTHORIZE_URL: &str = "https://auth.openai.com/oauth/authorize";
pub const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
/// OpenAI 只注册了这个本地回调地址，授权后浏览器会跳到该地址（页面打不开属正常）
pub const REDIRECT_URI: &str = "http://localhost:1455/auth/callback";
/// 令牌有效期上限（秒）：超出视为授权服务返回异常
const MAX_EXPIRES_IN_SECS: i64 = 7 * 24 * 60 * 60;
const SCOPES: &str = "openid profile email offline_access";

/// 从 id_token / access_token 的 JWT 载荷里解析出的账号身份
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Identity {
    pub email: String,
    pub chatgpt_account_id: String,
    pub plan_type: String,
    pub expires_at: Option<DateTime<Utc>>,
    /// 订阅到期/续费时间（JWT 的 chatgpt_subscription_active_until，续费后可能滞后）
    pub subscription_expires_at: Option<DateTime<Utc>>,
}

/// 解析 JWT 载荷（不验签）
fn jwt_claims(token: &str) -> Option<Value> {
    let payload = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn str_at<'a>(value: &'a Value, path: &[&str]) -> &'a str {
    path.iter()
        .try_fold(value, |v, key| v.get(key))
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// 合并解析多个 token 的身份：靠前的 token 优先，缺失字段由后面的补齐
pub fn identity_from_tokens(tokens: &[&str]) -> Identity {
    let mut identity = Identity::default();
    for claims in tokens.iter().filter_map(|t| jwt_claims(t)) {
        let auth = "https://api.openai.com/auth";
        let profile = "https://api.openai.com/profile";
        let fill = |slot: &mut String, value: &str| {
            if slot.is_empty() {
                *slot = value.to_string();
            }
        };
        let email = match str_at(&claims, &["email"]) {
            "" => str_at(&claims, &[profile, "email"]),
            e => e,
        };
        fill(&mut identity.email, email);
        fill(
            &mut identity.chatgpt_account_id,
            str_at(&claims, &[auth, "chatgpt_account_id"]),
        );
        fill(
            &mut identity.plan_type,
            str_at(&claims, &[auth, "chatgpt_plan_type"]),
        );
        if identity.expires_at.is_none() {
            identity.expires_at = claims
                .get("exp")
                .and_then(Value::as_i64)
                .and_then(|exp| DateTime::from_timestamp(exp, 0));
        }
        if identity.subscription_expires_at.is_none() {
            identity.subscription_expires_at =
                str_at(&claims, &[auth, "chatgpt_subscription_active_until"])
                    .parse::<DateTime<Utc>>()
                    .ok();
        }
    }
    identity
}

/// 一次令牌交换/刷新的结果
#[derive(Debug, Clone)]
pub struct TokenSet {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub id_token: Option<String>,
    pub expires_in: i64,
}

impl TokenSet {
    pub fn identity(&self) -> Identity {
        let mut tokens = Vec::new();
        if let Some(id) = &self.id_token {
            tokens.push(id.as_str());
        }
        tokens.push(self.access_token.as_str());
        let mut identity = identity_from_tokens(&tokens);
        // expires_in 来自外部响应：越界时退回 1 小时，避免 panic
        identity.expires_at = chrono::Duration::try_seconds(self.expires_in)
            .and_then(|d| Utc::now().checked_add_signed(d))
            .or_else(|| Utc::now().checked_add_signed(chrono::Duration::hours(1)));
        identity
    }
}

#[derive(Debug)]
pub struct OauthError {
    /// 令牌已不可恢复（需要重新授权），重试没有意义
    pub permanent: bool,
    pub message: String,
}

impl std::fmt::Display for OauthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for OauthError {}

const PERMANENT_CODES: [&str; 9] = [
    "invalid_grant",
    "invalid_client",
    "unauthorized_client",
    "access_denied",
    "refresh_token_reused",
    "refresh_token_invalidated",
    "refresh_token_expired",
    "refresh_token_revoked",
    "token_invalidated",
];

#[derive(Deserialize)]
struct TokenResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
    id_token: Option<String>,
    expires_in: Option<i64>,
}

async fn post_token(
    request: reqwest::RequestBuilder,
    redact: Option<&str>,
) -> Result<TokenSet, OauthError> {
    let response = request
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| OauthError {
            permanent: false,
            message: format!("请求授权服务失败: {e}"),
        })?;
    let status = response.status();
    let body = response.text().await.map_err(|e| OauthError {
        permanent: false,
        message: format!("读取授权服务响应失败: {e}"),
    })?;
    if !status.is_success() {
        let code = serde_json::from_str::<Value>(&body)
            .ok()
            .map(|v| match v.get("error") {
                Some(Value::String(s)) => s.to_lowercase(),
                Some(e) => str_at(e, &["code"]).to_lowercase(),
                None => String::new(),
            })
            .unwrap_or_default();
        // 先脱敏再截断：令牌跨越截断位置时不会留下残片
        let redacted = match redact {
            Some(secret) if !secret.is_empty() => body.replace(secret, "[REDACTED]"),
            _ => body.clone(),
        };
        let shown = redacted.chars().take(300).collect::<String>();
        return Err(OauthError {
            permanent: PERMANENT_CODES.contains(&code.as_str()),
            message: format!("授权服务返回 {status}: {shown}"),
        });
    }
    let parsed: TokenResponse = serde_json::from_str(&body).map_err(|e| OauthError {
        permanent: false,
        message: format!("解析授权服务响应失败: {e}"),
    })?;
    let access_token = parsed
        .access_token
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(|| OauthError {
            permanent: false,
            message: "授权服务响应缺少 access_token".into(),
        })?;
    Ok(TokenSet {
        access_token,
        refresh_token: parsed.refresh_token.filter(|t| !t.trim().is_empty()),
        id_token: parsed.id_token,
        expires_in: parsed
            .expires_in
            .filter(|s| (1..=MAX_EXPIRES_IN_SECS).contains(s))
            .unwrap_or(3600),
    })
}

/// 用 refresh_token 换取新的令牌；响应未带新的 refresh_token 时沿用旧值
pub async fn refresh(
    client: &reqwest::Client,
    refresh_token: &str,
) -> Result<TokenSet, OauthError> {
    let request = client.post(TOKEN_URL).json(&serde_json::json!({
        "grant_type": "refresh_token",
        "client_id": CLIENT_ID,
        "refresh_token": refresh_token,
    }));
    let mut tokens = post_token(request, Some(refresh_token)).await?;
    tokens
        .refresh_token
        .get_or_insert_with(|| refresh_token.to_string());
    Ok(tokens)
}

/// 用授权码换取令牌
pub async fn exchange_code(
    client: &reqwest::Client,
    code: &str,
    verifier: &str,
) -> Result<TokenSet, OauthError> {
    let request = client.post(TOKEN_URL).form(&[
        ("grant_type", "authorization_code"),
        ("client_id", CLIENT_ID),
        ("code", code),
        ("redirect_uri", REDIRECT_URI),
        ("code_verifier", verifier),
    ]);
    post_token(request, None).await
}

/// PKCE 授权会话参数
pub struct Pkce {
    pub verifier: String,
    pub state: String,
    pub auth_url: String,
}

fn random_hex(bytes: usize) -> String {
    let mut out = String::with_capacity(bytes * 2);
    while out.len() < bytes * 2 {
        out.push_str(&uuid::Uuid::new_v4().simple().to_string());
    }
    out.truncate(bytes * 2);
    out
}

pub fn new_pkce() -> Pkce {
    let verifier = random_hex(64);
    let state = random_hex(32);
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(verifier.as_bytes()));
    let auth_url = format!(
        "{AUTHORIZE_URL}?response_type=code&client_id={CLIENT_ID}&redirect_uri={}&scope={}&state={state}&code_challenge={challenge}&code_challenge_method=S256&id_token_add_organizations=true&codex_cli_simplified_flow=true&originator=codex-tui",
        urlencoding::encode(REDIRECT_URI),
        urlencoding::encode(SCOPES),
    );
    Pkce {
        verifier,
        state,
        auth_url,
    }
}

/// 从用户粘贴的回调地址（或裸查询串）里取出 code 与 state
pub fn parse_callback(raw: &str) -> Result<(String, String), String> {
    let raw = raw.trim();
    let query = raw
        .split_once('?')
        .map(|(_, q)| q)
        .unwrap_or(raw)
        .split('#')
        .next()
        .unwrap_or_default();
    let (mut code, mut state) = (None, None);
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let value = urlencoding::decode(&value.replace('+', " "))
            .map(|v| v.into_owned())
            .unwrap_or_default();
        match key {
            "code" => code = Some(value),
            "state" => state = Some(value),
            "error" if !value.is_empty() => return Err(format!("授权失败: {value}")),
            _ => {}
        }
    }
    match (
        code.filter(|c| !c.is_empty()),
        state.filter(|s| !s.is_empty()),
    ) {
        (Some(code), Some(state)) => Ok((code, state)),
        _ => Err("回调地址缺少 code 或 state".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jwt(claims: Value) -> String {
        let enc = |v: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v);
        format!("{}.{}.sig", enc(b"{}"), enc(claims.to_string().as_bytes()))
    }

    #[test]
    fn identity_survives_absurd_expires_in() {
        let set = TokenSet {
            access_token: jwt(serde_json::json!({})),
            refresh_token: None,
            id_token: None,
            expires_in: i64::MAX,
        };
        // 不 panic，并回退到一个合理的未来时间
        let expires = set.identity().expires_at.expect("fallback expiry");
        assert!(expires > Utc::now());
    }

    #[test]
    fn identity_prefers_id_token_and_fills_gaps_from_access_token() {
        let id = jwt(serde_json::json!({
            "email": "a@x.com",
            "https://api.openai.com/auth": {"chatgpt_account_id": "acct-1", "chatgpt_plan_type": "plus"}
        }));
        let at = jwt(serde_json::json!({
            "exp": 1_900_000_000,
            "https://api.openai.com/profile": {"email": "other@x.com"},
            "https://api.openai.com/auth": {"chatgpt_plan_type": "pro"}
        }));
        let identity = identity_from_tokens(&[&id, &at]);
        assert_eq!(identity.email, "a@x.com");
        assert_eq!(identity.chatgpt_account_id, "acct-1");
        assert_eq!(identity.plan_type, "plus");
        assert_eq!(identity.expires_at.unwrap().timestamp(), 1_900_000_000);
    }

    #[test]
    fn access_token_profile_email_is_used_when_id_token_absent() {
        let at = jwt(serde_json::json!({"https://api.openai.com/profile": {"email": "p@x.com"}}));
        assert_eq!(identity_from_tokens(&[&at]).email, "p@x.com");
        assert_eq!(identity_from_tokens(&["not-a-jwt"]), Identity::default());
    }

    #[test]
    fn pkce_url_carries_challenge_of_verifier() {
        let pkce = new_pkce();
        assert_eq!(pkce.verifier.len(), 128);
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(Sha256::digest(pkce.verifier.as_bytes()));
        assert!(
            pkce.auth_url
                .contains(&format!("code_challenge={challenge}"))
        );
        assert!(pkce.auth_url.contains(&format!("state={}", pkce.state)));
        assert!(
            pkce.auth_url
                .contains("redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback")
        );
    }

    #[test]
    fn callback_parsing_accepts_full_url_and_rejects_errors() {
        let (code, state) =
            parse_callback("http://localhost:1455/auth/callback?code=ab%2Bc&state=st#x").unwrap();
        assert_eq!((code.as_str(), state.as_str()), ("ab+c", "st"));
        assert!(parse_callback("code=1&state=2").is_ok());
        assert!(parse_callback("http://localhost:1455/auth/callback?error=access_denied").is_err());
        assert!(parse_callback("http://localhost:1455/auth/callback?code=1").is_err());
    }
}
