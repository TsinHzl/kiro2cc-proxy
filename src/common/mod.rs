// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 公共工具模块：认证提取（auth）、文件下载响应（download）、原子文件写入（fs）与 Kiro 请求体落盘（dump）。

pub mod auth;
pub mod download;
pub mod dump;
pub mod fs;
pub(crate) mod static_asset;

/// Run an HTTP handler's blocking query and keep task failures visible to the caller.
pub(crate) async fn blocking_query<T: Send + 'static>(
    operation: &'static str,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, axum::http::StatusCode> {
    tokio::task::spawn_blocking(work).await.map_err(|error| {
        tracing::error!(operation, %error, "后台查询任务异常");
        axum::http::StatusCode::INTERNAL_SERVER_ERROR
    })
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn failed_blocking_query_is_an_http_error() {
        let result = super::blocking_query("test", || panic!("simulated worker failure")).await;
        assert_eq!(result, Err(axum::http::StatusCode::INTERNAL_SERVER_ERROR));
    }
}
