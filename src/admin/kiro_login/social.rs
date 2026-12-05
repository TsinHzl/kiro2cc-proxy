// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Social（Google / GitHub）PKCE 登录：门户 URL 拼装、回调 URL 解析、授权码兑换。
//!
//! 未引入 `url` crate（项目依赖清单无此项），回调 URL 用标准库字符串切分解析。

use std::time::Duration;

use chrono::{Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};

use super::pkce::{PkcePair, generate_pkce};
use super::session::{KiroLoginSessions, PendingLogin, expires_after};
use super::{
    KIRO_PORTAL_URL, KIRO_SOCIAL_REDIRECT_URI, KIRO_SOCIAL_TOKEN_URL, KiroLoginError,
    SOCIAL_SESSION_TTL_SECS, truncate_upstream_body,
};
use crate::admin::types::{FinishKiroSocialLoginRequest, StartKiroSocialLoginResponse};
use crate::kiro::model::credentials::KiroCredentials;
use crate::kiro::token_manager::MultiTokenManager;

/// 回调 URL 中允许的路径白名单
const CALLBACK_PATHS: [&str; 2] = ["/oauth/callback", "/signin/callback"];

/// 解析后的回调参数
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CallbackParams {
    /// 授权码
    pub(crate) code: String,
    /// CSRF state
    pub(crate) state: String,
    /// 门户返回的登录方式（如 `github`）
    pub(crate) login_option: Option<String>,
    /// 回调路径（兑换时用作 redirect_uri 的后缀）
    pub(crate) path: String,
}

/// 拼装门户授权 URL（query 按 key 字母序，与上游期望一致）
pub(crate) fn build_portal_url(challenge: &str, state: &str, redirect_uri: &str) -> String {
    format!(
        "{KIRO_PORTAL_URL}?code_challenge={}&code_challenge_method=S256&redirect_from=KiroIDE&redirect_uri={}&state={}",
        urlencoding::encode(challenge),
        urlencoding::encode(redirect_uri),
        urlencoding::encode(state),
    )
}

/// 解析用户粘贴的回调 URL。
///
/// 期望形如 `http://127.0.0.1:3128/oauth/callback?code=...&state=...`；
/// 只接受整条 URL（裸 code 无法定位 path，会被拒绝）。
pub(crate) fn parse_callback_url(raw: &str) -> Result<CallbackParams, KiroLoginError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(KiroLoginError::Invalid("回调地址不能为空".to_string()));
    }

    // 拆 scheme://host[:port][/path][?query][#fragment]
    let after_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .ok_or_else(|| KiroLoginError::Invalid("回调地址无法解析：缺少协议前缀".to_string()))?;
    // 去掉 fragment
    let without_fragment = after_scheme.split('#').next().unwrap_or(after_scheme);
    let (path_and_query, _) = match without_fragment.find('/') {
        Some(idx) => (&without_fragment[idx..], &without_fragment[..idx]),
        None => {
            return Err(KiroLoginError::Invalid(
                "回调地址路径应为 /oauth/callback 或 /signin/callback".to_string(),
            ));
        }
    };
    let (path, query) = match path_and_query.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (path_and_query, None),
    };

    if !CALLBACK_PATHS.contains(&path) {
        return Err(KiroLoginError::Invalid(
            "回调地址路径应为 /oauth/callback 或 /signin/callback".to_string(),
        ));
    }

    let mut code = None;
    let mut state = None;
    let mut login_option = None;
    let mut error = None;
    if let Some(query) = query {
        for pair in query.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (raw_key, raw_value) = pair.split_once('=').unwrap_or((pair, ""));
            let key = decode_component(raw_key);
            let value = decode_component(raw_value);
            match key.as_str() {
                "code" => code = Some(value),
                "state" => state = Some(value),
                "login_option" => login_option = Some(value),
                "error" => error = Some(value),
                _ => {}
            }
        }
    }

    if let Some(err) = error.filter(|e| !e.is_empty()) {
        return Err(KiroLoginError::Invalid(format!("门户返回错误: {err}")));
    }
    let code = code
        .filter(|c| !c.is_empty())
        .ok_or_else(|| KiroLoginError::Invalid("回调地址缺少 code".to_string()))?;
    let state = state
        .filter(|s| !s.is_empty())
        .ok_or_else(|| KiroLoginError::Invalid("回调地址缺少 state".to_string()))?;

    Ok(CallbackParams {
        code,
        state,
        login_option,
        path: path.to_string(),
    })
}

/// `application/x-www-form-urlencoded` 分量解码（`+` 视为空格，并处理 `%XX`）
fn decode_component(raw: &str) -> String {
    let replaced = raw.replace('+', " ");
    urlencoding::decode(&replaced)
        .map(|v| v.into_owned())
        .unwrap_or(replaced)
}

/// Social 兑换响应：同时兼容 camelCase 与标准 OAuth2 snake_case
#[derive(Debug, Deserialize)]
pub(crate) struct SocialTokenResponse {
    #[serde(default, alias = "accessToken")]
    pub(crate) access_token: Option<String>,
    #[serde(default, alias = "refreshToken")]
    pub(crate) refresh_token: Option<String>,
    #[serde(default, alias = "profileArn")]
    pub(crate) profile_arn: Option<String>,
    #[serde(default, alias = "expiresIn")]
    pub(crate) expires_in: Option<i64>,
}

/// 解析兑换响应 JSON（暴露给单测，便于锁定两种命名兼容性）
#[cfg(test)]
pub(crate) fn parse_social_token_response(body: &str) -> Result<SocialTokenResponse, String> {
    serde_json::from_str(body).map_err(|e| e.to_string())
}

/// 兑换请求体
#[derive(Debug, Serialize)]
struct ExchangeRequest<'a> {
    code: &'a str,
    code_verifier: &'a str,
    redirect_uri: &'a str,
}

/// 发起 Social 登录：生成 PKCE、存会话、返回门户 URL
pub(crate) async fn start_social_login(
    sessions: &KiroLoginSessions,
) -> Result<StartKiroSocialLoginResponse, KiroLoginError> {
    let PkcePair {
        verifier,
        challenge,
        state,
    } = generate_pkce();
    let url = build_portal_url(&challenge, &state, KIRO_SOCIAL_REDIRECT_URI);

    sessions.put(
        state.clone(),
        PendingLogin::Social {
            code_verifier: verifier,
            redirect_uri: KIRO_SOCIAL_REDIRECT_URI.to_string(),
            expires_at: expires_after(Duration::from_secs(SOCIAL_SESSION_TTL_SECS)),
        },
    );

    Ok(StartKiroSocialLoginResponse {
        auth_url: url,
        session: state,
        redirect_uri: KIRO_SOCIAL_REDIRECT_URI.to_string(),
    })
}

/// 完成 Social 登录：校验 state、兑换 token、构造凭据
pub(crate) async fn finish_social_login(
    sessions: &KiroLoginSessions,
    token_manager: &MultiTokenManager,
    req: FinishKiroSocialLoginRequest,
) -> Result<KiroCredentials, KiroLoginError> {
    let callback = parse_callback_url(&req.callback_url)?;

    // 会话以 state 为 key，查表命中即代表 state 来自本服务签发的登录会话
    // （state 为 16 字节随机量，不可枚举）。
    // 用 take 一次性取出：并发重复提交时只有一个请求能拿到 verifier，
    // 第二个请求会因会话已被消费而直接返回 SessionExpired。
    let pending = sessions
        .take(&callback.state)
        .ok_or(KiroLoginError::SessionExpired)?;
    let (verifier, redirect_uri) = match pending {
        PendingLogin::Social {
            code_verifier,
            redirect_uri,
            ..
        } => (code_verifier, redirect_uri),
        PendingLogin::Device { .. } => {
            return Err(KiroLoginError::Invalid(
                "该会话不是 Social 登录会话".to_string(),
            ));
        }
    };

    // 兑换请求的 redirect_uri = 授权时用的 base + 回调 path（+ login_option）
    let mut exchange_redirect = format!("{redirect_uri}{}", callback.path);
    if let Some(opt) = callback.login_option.as_deref().filter(|v| !v.is_empty()) {
        exchange_redirect.push_str("?login_option=");
        exchange_redirect.push_str(&urlencoding::encode(opt));
    }

    let client = token_manager
        .oauth_http_client()
        .map_err(|e| KiroLoginError::Upstream(format!("构建 HTTP 客户端失败: {e}")))?;

    let response = client
        .post(KIRO_SOCIAL_TOKEN_URL)
        .header("Accept", "application/json, text/plain, */*")
        .header("Content-Type", "application/json")
        .header(
            "User-Agent",
            format!("KiroIDE-{}", token_manager.config().kiro_version),
        )
        .json(&ExchangeRequest {
            code: &callback.code,
            code_verifier: &verifier,
            redirect_uri: &exchange_redirect,
        })
        .send()
        .await
        .map_err(|e| KiroLoginError::Upstream(format!("兑换请求失败: {e}")))?;

    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(KiroLoginError::Upstream(format!(
            "授权码兑换失败: HTTP {status} {}",
            truncate_upstream_body(&body)
        )));
    }

    let data: SocialTokenResponse = response
        .json()
        .await
        .map_err(|e| KiroLoginError::Upstream(format!("兑换响应解析失败: {e}")))?;

    let access_token = data
        .access_token
        .filter(|v| !v.is_empty())
        .ok_or_else(|| KiroLoginError::Upstream("兑换响应缺少 accessToken".to_string()))?;
    let refresh_token = data
        .refresh_token
        .filter(|v| !v.is_empty())
        .ok_or_else(|| KiroLoginError::Upstream("兑换响应缺少 refreshToken".to_string()))?;

    let expires_at = Utc::now()
        + ChronoDuration::seconds(
            data.expires_in
                .unwrap_or(super::DEFAULT_TOKEN_EXPIRES_IN_SECS),
        );

    // login_option=github → Github，其余（含缺省）→ Google
    let provider = match callback.login_option.as_deref() {
        Some(opt) if opt.eq_ignore_ascii_case("github") => "Github",
        _ => "Google",
    };

    Ok(KiroCredentials {
        id: None,
        access_token: Some(access_token),
        sso_access_token: None,
        refresh_token: Some(refresh_token),
        profile_arn: data.profile_arn.filter(|v| !v.is_empty()),
        expires_at: Some(expires_at.to_rfc3339()),
        auth_method: Some("social".to_string()),
        client_id: None,
        client_secret: None,
        provider: Some(provider.to_string()),
        token_endpoint: None,
        scopes: None,
        priority: 0,
        // Social 不写 region：与手动粘贴 refreshToken 路径一致，刷新跟随全局配置
        region: None,
        auth_region: None,
        api_region: None,
        machine_id: None,
        email: None,
        nickname: None,
        subscription_title: None,
        proxy_url: None,
        proxy_username: None,
        proxy_password: None,
        disabled: false,
        endpoint: None,
        thinking_adaptive: true,
        reserve_percent: None,
        reserve_credits: None,
        created_at: Some(Utc::now().to_rfc3339()),
    })
}
