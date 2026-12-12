// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Kiro OAuth 登录：Social（Google / GitHub）PKCE 授权与 AWS Builder ID / Enterprise 设备码授权。
//!
//! 两条链路的产物都是一组 accessToken / refreshToken，落库后由既有刷新链路
//! （`token_manager::refresh`）接管，本模块不参与后续刷新。

mod device;
mod handlers;
mod jwt;
mod pkce;
mod session;
mod social;
#[cfg(test)]
mod tests;

pub(crate) use device::{poll_device_login, start_device_login};
pub(crate) use handlers::{
    finish_kiro_social_login, poll_kiro_device_login, start_kiro_device_login,
    start_kiro_social_login,
};
pub(crate) use jwt::extract_email;
pub(crate) use session::KiroLoginSessions;
pub(crate) use social::{finish_social_login, start_social_login};

/// Kiro 门户授权页
pub(crate) const KIRO_PORTAL_URL: &str = "https://app.kiro.dev/signin";
/// Social 授权码兑换端点（固定 us-east-1，与 codex2api 一致）
pub(crate) const KIRO_SOCIAL_TOKEN_URL: &str =
    "https://prod.us-east-1.auth.desktop.kiro.dev/oauth/token";
/// Social 授权请求使用的 redirect_uri（不含回调路径）
pub(crate) const KIRO_SOCIAL_REDIRECT_URI: &str = "http://127.0.0.1:3128";
/// AWS SSO OIDC 端点模板
pub(crate) const KIRO_OIDC_HOST_FMT: &str = "https://oidc.{region}.amazonaws.com";
/// Builder ID 的默认 issuer / startUrl
pub(crate) const KIRO_BUILDER_ID_START_URL: &str = "https://view.awsapps.com/start";
/// 设备码默认 region
pub(crate) const KIRO_DEFAULT_REGION: &str = "us-east-1";
/// 设备码注册 public client 时申请的 scope
pub(crate) const KIRO_OIDC_SCOPES: [&str; 5] = [
    "codewhisperer:completions",
    "codewhisperer:analysis",
    "codewhisperer:conversations",
    "codewhisperer:transformations",
    "codewhisperer:taskassist",
];
/// Social 登录会话有效期
pub(crate) const SOCIAL_SESSION_TTL_SECS: u64 = 15 * 60;
/// 设备码轮询间隔缺省值（上游未给出或 <= 0 时）
pub(crate) const DEFAULT_DEVICE_INTERVAL_SECS: u64 = 5;
/// 设备码有效期下限
pub(crate) const DEVICE_MIN_EXPIRES_SECS: i64 = 60;
/// 设备码 token 缺省有效期
pub(crate) const DEFAULT_TOKEN_EXPIRES_IN_SECS: i64 = 3600;
/// OAuth 错误响应中回显的上游响应体最大长度
pub(crate) const UPSTREAM_ERROR_BODY_LIMIT: usize = 300;

/// 由上游 `expiresIn`（秒）换算绝对过期时间。
///
/// 上游属于系统边界，异常值（非正数 / 溢出）一律按上游错误拒绝，
/// 不走 chrono 的 panic 路径（`TimeDelta::seconds` 与 `DateTime + TimeDelta` 均会 panic）。
pub(crate) fn expires_at_from_secs(
    secs: Option<i64>,
    label: &str,
) -> Result<chrono::DateTime<chrono::Utc>, KiroLoginError> {
    let secs = match secs {
        Some(s) if s > 0 => s,
        Some(bad) => {
            return Err(KiroLoginError::Upstream(format!(
                "{label} expiresIn 非法（必须为正数）: {bad}"
            )));
        }
        None => DEFAULT_TOKEN_EXPIRES_IN_SECS,
    };
    let delta = chrono::Duration::try_seconds(secs)
        .ok_or_else(|| KiroLoginError::Upstream(format!("{label} expiresIn 超出范围: {secs}")))?;
    chrono::Utc::now()
        .checked_add_signed(delta)
        .ok_or_else(|| KiroLoginError::Upstream(format!("{label} expiresIn 超出范围: {secs}")))
}

/// 截断上游响应体，避免错误信息过长（按字符边界截断，不做字段级脱敏）
pub(crate) fn truncate_upstream_body(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.chars().count() <= UPSTREAM_ERROR_BODY_LIMIT {
        return trimmed.to_string();
    }
    let cut: String = trimmed.chars().take(UPSTREAM_ERROR_BODY_LIMIT).collect();
    format!("{cut}…")
}

/// 校验 region 只含小写字母、数字与连字符，防止拼进主机名时被注入
pub(crate) fn validate_region(region: &str) -> Result<(), KiroLoginError> {
    let valid = !region.is_empty()
        && region.len() <= 32
        && region
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && region.starts_with(|c: char| c.is_ascii_lowercase());
    if valid {
        Ok(())
    } else {
        Err(KiroLoginError::Invalid(format!(
            "region 格式非法: {region}（仅允许小写字母、数字与连字符，最长 32）"
        )))
    }
}

/// OAuth 登录错误：区分请求方问题（invalid）与上游问题（upstream）
#[derive(Debug)]
pub(crate) enum KiroLoginError {
    /// 请求参数或会话状态有误（对应 400）
    Invalid(String),
    /// 上游调用失败（对应 502）
    Upstream(String),
    /// 会话不存在或已过期（对应 400）
    SessionExpired,
    /// 容量已满且所有会话都持有轮询租约
    CapacityReached,
}

impl KiroLoginError {
    pub(crate) fn status_code(&self) -> axum::http::StatusCode {
        use axum::http::StatusCode;
        match self {
            Self::Invalid(_) | Self::SessionExpired => StatusCode::BAD_REQUEST,
            Self::Upstream(_) => StatusCode::BAD_GATEWAY,
            Self::CapacityReached => StatusCode::SERVICE_UNAVAILABLE,
        }
    }

    pub(crate) fn message(&self) -> &str {
        match self {
            Self::Invalid(msg) | Self::Upstream(msg) => msg,
            Self::SessionExpired => "登录会话不存在或已过期，请重新开始",
            Self::CapacityReached => "登录会话已满，所有会话均在轮询中，请稍后重试",
        }
    }
}

impl std::fmt::Display for KiroLoginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for KiroLoginError {}
