use axum::{
    Json,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};

use super::{AdminState, types::AdminErrorResponse};
use crate::model::system_prompts::{Change, Error};

fn unavailable() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(AdminErrorResponse::api_error("预设存储不可用")),
    )
        .into_response()
}

pub(super) async fn list(State(state): State<AdminState>) -> Response {
    let (Some(store), Some(keys)) = (state.system_prompts, state.api_key_manager) else {
        return unavailable();
    };
    Json(store.snapshot(|id| keys.get_by_id(id).is_some())).into_response()
}

pub(super) async fn update(
    State(state): State<AdminState>,
    Json(change): Json<Change>,
) -> Response {
    let (Some(store), Some(keys)) = (state.system_prompts, state.api_key_manager) else {
        return unavailable();
    };
    let result = tokio::task::spawn_blocking(move || {
        store.update(change, |id| keys.get_by_id(id).is_some())
    })
    .await;
    let (status, error) = match result.unwrap_or_else(|e| Err(Error::Save(e.into()))) {
        Ok(saved) => return Json(saved).into_response(),
        Err(Error::Invalid) => (
            StatusCode::BAD_REQUEST,
            AdminErrorResponse::invalid_request("名称重复或内容为空"),
        ),
        Err(Error::Missing) => (
            StatusCode::NOT_FOUND,
            AdminErrorResponse::not_found("密钥或预设不存在"),
        ),
        Err(Error::InUse) => (
            StatusCode::CONFLICT,
            AdminErrorResponse::invalid_request("请先解除绑定"),
        ),
        Err(Error::Save(e)) => {
            tracing::error!(error = %e, "系统提示词预设写入失败");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                AdminErrorResponse::internal_error("预设保存失败"),
            )
        }
    };
    (status, Json(error)).into_response()
}
