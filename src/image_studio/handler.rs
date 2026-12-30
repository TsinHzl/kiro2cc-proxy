// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 生图工作台管理端 handler：模板 CRUD、任务创建/查询/删除与图片文件读取/删除。
//!
//! 统一挂载在 `/api/admin/image-studio/*` 下，由 `admin_auth_middleware` 鉴权；
//! 每个入口先执行 [`guard_decision`] 保证 `codexEnabled` 关闭一律 403、脱敏开启时生成一律 503。

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;

use crate::admin::AdminState;
use crate::admin::types::{AdminErrorResponse, SuccessResponse};
use crate::common::fs::run_blocking_io;

use super::model::{CreateJobRequest, PromptTemplate, TemplateUpsert};
use super::service::{ImageStudioService, StudioServiceError};
use super::store::StoreError;

/// 整个 JSON 请求（含 Base64 参考图）的上限为 48 MiB。
pub(crate) const IMAGE_STUDIO_BODY_LIMIT: usize = 48 * 1024 * 1024;

/// 门控判定纯函数：`!codex_enabled → 403` 永远最先判断，再存储未就绪 503，再生成时脱敏 503。
pub(crate) fn guard_decision(
    codex_enabled: bool,
    store_ready: bool,
    redact_active: bool,
    is_generate: bool,
) -> Result<(), (StatusCode, &'static str)> {
    if !codex_enabled {
        return Err((
            StatusCode::FORBIDDEN,
            "Codex 代理未开启，请先在设置页开启 Codex 代理",
        ));
    }
    if !store_ready {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "生图工作台存储未初始化"));
    }
    if is_generate && redact_active {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "隐私脱敏开启时不支持 Codex 生图直连，请先关闭脱敏开关",
        ));
    }
    Ok(())
}

fn error_response(status: StatusCode, message: impl Into<String>) -> Response {
    let message = message.into();
    let body = if status == StatusCode::TOO_MANY_REQUESTS {
        AdminErrorResponse::new("image_queue_full", message)
    } else if status == StatusCode::NOT_FOUND {
        AdminErrorResponse::not_found(message)
    } else if status == StatusCode::BAD_REQUEST {
        AdminErrorResponse::invalid_request(message)
    } else if status == StatusCode::INTERNAL_SERVER_ERROR {
        AdminErrorResponse::internal_error(message)
    } else {
        AdminErrorResponse::api_error(message)
    };
    (status, Json(body)).into_response()
}

fn guard(state: &AdminState, is_generate: bool) -> Result<(), Box<Response>> {
    guard_decision(
        crate::codex::enabled(),
        state.image_studio.is_some(),
        crate::redact::Scope::current().any(),
        is_generate,
    )
    .map_err(|(status, msg)| Box::new(error_response(status, msg)))
}

/// 在提取 JSON、路径和查询参数前检查；处理函数保留复核，以覆盖读取期间的开关变化。
pub(crate) async fn check_access(
    State(state): State<AdminState>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let generate =
        request.method() == axum::http::Method::POST && request.uri().path().ends_with("/jobs");
    if let Err(response) = guard(&state, generate) {
        return *response;
    }
    next.run(request).await
}

fn svc(state: &AdminState) -> Result<&std::sync::Arc<ImageStudioService>, Box<Response>> {
    state.image_studio.as_ref().ok_or_else(|| {
        Box::new(error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "生图工作台存储未初始化",
        ))
    })
}

fn map_service_err(e: StudioServiceError) -> Response {
    match e {
        StudioServiceError::Invalid(m) => error_response(StatusCode::BAD_REQUEST, m),
        StudioServiceError::Conflict(m) => error_response(StatusCode::CONFLICT, m),
        StudioServiceError::QueueFull(m) => error_response(StatusCode::TOO_MANY_REQUESTS, m),
        StudioServiceError::Internal(m) => error_response(StatusCode::INTERNAL_SERVER_ERROR, m),
    }
}

fn map_store_err(e: StoreError) -> Response {
    match e {
        StoreError::Conflict(m) => error_response(StatusCode::CONFLICT, m),
        StoreError::QueueFull(m) => error_response(StatusCode::TOO_MANY_REQUESTS, m),
        StoreError::Io(m) => error_response(StatusCode::INTERNAL_SERVER_ERROR, m),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct TemplatesQuery {
    pub q: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct JobsQuery {
    pub page: Option<usize>,
    #[serde(alias = "page_size")]
    pub page_size: Option<usize>,
    pub status: Option<String>,
    pub q: Option<String>,
    pub model: Option<String>,
}

impl Default for JobsQuery {
    fn default() -> Self {
        Self {
            page: Some(1),
            page_size: Some(20),
            status: None,
            q: None,
            model: None,
        }
    }
}

// ===== 模板接口 =====

pub(crate) async fn list_templates(
    State(state): State<AdminState>,
    Query(query): Query<TemplatesQuery>,
) -> Response {
    if let Err(r) = guard(&state, false) {
        return *r;
    }
    let store = match svc(&state) {
        Ok(s) => &s.store,
        Err(r) => return *r,
    };
    let q = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);
    let templates: Vec<PromptTemplate> = run_blocking_io(|| store.list_templates())
        .into_iter()
        .filter(|t| {
            let Some(needle) = &q else { return true };
            t.name.to_lowercase().contains(needle)
                || t.prompt.to_lowercase().contains(needle)
                || t.tags
                    .iter()
                    .any(|tag| tag.to_lowercase().contains(needle.as_str()))
        })
        .collect();
    Json(json!({ "templates": templates })).into_response()
}

pub(crate) async fn create_template(
    State(state): State<AdminState>,
    Json(req): Json<TemplateUpsert>,
) -> Response {
    if let Err(r) = guard(&state, false) {
        return *r;
    }
    let service = match svc(&state) {
        Ok(s) => s,
        Err(r) => return *r,
    };
    match run_blocking_io(|| service.create_template(&req)) {
        Ok(template) => Json(json!({ "template": template })).into_response(),
        Err(e) => map_service_err(e),
    }
}

pub(crate) async fn update_template(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
    Json(req): Json<TemplateUpsert>,
) -> Response {
    if let Err(r) = guard(&state, false) {
        return *r;
    }
    let service = match svc(&state) {
        Ok(s) => s,
        Err(r) => return *r,
    };
    match run_blocking_io(|| service.update_template(id, &req)) {
        Ok(Some(template)) => Json(json!({ "template": template })).into_response(),
        Ok(None) => error_response(StatusCode::NOT_FOUND, "模板不存在"),
        Err(e) => map_service_err(e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FavoriteUpdate {
    favorite: bool,
}

pub(crate) async fn set_favorite(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
    Json(req): Json<FavoriteUpdate>,
) -> Response {
    if let Err(r) = guard(&state, false) {
        return *r;
    }
    let store = match svc(&state) {
        Ok(s) => &s.store,
        Err(r) => return *r,
    };
    match run_blocking_io(|| store.set_favorite(id, req.favorite)) {
        Ok(Some(template)) => Json(json!({ "template": template })).into_response(),
        Ok(None) => error_response(StatusCode::NOT_FOUND, "模板不存在"),
        Err(e) => map_store_err(e),
    }
}

pub(crate) async fn delete_template(
    State(state): State<AdminState>,
    Path(id): Path<u64>,
) -> Response {
    if let Err(r) = guard(&state, false) {
        return *r;
    }
    let store = match svc(&state) {
        Ok(s) => &s.store,
        Err(r) => return *r,
    };
    match run_blocking_io(|| store.delete_template(id)) {
        Ok(true) => Json(SuccessResponse::new("已删除")).into_response(),
        Ok(false) => error_response(StatusCode::NOT_FOUND, "模板不存在"),
        Err(e) => map_store_err(e),
    }
}

// ===== 任务接口 =====

pub(crate) async fn create_job(
    State(state): State<AdminState>,
    Json(req): Json<CreateJobRequest>,
) -> Response {
    if let Err(r) = guard(&state, true) {
        return *r;
    }
    let service = match svc(&state) {
        Ok(s) => s,
        Err(r) => return *r,
    };
    match run_blocking_io(|| service.submit(req)) {
        Ok(job) => Json(json!({ "job": job })).into_response(),
        Err(e) => map_service_err(e),
    }
}

pub(crate) async fn list_jobs(
    State(state): State<AdminState>,
    Query(query): Query<JobsQuery>,
) -> Response {
    if let Err(r) = guard(&state, false) {
        return *r;
    }
    let store = match svc(&state) {
        Ok(s) => &s.store,
        Err(r) => return *r,
    };
    let page = query.page.unwrap_or(1).max(1);
    let page_size = query.page_size.unwrap_or(20).clamp(1, 100);
    let (jobs, total) = run_blocking_io(|| {
        store.list_jobs(
            query.status.as_deref(),
            query.q.as_deref(),
            query.model.as_deref(),
            page,
            page_size,
        )
    });
    Json(json!({
        "jobs": jobs,
        "total": total,
        "page": page,
        "pageSize": page_size,
    }))
    .into_response()
}

pub(crate) async fn get_job(State(state): State<AdminState>, Path(id): Path<u64>) -> Response {
    if let Err(r) = guard(&state, false) {
        return *r;
    }
    let store = match svc(&state) {
        Ok(s) => &s.store,
        Err(r) => return *r,
    };
    match run_blocking_io(|| store.get_job(id)) {
        Some(job) => Json(json!({ "job": job })).into_response(),
        None => error_response(StatusCode::NOT_FOUND, "任务不存在"),
    }
}

pub(crate) async fn delete_job(State(state): State<AdminState>, Path(id): Path<u64>) -> Response {
    if let Err(r) = guard(&state, false) {
        return *r;
    }
    let store = match svc(&state) {
        Ok(s) => &s.store,
        Err(r) => return *r,
    };
    match run_blocking_io(|| store.delete_job(id)) {
        Ok(true) => Json(SuccessResponse::new("已删除")).into_response(),
        Ok(false) => error_response(StatusCode::NOT_FOUND, "任务不存在"),
        Err(e) => map_store_err(e),
    }
}

// ===== 图片资产文件接口 =====

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct FileQuery {
    pub download: Option<String>,
}

fn asset_read_error(error: std::io::Error) -> Response {
    if error.kind() == std::io::ErrorKind::NotFound {
        return error_response(StatusCode::NOT_FOUND, "图片文件已不存在");
    }
    tracing::error!("[image-studio] 读取图片文件失败: {error}");
    error_response(StatusCode::INTERNAL_SERVER_ERROR, "读取图片文件失败")
}

pub(crate) async fn get_asset_file(
    State(state): State<AdminState>,
    Path(asset_id): Path<String>,
    Query(query): Query<FileQuery>,
) -> Response {
    if let Err(r) = guard(&state, false) {
        return *r;
    }
    let store = match svc(&state) {
        Ok(s) => &s.store,
        Err(r) => return *r,
    };
    let Some((asset, path)) = run_blocking_io(|| store.get_asset(&asset_id)) else {
        return error_response(StatusCode::NOT_FOUND, "图片不存在");
    };
    let bytes = match run_blocking_io(|| store.read_asset(&path)) {
        Ok(b) => b,
        Err(error) => return asset_read_error(error),
    };

    let disposition_kind = if query.download.as_deref() == Some("1") {
        "attachment"
    } else {
        "inline"
    };
    let safe_ext = match asset.mime_type.as_str() {
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "png",
    };
    let filename = format!(
        "image-studio-{}-{}.{safe_ext}",
        asset.job_id,
        &asset.id[..8]
    );

    let mut resp = (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_str(&asset.mime_type)
                    .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-store"),
            ),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
        ],
        bytes,
    )
        .into_response();
    if let Ok(val) = HeaderValue::from_str(&format!("{disposition_kind}; filename=\"{filename}\""))
    {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, val);
    }
    resp
}

pub(crate) async fn delete_asset(
    State(state): State<AdminState>,
    Path(asset_id): Path<String>,
) -> Response {
    if let Err(r) = guard(&state, false) {
        return *r;
    }
    let store = match svc(&state) {
        Ok(s) => &s.store,
        Err(r) => return *r,
    };
    match run_blocking_io(|| store.delete_asset(&asset_id)) {
        Ok(true) => Json(SuccessResponse::new("已删除")).into_response(),
        Ok(false) => error_response(StatusCode::NOT_FOUND, "图片不存在"),
        Err(e) => map_store_err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    use parking_lot::RwLock;

    use crate::admin::AdminService;
    use crate::kiro::token_manager::MultiTokenManager;

    fn make_state(psw: &str, dir: &std::path::Path) -> (AdminState, Arc<ImageStudioService>) {
        let manager = Arc::new(
            MultiTokenManager::new(
                crate::model::config::Config::default(),
                vec![],
                None,
                None,
                false,
            )
            .unwrap(),
        );
        let state = AdminState::new(
            Arc::new(RwLock::new(psw.to_string())),
            AdminService::new(manager),
        );
        // 使用一个指向 127.0.0.1 不可达端口的 CodexService，仅用于测试门控与同步 handler（不发起上游请求）
        let mut codex = crate::codex::CodexService::build(
            dir.join("accounts.json"),
            None,
            crate::model::config::TlsBackend::Rustls,
        )
        .unwrap();
        codex.set_responses_url_for_test("http://127.0.0.1:1/responses".to_string());
        let codex = Arc::new(codex);
        let studio =
            ImageStudioService::with_limits(dir.join("studio"), codex, Duration::from_secs(10), 1)
                .unwrap();
        (state.with_image_studio(studio.clone()), studio)
    }

    #[test]
    fn guard_decision_truth_table() {
        // codexEnabled 关闭永远 403，无论存储/脱敏参数如何
        for &store_ready in &[false, true] {
            for &redact in &[false, true] {
                for &is_gen in &[false, true] {
                    let err = guard_decision(false, store_ready, redact, is_gen).unwrap_err();
                    assert_eq!(err.0, StatusCode::FORBIDDEN);
                }
            }
        }
        // 开启 Codex 但存储未就绪 → 503（查询和生成都 503）
        assert_eq!(
            guard_decision(true, false, false, false).unwrap_err().0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            guard_decision(true, false, false, true).unwrap_err().0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        // 开启 Codex + 存储就绪 + 脱敏开启：仅创建生成被拒 503，查询/删除/模板 CRUD 允许
        assert_eq!(
            guard_decision(true, true, true, true).unwrap_err().0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert!(guard_decision(true, true, true, false).is_ok());
        // 正常情况全部允许
        assert!(guard_decision(true, true, false, true).is_ok());
    }

    #[tokio::test]
    async fn queue_full_is_not_a_password_lock() {
        let response = map_service_err(StudioServiceError::QueueFull("队列已满"));
        assert_eq!(response.status(), 429);
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(data["error"]["type"], "image_queue_full");
    }

    #[test]
    fn missing_asset_and_unreadable_asset_are_distinct() {
        use std::io::ErrorKind;
        assert_eq!(asset_read_error(ErrorKind::NotFound.into()).status(), 404);
        assert_eq!(
            asset_read_error(ErrorKind::PermissionDenied.into()).status(),
            500
        );
    }

    fn run_in_child(name: &str) -> bool {
        const MARKER: &str = "IMAGE_STUDIO_GATE_TEST_CHILD";
        if std::env::var(MARKER).as_deref() == Ok(name) {
            return false;
        }
        let test = format!("image_studio::handler::tests::{name}");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &test, "--test-threads=1"])
            .env(MARKER, name)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        true
    }

    #[tokio::test]
    async fn direct_handler_calls_cover_crud_and_errors() {
        if run_in_child("direct_handler_calls_cover_crud_and_errors") {
            return;
        }
        let tmp = std::env::temp_dir().join(format!("studio-handler-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let (state, studio) = make_state("test-pw", &tmp);

        crate::codex::set_enabled(true);

        // 模板 CRUD
        let res = create_template(
            State(state.clone()),
            Json(TemplateUpsert {
                prompt: "画一只猫".into(),
                ..Default::default()
            }),
        )
        .await;
        assert_eq!(res.status(), StatusCode::OK);
        let body = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let tid = v["template"]["id"].as_u64().unwrap();

        let res = update_template(
            State(state.clone()),
            Path(tid),
            Json(TemplateUpsert {
                prompt: "画两只猫".into(),
                favorite: Some(true),
                ..Default::default()
            }),
        )
        .await;
        assert_eq!(res.status(), StatusCode::OK);

        let res = list_templates(State(state.clone()), Query(TemplatesQuery::default())).await;
        assert_eq!(res.status(), StatusCode::OK);

        // 空 prompt 返回 400
        let res = create_template(
            State(state.clone()),
            Json(TemplateUpsert {
                prompt: "  ".into(),
                ..Default::default()
            }),
        )
        .await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);

        // 更新不存在模板 404
        let res = update_template(
            State(state.clone()),
            Path(99999),
            Json(TemplateUpsert {
                prompt: "x".into(),
                ..Default::default()
            }),
        )
        .await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND);

        // 创建一个 queued 任务（不会立刻失败因为上游端口 1 拒连，但状态流转由后台 spawn 负责；直接手动造 queued job 测 409）
        let queued = studio
            .store
            .create_job_if_below_limit(
                20,
                crate::image_studio::model::ImageJob::new_queued(
                    crate::image_studio::model::JobParams {
                        prompt: "占位".into(),
                        model: "gpt-image-2".into(),
                        size: "auto".into(),
                        quality: "auto".into(),
                        output_format: "png".into(),
                        background: "auto".into(),
                        style: String::new(),
                    },
                    "generate",
                    0,
                    None,
                ),
            )
            .unwrap();
        let res = delete_job(State(state.clone()), Path(queued.id)).await;
        assert_eq!(res.status(), StatusCode::CONFLICT);

        // 列表与筛选查询
        let res = list_jobs(
            State(state.clone()),
            Query(JobsQuery {
                page: Some(1),
                page_size: Some(20),
                status: Some("queued".into()),
                q: None,
                model: None,
            }),
        )
        .await;
        assert_eq!(res.status(), StatusCode::OK);

        // 资产文件 404 与路径穿越拒绝
        let res = get_asset_file(
            State(state.clone()),
            Path("..%2F..%2Fetc%2Fpasswd".to_string()),
            Query(FileQuery::default()),
        )
        .await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND);

        // 删除模板
        let res = delete_template(State(state.clone()), Path(tid)).await;
        assert_eq!(res.status(), StatusCode::OK);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn favorite_updates_only_the_latest_template() {
        if run_in_child("favorite_updates_only_the_latest_template") {
            return;
        }
        let tmp = std::env::temp_dir().join(format!("studio-fav-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let (state, studio) = make_state("test-pw", &tmp);
        let mut input = TemplateUpsert {
            prompt: "旧正文".into(),
            ..Default::default()
        };
        let id = studio.create_template(&input).unwrap().id;
        input.prompt = "最新正文".into();
        studio.update_template(id, &input).unwrap();
        studio.store.increment_template_usage(id);
        let app = crate::admin::create_admin_router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let url = format!("http://{addr}/image-studio/templates/{id}/favorite");
        let client = reqwest::Client::new();
        let put = || client.put(&url).json(&json!({"favorite": true}));
        crate::codex::set_enabled(true);
        assert_eq!(put().send().await.unwrap().status(), 401);
        let response = put().header("x-api-key", "test-pw").send().await.unwrap();
        assert_eq!(response.status(), 200);
        let saved = studio.store.get_template(id).unwrap();
        assert!(saved.favorite);
        assert_eq!(saved.prompt, "最新正文");
        assert_eq!(saved.usage_count, 1);
        server.abort();
        std::fs::remove_dir_all(tmp).unwrap();
    }

    #[tokio::test]
    async fn gate_precedes_invalid_job_parameters() {
        if run_in_child("gate_precedes_invalid_job_parameters") {
            return;
        }
        let tmp = std::env::temp_dir().join(format!("studio-gate-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let (state, _) = make_state("test-pw", &tmp);
        let app = crate::admin::create_admin_router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/image-studio/jobs",
            listener.local_addr().unwrap()
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = reqwest::Client::new();
        let invalid = || {
            client
                .post(&url)
                .header("content-type", "application/json")
                .body("{")
        };
        crate::codex::set_enabled(false);
        assert_eq!(invalid().send().await.unwrap().status(), 401);
        let post = || invalid().header("x-api-key", "test-pw").send();
        assert_eq!(post().await.unwrap().status(), 403);
        let query = client
            .get(format!("{url}?page=bad"))
            .header("x-api-key", "test-pw")
            .send()
            .await
            .unwrap();
        assert_eq!(query.status(), 403);
        crate::codex::set_enabled(true);
        crate::redact::set_redact_secrets(true);
        assert_eq!(post().await.unwrap().status(), 503);
        crate::redact::set_redact_secrets(false);
        assert_eq!(post().await.unwrap().status(), 400);
        server.abort();
        std::fs::remove_dir_all(tmp).unwrap();
    }

    #[tokio::test]
    async fn http_router_enforces_auth_body_limit_and_gate_priority() {
        if run_in_child("http_router_enforces_auth_body_limit_and_gate_priority") {
            return;
        }
        let tmp = std::env::temp_dir().join(format!("studio-http-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let (mut state, _) = make_state("test-pw", &tmp);
        state = state.with_config_path(tmp.join("config.json"));

        crate::codex::set_enabled(false);

        let app = axum::Router::new().nest("/api/admin", crate::admin::create_admin_router(state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_handle = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let client = reqwest::Client::new();
        let url = format!("http://{addr}/api/admin/image-studio/templates");

        // 1) 无鉴权 → 401（即使 codexEnabled 关闭，中间件先拦截）
        let r = client.get(&url).send().await.unwrap();
        assert_eq!(r.status(), 401);

        // 2) 带鉴权但 codexEnabled=false → 403
        let r = client
            .get(&url)
            .header("x-api-key", "test-pw")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 403);
        let body: serde_json::Value = r.json().await.unwrap();
        assert!(
            body["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("Codex")
        );

        // 3) 开启 codex 后发 >3MB body 不被 2MB 默认限制拦截（返回非 413）
        use base64::Engine as _;
        crate::codex::set_enabled(true);
        let mut raw_png = vec![0x89u8, b'P', b'N', b'G'];
        raw_png.resize(3 * 1024 * 1024, 0u8);
        let big_ref = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&raw_png)
        );
        let r = client
            .post(format!("http://{addr}/api/admin/image-studio/jobs"))
            .header("x-api-key", "test-pw")
            .json(&json!({ "prompt": "大图", "inputImages": [big_ref] }))
            .send()
            .await
            .unwrap();
        assert_ne!(
            r.status(),
            413,
            "路由级 48MB body limit 未生效：{}",
            r.status()
        );
        assert_eq!(
            r.status(),
            200,
            ">3MB 合法 PNG 参考图应成功创建任务：{}",
            r.text().await.unwrap_or_default()
        );

        server_handle.abort();
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
