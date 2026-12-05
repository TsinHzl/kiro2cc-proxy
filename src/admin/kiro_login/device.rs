// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! AWS SSO OIDC 设备码登录：client 注册、设备授权、token 轮询。
//!
//! 拆分为三个内聚辅助函数：
//! - [`register_client`]：注册 public client
//! - [`request_device_code`]：申请设备码
//! - [`exchange_device_code`]：一次 token 轮询，返回归一化的轮询结果

use std::time::Duration;

use chrono::{Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};

use super::session::{KiroLoginSessions, PendingLogin, expires_after};
use super::{
    DEFAULT_DEVICE_INTERVAL_SECS, DEFAULT_TOKEN_EXPIRES_IN_SECS, DEVICE_MIN_EXPIRES_SECS,
    KIRO_BUILDER_ID_START_URL, KIRO_DEFAULT_REGION, KIRO_OIDC_HOST_FMT, KIRO_OIDC_SCOPES,
    KiroLoginError, truncate_upstream_body, validate_region,
};
use crate::admin::types::{
    KiroDevicePollResponse, KiroDevicePollStatus, StartKiroDeviceLoginRequest,
    StartKiroDeviceLoginResponse,
};
use crate::kiro::model::credentials::KiroCredentials;
use crate::kiro::token_manager::MultiTokenManager;

/// 设备码授权 grant type
const DEVICE_CODE_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// `client/register` 请求体
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ClientRegisterRequest<'a> {
    client_name: &'a str,
    client_type: &'a str,
    scopes: [&'a str; 5],
    grant_types: [&'a str; 2],
    issuer_url: &'a str,
}

/// `client/register` 响应
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClientRegisterResponse {
    client_id: String,
    #[serde(default)]
    client_secret: String,
}

/// `device_authorization` 请求体
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DeviceAuthorizationRequest<'a> {
    client_id: &'a str,
    client_secret: &'a str,
    start_url: &'a str,
}

/// `device_authorization` 响应
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceAuthorizationResponse {
    device_code: String,
    user_code: String,
    #[serde(default)]
    verification_uri_complete: String,
    #[serde(default)]
    expires_in: i64,
    #[serde(default)]
    interval: u64,
}

/// token 轮询请求体
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DeviceTokenRequest<'a> {
    client_id: &'a str,
    client_secret: &'a str,
    grant_type: &'a str,
    device_code: &'a str,
}

/// token 轮询成功响应（AWS SSO OIDC 风格）
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceTokenResponse {
    #[serde(default)]
    access_token: String,
    #[serde(default)]
    id_token: Option<String>,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<i64>,
}

/// token 轮询错误响应
#[derive(Debug, Deserialize)]
struct DeviceTokenError {
    #[serde(default)]
    error: String,
}

/// 一次上游轮询的归一化结果
enum PollOutcome {
    /// 继续等待（`authorization_pending`）
    Pending,
    /// 上游要求降低频率
    SlowDown,
    /// 用户批准，拿到令牌
    Completed(DeviceTokenResponse),
    /// RFC 8628 终态：会话应销毁
    Fatal(KiroLoginError),
    /// 可重试失败：会话保留
    Retryable(KiroLoginError),
}

/// OIDC 端点
fn oidc_endpoint(region: &str, path: &str) -> String {
    let host = KIRO_OIDC_HOST_FMT.replace("{region}", region);
    format!("{host}{path}")
}

/// 注册 public client
async fn register_client(
    client: &reqwest::Client,
    region: &str,
    start_url: &str,
) -> Result<ClientRegisterResponse, KiroLoginError> {
    let body = ClientRegisterRequest {
        client_name: "kiro2cc-proxy",
        client_type: "public",
        scopes: KIRO_OIDC_SCOPES,
        grant_types: [DEVICE_CODE_GRANT_TYPE, "refresh_token"],
        issuer_url: start_url,
    };
    let resp = client
        .post(oidc_endpoint(region, "/client/register"))
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| KiroLoginError::Upstream(format!("注册 OIDC 客户端失败: {e}")))?;
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(KiroLoginError::Upstream(format!(
            "注册 OIDC 客户端失败: HTTP {status} {}",
            truncate_upstream_body(&text)
        )));
    }
    resp.json()
        .await
        .map_err(|e| KiroLoginError::Upstream(format!("注册响应解析失败: {e}")))
}

/// 申请设备码
async fn request_device_code(
    client: &reqwest::Client,
    region: &str,
    client_id: &str,
    client_secret: &str,
    start_url: &str,
) -> Result<DeviceAuthorizationResponse, KiroLoginError> {
    let body = DeviceAuthorizationRequest {
        client_id,
        client_secret,
        start_url,
    };
    let resp = client
        .post(oidc_endpoint(region, "/device_authorization"))
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| KiroLoginError::Upstream(format!("申请设备码失败: {e}")))?;
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        return Err(KiroLoginError::Upstream(format!(
            "申请设备码失败: HTTP {status} {}",
            truncate_upstream_body(&text)
        )));
    }
    resp.json()
        .await
        .map_err(|e| KiroLoginError::Upstream(format!("设备码响应解析失败: {e}")))
}

/// 发起设备码登录
pub(crate) async fn start_device_login(
    sessions: &KiroLoginSessions,
    token_manager: &MultiTokenManager,
    req: StartKiroDeviceLoginRequest,
) -> Result<StartKiroDeviceLoginResponse, KiroLoginError> {
    let region = req
        .region
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(KIRO_DEFAULT_REGION)
        .to_string();
    validate_region(&region)?;
    let start_url = req
        .start_url
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(KIRO_BUILDER_ID_START_URL)
        .to_string();
    let enterprise = start_url != KIRO_BUILDER_ID_START_URL;

    let client = token_manager
        .oauth_http_client()
        .map_err(|e| KiroLoginError::Upstream(format!("构建 HTTP 客户端失败: {e}")))?;
    let registered = register_client(&client, &region, &start_url).await?;
    let auth = request_device_code(
        &client,
        &region,
        &registered.client_id,
        &registered.client_secret,
        &start_url,
    )
    .await?;

    let interval = if auth.interval == 0 {
        DEFAULT_DEVICE_INTERVAL_SECS
    } else {
        auth.interval
    };
    let expires_secs = auth.expires_in.max(DEVICE_MIN_EXPIRES_SECS);
    let expires_at = expires_after(Duration::from_secs(expires_secs as u64));
    let remaining = expires_at
        .checked_duration_since(std::time::Instant::now())
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let session_id = uuid::Uuid::new_v4().to_string();
    sessions.put(
        session_id.clone(),
        PendingLogin::Device {
            region,
            client_id: registered.client_id,
            client_secret: registered.client_secret,
            device_code: auth.device_code,
            interval,
            enterprise,
            expires_at,
            in_flight: false,
        },
    );

    Ok(StartKiroDeviceLoginResponse {
        session: session_id,
        user_code: auth.user_code,
        verification_uri_complete: auth.verification_uri_complete,
        interval,
        expires_at: remaining.to_string(),
    })
}

/// 发送一次 token 轮询并把上游响应归一化为 [`PollOutcome`]
async fn exchange_device_code(
    client: &reqwest::Client,
    region: &str,
    client_id: &str,
    client_secret: &str,
    device_code: &str,
) -> PollOutcome {
    let body = DeviceTokenRequest {
        client_id,
        client_secret,
        grant_type: DEVICE_CODE_GRANT_TYPE,
        device_code,
    };
    let response = match client
        .post(oidc_endpoint(region, "/token"))
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(e) => {
            return PollOutcome::Retryable(KiroLoginError::Upstream(format!("轮询请求失败: {e}")));
        }
    };

    let status = response.status();
    if !status.is_success() {
        let body_text = response.text().await.unwrap_or_default();
        let code = serde_json::from_str::<DeviceTokenError>(&body_text)
            .map(|e| e.error)
            .unwrap_or_default();
        return match code.as_str() {
            "authorization_pending" => PollOutcome::Pending,
            "slow_down" => PollOutcome::SlowDown,
            "expired_token" => PollOutcome::Fatal(KiroLoginError::Upstream(
                "设备授权已过期，请重新开始".to_string(),
            )),
            "access_denied" => {
                PollOutcome::Fatal(KiroLoginError::Upstream("用户拒绝了授权请求".to_string()))
            }
            // client 失效 / 设备码已被消费：同一组 (client, device_code) 重试不可能成功，属终态
            "invalid_client" => PollOutcome::Fatal(KiroLoginError::Upstream(format!(
                "客户端凭据无效: HTTP {status} {}",
                truncate_upstream_body(&body_text)
            ))),
            "invalid_grant" => PollOutcome::Fatal(KiroLoginError::Upstream(format!(
                "设备码无效或已被使用: HTTP {status} {}",
                truncate_upstream_body(&body_text)
            ))),
            // 其余（429 / 5xx / 无法解析）按可重试处理：保留会话
            _ => PollOutcome::Retryable(KiroLoginError::Upstream(format!(
                "设备授权失败: HTTP {status} {}",
                truncate_upstream_body(&body_text)
            ))),
        };
    }

    match response.json::<DeviceTokenResponse>().await {
        Ok(data) if !data.access_token.is_empty() => PollOutcome::Completed(data),
        Ok(_) => PollOutcome::Fatal(KiroLoginError::Upstream(
            "设备授权响应缺少 accessToken".to_string(),
        )),
        Err(e) => PollOutcome::Fatal(KiroLoginError::Upstream(format!("令牌响应解析失败: {e}"))),
    }
}

/// 把设备码会话与上游令牌组装为待入库凭据
fn build_device_credential(
    data: DeviceTokenResponse,
    region: String,
    client_id: String,
    client_secret: String,
    enterprise: bool,
) -> Result<KiroCredentials, KiroLoginError> {
    let refresh_token = data
        .refresh_token
        .filter(|v| !v.is_empty())
        .ok_or_else(|| KiroLoginError::Upstream("设备授权响应缺少 refreshToken".to_string()))?;
    // IdC 约定：access_token 存 idToken（数据面），sso_access_token 存原始 accessToken（控制面）
    let data_plane_token = data
        .id_token
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| data.access_token.clone());
    // idToken 是 JWT，payload 含 email；Builder ID 个人账号不支持 getUsageLimits，
    // 从这里取邮箱是唯一途径（同时供 email 级去重使用）
    let email = super::extract_email(&data_plane_token);
    let expires_at = Utc::now()
        + ChronoDuration::seconds(data.expires_in.unwrap_or(DEFAULT_TOKEN_EXPIRES_IN_SECS));

    Ok(KiroCredentials {
        id: None,
        access_token: Some(data_plane_token),
        sso_access_token: Some(data.access_token),
        refresh_token: Some(refresh_token),
        profile_arn: None,
        expires_at: Some(expires_at.to_rfc3339()),
        auth_method: Some("idc".to_string()),
        client_id: Some(client_id),
        client_secret: Some(client_secret),
        // Builder ID 不写 provider（前端按 auth_method=idc 派生展示）；
        // Enterprise 写 "Enterprise"，与 normalizeImportProvider 口径一致
        provider: enterprise.then(|| "Enterprise".to_string()),
        token_endpoint: None,
        scopes: None,
        priority: 0,
        region: Some(region),
        auth_region: None,
        api_region: None,
        machine_id: None,
        email,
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

/// 轮询设备码授权结果
pub(crate) async fn poll_device_login(
    sessions: &std::sync::Arc<KiroLoginSessions>,
    token_manager: &MultiTokenManager,
    session_id: &str,
) -> Result<(KiroDevicePollResponse, Option<KiroCredentials>), KiroLoginError> {
    // 抢占一次上游轮询；已有请求在途时直接返回 pending
    let Some(mut lease) = sessions.claim_device_poll(session_id)? else {
        let interval = match sessions.peek(session_id) {
            Some(PendingLogin::Device { interval, .. }) => interval,
            _ => DEFAULT_DEVICE_INTERVAL_SECS,
        };
        return Ok((pending_response(interval, false), None));
    };

    // claim_device_poll 已过滤非 Device 会话，此处恒为 Device
    let Some(PendingLogin::Device {
        region,
        client_id,
        client_secret,
        device_code,
        interval,
        enterprise,
        ..
    }) = lease.take_pending()
    else {
        unreachable!("claim_device_poll 保证租约只包含 Device 会话")
    };

    let client = token_manager
        .oauth_http_client()
        .map_err(|e| KiroLoginError::Upstream(format!("构建 HTTP 客户端失败: {e}")))?;

    let outcome =
        exchange_device_code(&client, &region, &client_id, &client_secret, &device_code).await;

    match outcome {
        PollOutcome::Pending => Ok((pending_response(interval, false), None)),
        PollOutcome::SlowDown => {
            // RFC 8628 §3.5：本次及后续轮询间隔递增，且需持久化到会话
            let next_interval = interval.saturating_add(5);
            sessions.set_device_interval(session_id, next_interval);
            Ok((pending_response(next_interval, true), None))
        }
        PollOutcome::Retryable(err) => Err(err),
        PollOutcome::Fatal(err) => {
            lease.terminate();
            Err(err)
        }
        PollOutcome::Completed(data) => {
            // 上游已消费设备码：无论建号成功与否都必须销毁会话，
            // 否则后续轮询只会得到 invalid_grant 并持续打到 TTL
            let cred =
                match build_device_credential(data, region, client_id, client_secret, enterprise) {
                    Ok(cred) => cred,
                    Err(e) => {
                        lease.terminate();
                        return Err(e);
                    }
                };
            lease.terminate();
            Ok((
                KiroDevicePollResponse {
                    status: KiroDevicePollStatus::Completed,
                    interval,
                    slow_down: false,
                    credential_id: None,
                    message: None,
                },
                Some(cred),
            ))
        }
    }
}

/// 构造 pending 响应
fn pending_response(interval: u64, slow_down: bool) -> KiroDevicePollResponse {
    KiroDevicePollResponse {
        status: KiroDevicePollStatus::Pending,
        interval,
        slow_down,
        credential_id: None,
        message: None,
    }
}
