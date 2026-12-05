// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Kiro OAuth 登录的 HTTP handler：4 个端点全部挂在 admin 认证中间件之后。

use axum::{
    Json,
    extract::State,
    response::{IntoResponse, Response},
};

use super::{
    KiroLoginError, finish_social_login, poll_device_login, start_device_login, start_social_login,
};
use crate::admin::middleware::AdminState;
use crate::admin::types::{
    AdminErrorResponse, FinishKiroSocialLoginRequest, KiroDevicePollRequest, KiroDevicePollStatus,
    StartKiroDeviceLoginRequest,
};

/// 将登录错误映射为统一错误响应
fn error_response(err: KiroLoginError) -> Response {
    let status = err.status_code();
    let body = AdminErrorResponse::api_error(err.message().to_string());
    (status, Json(body)).into_response()
}

/// POST /api/admin/credentials/kiro/social/auth-url
pub async fn start_kiro_social_login(State(state): State<AdminState>) -> Response {
    match start_social_login(&state.kiro_login_sessions).await {
        Ok(resp) => Json(resp).into_response(),
        Err(e) => error_response(e),
    }
}

/// POST /api/admin/credentials/kiro/social/exchange
pub async fn finish_kiro_social_login(
    State(state): State<AdminState>,
    Json(payload): Json<FinishKiroSocialLoginRequest>,
) -> Response {
    let token_manager = state.service.token_manager();
    let cred = match finish_social_login(&state.kiro_login_sessions, token_manager, payload).await {
        Ok(cred) => cred,
        Err(e) => return error_response(e),
    };

    match state.service.add_credential_with_tokens(cred).await {
        Ok(resp) => Json(resp).into_response(),
        Err(e) => (e.status_code(), Json(e.into_response())).into_response(),
    }
}

/// POST /api/admin/credentials/kiro/device/start
pub async fn start_kiro_device_login(
    State(state): State<AdminState>,
    Json(payload): Json<StartKiroDeviceLoginRequest>,
) -> Response {
    let token_manager = state.service.token_manager();
    match start_device_login(&state.kiro_login_sessions, token_manager, payload).await {
        Ok(resp) => Json(resp).into_response(),
        Err(e) => error_response(e),
    }
}

/// POST /api/admin/credentials/kiro/device/poll
pub async fn poll_kiro_device_login(
    State(state): State<AdminState>,
    Json(payload): Json<KiroDevicePollRequest>,
) -> Response {
    let token_manager = state.service.token_manager();
    let (mut resp, cred) = match poll_device_login(
        &state.kiro_login_sessions,
        token_manager,
        &payload.session,
    )
    .await
    {
        Ok(v) => v,
        Err(e) => return error_response(e),
    };

    if let Some(cred) = cred {
        match state.service.add_credential_with_tokens(cred).await {
            Ok(created) => {
                resp.status = KiroDevicePollStatus::Completed;
                resp.credential_id = Some(created.credential_id);
                resp.message = Some(created.message);
            }
            Err(e) => return (e.status_code(), Json(e.into_response())).into_response(),
        }
    }

    Json(resp).into_response()
}
