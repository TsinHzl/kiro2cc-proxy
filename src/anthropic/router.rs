// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Anthropic 路由装配：创建 /v1 与 /cc/v1 路由，串联中间件（认证、CORS）与 handlers。

use axum::{
    Router,
    extract::DefaultBodyLimit,
    middleware,
    routing::{get, post},
};
use tower_http::trace::TraceLayer;

use crate::kiro::provider::KiroProvider;
use crate::openai::{post_chat_completions, post_responses};

use super::{
    handlers::{count_tokens, get_model, get_models, ping, post_messages, post_messages_cc},
    middleware::{AppState, auth_middleware, cors_layer},
};

/// 请求体最大大小限制 (200MB)
const MAX_BODY_SIZE: usize = 200 * 1024 * 1024;

/// 创建 Anthropic API 路由
///
/// # 端点
/// - `GET /v1/models` - 获取可用模型列表
/// - `POST /v1/messages` - 创建消息（对话）
/// - `POST /v1/messages/count_tokens` - 计算 token 数量
///
/// # 认证
/// 所有 `/v1` 路径需要 API Key 认证，支持：
/// - `x-api-key` header
/// - `Authorization: Bearer <token>` header
///
/// # 参数
/// - `api_key`: API 密钥，用于验证客户端请求
/// - `kiro_provider`: 可选的 KiroProvider，用于调用上游 API
///
/// 创建带有预构建 AppState 的 Anthropic API 路由
pub fn create_router_with_provider_and_state(
    mut state: AppState,
    kiro_provider: Option<std::sync::Arc<KiroProvider>>,
    profile_arn: Option<String>,
) -> Router {
    if let Some(provider) = kiro_provider {
        state = state.with_kiro_provider_arc(provider);
    }
    if let Some(arn) = profile_arn {
        state = state.with_profile_arn(arn);
    }
    build_router(state)
}

fn build_router(state: AppState) -> Router {
    // 不需要认证的公开路由
    let public_routes = Router::new()
        .route("/v1/ping", get(ping))
        // 客户端 / 反代常用 HEAD / 探活根路径；axum 的 get() 自动接受 HEAD
        .route("/", get(ping))
        // Claude Code 启动时会探测 HEAD /api/hello 判断服务可达性，未注册会产生 404 日志
        .route("/api/hello", get(ping));

    // 需要认证的 /v1 路由
    let v1_routes = Router::new()
        .route("/models", get(get_models))
        .route("/models/{model_id}", get(get_model))
        .route("/messages", post(post_messages))
        .route("/messages/count_tokens", post(count_tokens))
        // OpenAI 兼容端点：翻译后复用 post_messages 的完整下游链路
        .route("/chat/completions", post(post_chat_completions))
        .route("/responses", post(post_responses))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ));

    // 需要认证的 /cc/v1 路由（Claude Code 兼容端点）
    // 与 /v1 的区别：流式响应会等待 contextUsageEvent 后再发送 message_start
    let cc_v1_routes = Router::new()
        .route("/messages", post(post_messages_cc))
        .route("/messages/count_tokens", post(count_tokens))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ));

    Router::new()
        .merge(public_routes)
        .nest("/v1", v1_routes)
        .nest("/cc/v1", cc_v1_routes)
        .layer(cors_layer())
        .layer(DefaultBodyLimit::max(MAX_BODY_SIZE))
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(|request: &axum::http::Request<_>| {
                    tracing::info_span!(
                        "http_request",
                        method = %request.method(),
                        uri = %request.uri(),
                        user_agent = request.headers()
                            .get("user-agent")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("-"),
                    )
                })
                .on_request(|request: &axum::http::Request<_>, _span: &tracing::Span| {
                    // request 行整体降为 debug：公网扫描器（GET /、/.env 等）持续
                    // 探测未注册路径，INFO 级别会刷屏；正常业务请求的信息由下方
                    // INFO 级别的 response 行承载
                    tracing::debug!(
                        method = %request.method(),
                        uri = %request.uri(),
                        "request"
                    );
                })
                .on_response(
                    |response: &axum::http::Response<_>,
                     latency: std::time::Duration,
                     _span: &tracing::Span| {
                        let status = response.status();
                        // 404 来自未注册路由：公网扫描器（GET /、/.env 等）持续探测，
                        // 降为 debug 避免刷屏（request 行同步降级，见 on_request 注释）；
                        // 其余状态码保持 INFO
                        if status == axum::http::StatusCode::NOT_FOUND {
                            tracing::debug!(
                                status = %status,
                                latency_ms = latency.as_millis(),
                                "response"
                            );
                        } else {
                            tracing::info!(
                                status = %status,
                                latency_ms = latency.as_millis(),
                                "response"
                            );
                        }
                    },
                ),
        )
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anthropic::middleware::AppState;

    #[tokio::test]
    async fn test_root_head_probe_returns_ok() {
        // 客户端 / 反代常用 HEAD / 探活：axum 的 get() 自动接受 HEAD
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = build_router(AppState::new());
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let resp = reqwest::Client::new()
            .head(format!("http://{}/", addr))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
    }
}
