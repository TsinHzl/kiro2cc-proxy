// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! User UI 静态资源路由：rust-embed 内嵌 user-ui dist，index 与静态文件 handler（SPA 回退）。

use crate::common::static_asset::build_asset_response;

use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Response, StatusCode, Uri, header},
    response::IntoResponse,
    routing::get,
};
use rust_embed::Embed;

/// 嵌入前端构建产物
#[derive(Embed)]
#[folder = "web-ui/user-ui/dist"]
struct Asset;

/// 创建 User UI 路由
pub fn create_user_ui_router() -> Router {
    Router::new()
        .route("/", get(index_handler))
        .route("/{*file}", get(static_handler))
}

/// 处理首页请求
async fn index_handler(headers: HeaderMap) -> impl IntoResponse {
    serve_index(&headers)
}

/// 处理静态文件请求
async fn static_handler(headers: HeaderMap, uri: Uri) -> impl IntoResponse {
    let path = uri.path().trim_start_matches('/');

    if is_unsafe_path(path) {
        return Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .body(Body::from("Invalid path"))
            .expect("Failed to build response");
    }

    if let Some(content) = Asset::get(path) {
        let mime = mime_guess::from_path(path)
            .first_or_octet_stream()
            .to_string();
        let cache_control = get_cache_control(path);
        return build_asset_response(&headers, content, &mime, cache_control);
    }

    // SPA fallback
    if !is_asset_path(path) {
        return serve_index(&headers);
    }

    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from("Not found"))
        .expect("Failed to build response")
}

fn serve_index(headers: &HeaderMap) -> Response<Body> {
    match Asset::get("index.html") {
        Some(content) => {
            build_asset_response(headers, content, "text/html; charset=utf-8", "no-cache")
        }
        None => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .body(Body::from(
                "User UI not built. Run 'npm run build' in web-ui/user-ui directory.",
            ))
            .expect("Failed to build response"),
    }
}

fn is_unsafe_path(path: &str) -> bool {
    if path.contains("..") || path.contains('\\') || path.contains('\0') {
        return true;
    }
    let lower = path.to_ascii_lowercase();
    lower.contains("%2e") || lower.contains("%5c")
}

fn get_cache_control(path: &str) -> &'static str {
    if path.ends_with(".html") {
        "no-cache"
    } else if path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=3600"
    }
}

fn is_asset_path(path: &str) -> bool {
    path.rsplit('/')
        .next()
        .map(|filename| filename.contains('.'))
        .unwrap_or(false)
}
