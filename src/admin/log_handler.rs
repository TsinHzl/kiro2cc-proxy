// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 日志查看 API Handler — SSE 流 + 下载接口

use std::collections::HashMap;
use std::convert::Infallible;
use std::time::Duration;

use axum::{
    Extension,
    extract::{ConnectInfo, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use futures::stream::{self, StreamExt};
use tokio::sync::broadcast::error::RecvError;

use super::middleware::{AdminState, auth_rejection, authenticate_admin};
use crate::common::auth;

/// 日志页首屏（快照 / SSE history）默认只取最新这么多条。
/// ring buffer 容量更大（用于完整下载），首屏不必全量传输。
const VIEW_DEFAULT_LIMIT: usize = 2000;

/// 解析 `limit` 查询参数：缺省或非法值取 `VIEW_DEFAULT_LIMIT`；超过缓冲区现有条数时自然返回全部
fn parse_limit(params: &HashMap<String, String>) -> usize {
    params
        .get("limit")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(VIEW_DEFAULT_LIMIT)
}

/// GET /api/admin/logs/stream?api_key=<key>
///
/// EventSource 不支持自定义 Header，因此通过 Query Param 认证。
/// 连接后先发送 history 事件（最新 `limit` 条，默认 2000），随后持续推送 log 事件。
///
/// # 安全说明
/// API Key 以 Query Param 形式传输，会出现在 access log 中。
/// 生产环境部署时必须在 HTTPS 反向代理后方使用本端点。
pub async fn stream_logs(
    State(state): State<AdminState>,
    connect: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    if let Some(resp) = check_api_key(&state, &headers, &params, connect_addr(connect.as_ref())) {
        return resp;
    }

    let Some(log_capture) = &state.log_capture else {
        return (StatusCode::SERVICE_UNAVAILABLE, "Log capture not enabled").into_response();
    };
    let log_capture = log_capture.clone();

    // 先订阅，再取快照，避免遗漏订阅后、快照前的新事件
    let rx = log_capture.subscribe();
    let limit = parse_limit(&params);
    let history_json = match crate::common::blocking_query("logs/stream", move || {
        let history = log_capture.snapshot_tail(limit);
        serde_json::to_string(&history).unwrap_or_else(|_| "[]".to_string())
    })
    .await
    {
        Ok(value) => value,
        Err(status) => return status.into_response(),
    };

    let history_stream = stream::once(async move {
        Ok::<Event, Infallible>(Event::default().event("history").data(history_json))
    });

    let live_stream = stream::unfold(rx, |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(entry) => {
                    let Ok(json) = serde_json::to_string(&entry) else {
                        continue;
                    };
                    return Some((Ok(Event::default().event("log").data(json)), rx));
                }
                Err(RecvError::Lagged(n)) => {
                    // 只通知当前订阅者，避免通知再次进入日志广播。
                    return Some((Ok(Event::default().event("lagged").data(n.to_string())), rx));
                }
                Err(RecvError::Closed) => return None,
            }
        }
    });

    let stop = async move {
        if let Some(mut rx) = state.shutdown {
            let _ = rx.wait_for(|stopping| *stopping).await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    let mut response = Sse::new(history_stream.chain(live_stream).take_until(stop))
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("ping"),
        )
        .into_response();

    // 禁止反向代理（Nginx/Caddy/Cloudflare）缓冲 SSE 响应体
    let headers = response.headers_mut();
    headers.insert("X-Accel-Buffering", "no".parse().unwrap());
    headers.insert("X-Content-Type-Options", "nosniff".parse().unwrap());

    response
}

/// GET /api/admin/logs/snapshot?api_key=<key>
///
/// 返回 ring buffer 中最新 `limit` 条日志的 JSON 数组（与 SSE history 事件格式一致）。
/// `limit` 缺省为 2000；日志页「下载」传大值（如 100000）取回完整缓冲区。
/// 前端在 SSE 连接建立后立即调用此接口获取初始数据，规避代理对 SSE body 的缓冲。
///
/// 除 `api_key` 查询参数外，也接受 `x-api-key` / `Authorization: Bearer` 头，
/// 使下载这类一次性请求不必把密钥放进 URL。
pub async fn snapshot_logs(
    State(state): State<AdminState>,
    connect: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    if let Some(resp) = check_api_key(&state, &headers, &params, connect_addr(connect.as_ref())) {
        return resp;
    }

    let Some(log_capture) = state.log_capture.clone() else {
        return (StatusCode::SERVICE_UNAVAILABLE, "Log capture not enabled").into_response();
    };

    let limit = parse_limit(&params);
    let json = match crate::common::blocking_query("logs/snapshot", move || {
        let snapshot = log_capture.snapshot_tail(limit);
        serde_json::to_string(&snapshot).unwrap_or_else(|_| "[]".to_string())
    })
    .await
    {
        Ok(value) => value,
        Err(status) => return status.into_response(),
    };

    let mut resp_headers = axum::http::HeaderMap::new();
    resp_headers.insert(
        header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json; charset=utf-8"),
    );
    resp_headers.insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    resp_headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        axum::http::HeaderValue::from_static("nosniff"),
    );
    (resp_headers, json).into_response()
}

/// GET /api/admin/logs/download
///
/// 返回当前 ring buffer 内全部日志（不支持 `limit` / 过滤），以 .txt 文件形式下载。
/// Web UI 的「下载」已改走 `/logs/snapshot` 并在前端按筛选条件组装，本端点保留给脚本 / curl。
///
/// # 安全说明
/// 认证同其他日志端点：`api_key` 查询参数，或 `x-api-key` / `Authorization: Bearer` 头。
/// 用查询参数时密钥会出现在反代 access log 中，必须在 HTTPS 后方使用；脚本优先用头。
pub async fn download_logs(
    State(state): State<AdminState>,
    connect: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    if let Some(resp) = check_api_key(&state, &headers, &params, connect_addr(connect.as_ref())) {
        return resp;
    }

    let Some(log_capture) = state.log_capture.clone() else {
        return (StatusCode::SERVICE_UNAVAILABLE, "Log capture not enabled").into_response();
    };

    let content = match crate::common::blocking_query("logs/download", move || {
        use std::fmt::Write as _;
        let snapshot = log_capture.snapshot();
        let mut content = String::with_capacity(snapshot.len() * 120);
        for entry in &snapshot {
            let _ = writeln!(
                content,
                "{} [{}] {} {}",
                entry.timestamp, entry.level, entry.target, entry.message
            );
        }
        content
    })
    .await
    {
        Ok(value) => value,
        Err(status) => return status.into_response(),
    };

    let timestamp = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();
    let disposition = format!(
        "attachment; filename=\"kiro2cc-proxy-logs-{}.txt\"",
        timestamp
    );

    let mut resp_headers = axum::http::HeaderMap::new();
    resp_headers.insert(
        header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    resp_headers.insert(
        header::CONTENT_DISPOSITION,
        axum::http::HeaderValue::from_str(&disposition)
            .unwrap_or_else(|_| axum::http::HeaderValue::from_static("attachment")),
    );
    resp_headers.insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    resp_headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        axum::http::HeaderValue::from_static("nosniff"),
    );

    (resp_headers, content).into_response()
}

/// 认证：`api_key` 查询参数（EventSource 只能用它），或 `x-api-key` / `Bearer` 头（fetch 可用）。
/// 与管理中间件共用同一把按来源 IP 的失败限流；失败返回 401，锁定返回 429 + Retry-After，
/// 通过时返回 None。
fn check_api_key(
    state: &AdminState,
    headers: &HeaderMap,
    params: &HashMap<String, String>,
    addr: Option<&std::net::SocketAddr>,
) -> Option<Response> {
    let candidate = auth::extract_api_key_from_headers(headers)
        .or_else(|| params.get("api_key").map(|s| s.as_str()));
    let outcome = authenticate_admin(state, headers, addr, candidate);
    auth_rejection(outcome)
}

fn connect_addr(
    connect: Option<&Extension<ConnectInfo<std::net::SocketAddr>>>,
) -> Option<&std::net::SocketAddr> {
    connect.map(|Extension(ConnectInfo(addr))| addr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        admin::AdminService, kiro::token_manager::MultiTokenManager, log_capture::LogCapture,
        model::config::Config,
    };
    use std::sync::Arc;

    #[tokio::test]
    async fn lagged_client_receives_count_and_resumes_without_logging() {
        use tracing_subscriber::prelude::*;

        let capture = Arc::new(LogCapture::new(512));
        let manager = MultiTokenManager::new(Config::default(), vec![], None, None, false).unwrap();
        let state = AdminState::new(
            Arc::new(parking_lot::RwLock::new("test".into())),
            AdminService::new(Arc::new(manager)),
        )
        .with_log_capture(capture.clone());
        let params = HashMap::from([("api_key".into(), "test".into())]);
        let response = stream_logs(State(state), None, HeaderMap::new(), Query(params)).await;
        let mut body = response.into_body().into_data_stream();
        body.next().await.unwrap().unwrap(); // history
        let subscriber = tracing_subscriber::registry().with(capture.as_layer());
        let _subscriber = tracing::subscriber::set_default(subscriber);
        for index in 0..260 {
            tracing::info!(index, "burst");
        }
        let notice = body.next().await.unwrap().unwrap();
        assert_eq!(
            std::str::from_utf8(&notice).unwrap(),
            "event: lagged\ndata: 4\n\n"
        );
        assert_eq!(capture.snapshot().len(), 260);

        for _ in 0..256 {
            let frame = body.next().await.unwrap().unwrap();
            assert!(
                std::str::from_utf8(&frame)
                    .unwrap()
                    .starts_with("event: log\n")
            );
        }
        tracing::info!("after burst");
        let frame = body.next().await.unwrap().unwrap();
        assert!(std::str::from_utf8(&frame).unwrap().contains("after burst"));
        assert_eq!(capture.snapshot().len(), 261);
    }

    #[tokio::test]
    async fn open_log_stream_finishes_on_shutdown() {
        let manager = MultiTokenManager::new(Config::default(), vec![], None, None, false).unwrap();
        let (stop, rx) = tokio::sync::watch::channel(false);
        let state = AdminState::new(
            Arc::new(parking_lot::RwLock::new("test".into())),
            AdminService::new(Arc::new(manager)),
        )
        .with_log_capture(Arc::new(LogCapture::new(1)))
        .with_shutdown(rx);
        let params = HashMap::from([("api_key".into(), "test".into())]);
        let response =
            stream_logs(State(state.clone()), None, HeaderMap::new(), Query(params)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let mut body = response.into_body().into_data_stream();
        let history = body.next().await.unwrap().unwrap();
        assert!(std::str::from_utf8(&history).unwrap().contains("history"));
        stop.send(true).unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(1), body.next())
                .await
                .unwrap()
                .is_none()
        );
    }
}
