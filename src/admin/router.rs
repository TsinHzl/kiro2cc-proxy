// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Admin 路由装配：create_admin_router 将凭据、API Key、模型、日志、负载均衡等端点挂载到 /api/admin。

use axum::{
    Router,
    extract::DefaultBodyLimit,
    middleware,
    routing::{delete, get, post, put},
};

use super::{
    api_keys::{
        create_api_key, delete_api_key, download_credential_usage_records,
        download_key_usage_records, download_usage_records, get_admin_models, get_all_usage,
        get_credential_7days_summary, get_credential_30days_summary, get_credential_models,
        get_credential_today_summary, get_credential_usage_records, get_credential_usage_stats,
        get_credential_usage_summary, get_daily_usage, get_daily_usage_records, get_failure_logs,
        get_key_usage, get_key_usage_range, get_key_usage_records, get_rpm, get_server_info,
        get_throttle_logs, get_usage_by_model, get_usage_ips, get_usage_models, get_usage_records,
        list_api_keys, reset_key_usage, update_api_key,
    },
    changelog::get_changelog,
    chat_session_handler::{
        clear_chat_sessions, create_chat_session, delete_chat_session, get_chat_session,
        list_chat_sessions, search_chat_sessions, update_chat_session,
    },
    dump_handler::{
        clear_dump_files_handler, download_dump_archive, download_dump_file,
        list_dump_files_handler,
    },
    handlers::{
        add_credential, delete_credential, export_credentials, get_all_credentials, get_auth_keys,
        get_cli_protocol, get_client_token_passthrough, get_credential_balance, get_debug_logs,
        get_dump_kiro_body, get_geo_batch, get_load_balancing_mode, get_redact_personal,
        get_redact_secrets, get_runtime_config, get_show_session_credits, get_suggestion_mode,
        get_thinking_as_text, get_thinking_collapse, refresh_model_counts, reset_failure_count,
        set_auth_keys, set_cli_protocol, set_client_token_passthrough, set_credential_disabled,
        set_credential_priority, set_debug_logs, set_dump_kiro_body, set_load_balancing_mode,
        set_redact_personal, set_redact_secrets, set_runtime_config, set_show_session_credits,
        set_suggestion_mode, set_thinking_as_text, set_thinking_collapse, test_connection,
        update_credential,
    },
    kiro_login::{
        finish_kiro_social_login, poll_kiro_device_login, start_kiro_device_login,
        start_kiro_social_login,
    },
    log_handler::{download_logs, snapshot_logs, stream_logs},
    middleware::{AdminState, admin_auth_middleware},
    ui_preferences_handler::{get_ui_preferences, update_ui_preferences},
};

/// 对话会话接口的请求体上限（32MB）
const CHAT_SESSION_BODY_LIMIT: usize = 32 * 1024 * 1024;

/// 创建 Admin API 路由
pub fn create_admin_router(state: AdminState) -> Router {
    // 受 header 认证中间件保护的路由
    let protected = Router::new()
        .route(
            "/credentials",
            get(get_all_credentials).post(add_credential),
        )
        .route(
            "/credentials/{id}",
            delete(delete_credential).put(update_credential),
        )
        .route("/credentials/model-counts", post(refresh_model_counts))
        .route("/credentials/export", get(export_credentials))
        .route(
            "/credentials/kiro/social/auth-url",
            post(start_kiro_social_login),
        )
        .route(
            "/credentials/kiro/social/exchange",
            post(finish_kiro_social_login),
        )
        .route(
            "/credentials/kiro/device/start",
            post(start_kiro_device_login),
        )
        .route(
            "/credentials/kiro/device/poll",
            post(poll_kiro_device_login),
        )
        .route("/credentials/{id}/disabled", post(set_credential_disabled))
        .route("/credentials/{id}/priority", post(set_credential_priority))
        .route("/credentials/{id}/reset", post(reset_failure_count))
        .route("/credentials/{id}/balance", get(get_credential_balance))
        .route("/credentials/{id}/test-connection", get(test_connection))
        .route("/credentials/{id}/models", get(get_credential_models))
        .route(
            "/credentials/{id}/usage/records",
            get(get_credential_usage_records),
        )
        .route(
            "/credentials/{id}/usage/records/download",
            get(download_credential_usage_records),
        )
        .route(
            "/credentials/{id}/usage/today",
            get(get_credential_today_summary),
        )
        .route(
            "/credentials/{id}/usage/7days",
            get(get_credential_7days_summary),
        )
        .route(
            "/credentials/{id}/usage/30days",
            get(get_credential_30days_summary),
        )
        .route(
            "/credentials/{id}/usage/summary",
            get(get_credential_usage_summary),
        )
        .route(
            "/credentials/{id}/usage/stats",
            get(get_credential_usage_stats),
        )
        .route("/credentials/{id}/throttle-logs", get(get_throttle_logs))
        .route("/credentials/{id}/failure-logs", get(get_failure_logs))
        .route(
            "/config/load-balancing",
            get(get_load_balancing_mode).put(set_load_balancing_mode),
        )
        .route("/config/auth-keys", get(get_auth_keys).put(set_auth_keys))
        .route(
            "/config/suggestion-mode",
            get(get_suggestion_mode).put(set_suggestion_mode),
        )
        .route(
            "/config/client-token-passthrough",
            get(get_client_token_passthrough).put(set_client_token_passthrough),
        )
        .route(
            "/config/thinking-as-text",
            get(get_thinking_as_text).put(set_thinking_as_text),
        )
        .route(
            "/config/thinking-collapse",
            get(get_thinking_collapse).put(set_thinking_collapse),
        )
        .route(
            "/config/show-session-credits",
            get(get_show_session_credits).put(set_show_session_credits),
        )
        .route(
            "/config/redact-secrets",
            get(get_redact_secrets).put(set_redact_secrets),
        )
        .route(
            "/config/redact-personal",
            get(get_redact_personal).put(set_redact_personal),
        )
        .route(
            "/config/cli-protocol",
            get(get_cli_protocol).put(set_cli_protocol),
        )
        .route(
            "/config/dump-kiro-body",
            get(get_dump_kiro_body).put(set_dump_kiro_body),
        )
        .route(
            "/config/debug-logs",
            get(get_debug_logs).put(set_debug_logs),
        )
        .route(
            "/config/runtime",
            get(get_runtime_config).put(set_runtime_config),
        )
        .route(
            "/config/codex-enabled",
            get(crate::codex::admin::get_enabled).put(crate::codex::admin::put_enabled),
        )
        .route("/codex/accounts", get(crate::codex::admin::list_accounts))
        .route(
            "/codex/accounts/import",
            post(crate::codex::admin::import_accounts),
        )
        .route(
            "/codex/accounts/export",
            post(crate::codex::admin::export_accounts),
        )
        .route(
            "/codex/accounts/{id}",
            delete(crate::codex::admin::delete_account),
        )
        .route(
            "/codex/accounts/{id}/disabled",
            post(crate::codex::admin::set_disabled),
        )
        .route(
            "/codex/accounts/{id}/reset",
            post(crate::codex::admin::reset_account),
        )
        .route(
            "/codex/accounts/{id}/reset-credits",
            get(crate::codex::admin::get_reset_credits).post(crate::codex::admin::reset_credits),
        )
        .route(
            "/codex/accounts/{id}/refresh",
            post(crate::codex::admin::refresh_account),
        )
        .route(
            "/codex/accounts/{id}/official-usage",
            get(crate::codex::admin::official_usage),
        )
        .route(
            "/codex/accounts/{id}/usage/stats",
            get(super::api_keys::get_codex_usage_stats),
        )
        .route(
            "/codex/accounts/{id}/usage",
            post(crate::codex::admin::refresh_usage),
        )
        .route(
            "/codex/accounts/{id}/test",
            post(crate::codex::admin::test_account),
        )
        .route(
            "/codex/accounts/{id}/models",
            get(crate::codex::admin::account_supported_models),
        )
        .route("/codex/models", get(crate::codex::admin::list_models))
        .route(
            "/codex/account-models",
            get(crate::codex::admin::account_models),
        )
        .route(
            "/codex/oauth/auth-url",
            post(crate::codex::admin::start_login),
        )
        .route(
            "/codex/oauth/exchange",
            post(crate::codex::admin::finish_login),
        )
        .route("/server-info", get(get_server_info))
        .route("/api-keys", get(list_api_keys).post(create_api_key))
        .route("/api-keys/usage", get(get_all_usage))
        .route("/api-keys/{id}", put(update_api_key).delete(delete_api_key))
        .route(
            "/api-keys/{id}/usage",
            get(get_key_usage).delete(reset_key_usage),
        )
        .route("/api-keys/{id}/usage/range", get(get_key_usage_range))
        .route("/api-keys/{id}/usage/records", get(get_key_usage_records))
        .route(
            "/api-keys/{id}/usage/records/download",
            get(download_key_usage_records),
        )
        .route("/models", get(get_admin_models))
        .route("/changelog", get(get_changelog))
        .route("/rpm", get(get_rpm))
        .route("/usage/daily", get(get_daily_usage))
        .route("/usage/daily/{date}/records", get(get_daily_usage_records))
        .route("/usage/records", get(get_usage_records))
        .route("/usage/by-model", get(get_usage_by_model))
        .route("/usage/models", get(get_usage_models))
        .route("/usage/ips", get(get_usage_ips))
        .route("/usage/records/download", get(download_usage_records))
        .route("/geo/batch", get(get_geo_batch))
        // dump 落盘文件的浏览、下载与清空（列表 / 单文件 / 全量 ZIP / 清空）
        .route(
            "/dump-kiro-body/files",
            get(list_dump_files_handler).delete(clear_dump_files_handler),
        )
        .route("/dump-kiro-body/files/{name}", get(download_dump_file))
        .route("/dump-kiro-body/archive", get(download_dump_archive))
        .route(
            "/system-prompt-presets",
            get(super::system_prompts::list).post(super::system_prompts::update),
        )
        .route(
            "/ui-preferences",
            get(get_ui_preferences).put(update_ui_preferences),
        )
        .layer(middleware::from_fn_with_state(
            state.clone(),
            admin_auth_middleware,
        ))
        .with_state(state.clone());

    // 日志路由使用内联认证：Query Param（EventSource 不支持自定义 Header）或 x-api-key / Bearer 头
    let log_routes = Router::new()
        .route("/logs/stream", get(stream_logs))
        .route("/logs/snapshot", get(snapshot_logs))
        .route("/logs/download", get(download_logs))
        .with_state(state.clone());

    // 对话会话：消息正文（含思考内容）可能较大，单独放宽请求体上限（axum 默认 2MB）
    let chat_routes = Router::new()
        .route(
            "/chat/sessions",
            get(list_chat_sessions)
                .post(create_chat_session)
                .delete(clear_chat_sessions),
        )
        // 必须声明在 /chat/sessions/{id} 之前：axum 0.8 虽能区分静态段与参数段，
        // 但把静态路径放在前面可避免阅读时误判 /search 会被当作会话 ID
        .route("/chat/sessions/search", get(search_chat_sessions))
        .route(
            "/chat/sessions/{id}",
            get(get_chat_session)
                .put(update_chat_session)
                .delete(delete_chat_session),
        )
        .layer(DefaultBodyLimit::max(CHAT_SESSION_BODY_LIMIT))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            admin_auth_middleware,
        ))
        .with_state(state.clone());

    // 生图工作台：参考图 base64 较大，单独放宽请求体上限（48MB）
    let image_studio_routes = Router::new()
        .route(
            "/image-studio/templates",
            get(crate::image_studio::handler::list_templates)
                .post(crate::image_studio::handler::create_template),
        )
        .route(
            "/image-studio/templates/{id}",
            put(crate::image_studio::handler::update_template)
                .delete(crate::image_studio::handler::delete_template),
        )
        .route(
            "/image-studio/templates/{id}/favorite",
            put(crate::image_studio::handler::set_favorite),
        )
        .route(
            "/image-studio/jobs",
            get(crate::image_studio::handler::list_jobs)
                .post(crate::image_studio::handler::create_job),
        )
        .route(
            "/image-studio/jobs/{id}",
            get(crate::image_studio::handler::get_job)
                .delete(crate::image_studio::handler::delete_job),
        )
        .route(
            "/image-studio/assets/{asset_id}/file",
            get(crate::image_studio::handler::get_asset_file),
        )
        .route(
            "/image-studio/assets/{asset_id}",
            delete(crate::image_studio::handler::delete_asset),
        )
        .layer(DefaultBodyLimit::max(
            crate::image_studio::handler::IMAGE_STUDIO_BODY_LIMIT,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::image_studio::handler::check_access,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            admin_auth_middleware,
        ))
        .with_state(state.clone());

    protected
        .merge(chat_routes)
        .merge(image_studio_routes)
        .merge(log_routes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admin::service::AdminService;
    use crate::kiro::token_manager::MultiTokenManager;
    use crate::model::config::Config;
    use parking_lot::RwLock;
    use std::sync::Arc;

    #[tokio::test]
    async fn codex_export_requires_admin_and_limits_scope() {
        use axum::{body::Body, http::Request};
        use serde_json::json;
        use tower_service::Service;
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("accounts.json");
        let rows = [1, 2].map(|id| {
            json!({
                "id": id, "email": "example.invalid", "chatgptAccountId": id.to_string(),
                "planType": "free", "accessToken": format!("sample-{id}"),
                "refreshToken": (id == 1).then_some("sample-refresh"),
                "createdAt": "2026-01-01T00:00:00Z", "disabled": id == 2
            })
        });
        std::fs::write(&path, serde_json::to_vec(&rows).unwrap()).unwrap();
        let svc = crate::codex::CodexService::new(path, None, Default::default()).unwrap();
        let manager = MultiTokenManager::new(Config::default(), vec![], None, None, false).unwrap();
        let state = AdminState::new(
            Arc::new(RwLock::new("test".into())),
            AdminService::new(Arc::new(manager)),
        )
        .with_codex(svc);
        let app = create_admin_router(state);
        let call = |auth: &str, ids: &[u64], healthy: bool, format: &str| {
            let body = json!({"ids": ids, "healthy": healthy, "format": format});
            let req = Request::post("/codex/accounts/export")
                .header("x-api-key", auth)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap();
            app.clone().call(req)
        };
        let denied = call("wrong", &[1], false, "json").await.unwrap();
        assert_eq!(denied.status(), 401);
        let empty = call("test", &[], false, "json").await.unwrap();
        assert_eq!(empty.status(), 400);
        let res = call("test", &[1, 2], true, "json").await.unwrap();
        assert_eq!(res.headers()["cache-control"], "no-store");
        let one = export_body(res).await;
        assert_eq!(one["account_id"], "1");
        assert_eq!(one["refresh_token"], "sample-refresh");
        assert!(one.get("stats").is_none());
        let both = export_body(call("test", &[1, 2], false, "json").await.unwrap()).await;
        assert_eq!(both.as_array().unwrap().len(), 2);
        let only = export_body(call("test", &[2], false, "json").await.unwrap()).await;
        assert_eq!(only["access_token"], "sample-2");
        let txt = call("test", &[1, 2], false, "txt").await.unwrap();
        assert_eq!(txt.headers()["x-export-count"], "1");
        let bytes = axum::body::to_bytes(txt.into_body(), 4096).await.unwrap();
        assert_eq!(&bytes[..], b"sample-refresh");
        std::fs::remove_dir_all(dir).unwrap();
    }

    async fn export_body(res: axum::response::Response) -> serde_json::Value {
        let bytes = axum::body::to_bytes(res.into_body(), 4096).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn system_prompts_require_admin_and_protect_bindings() {
        use axum::{body::Body, http::Request};
        use serde_json::json;
        use tower_service::Service;
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let keys = crate::model::api_key::ApiKeyManager::load(dir.join("keys.json")).unwrap();
        let key = keys
            .create("one".into(), None, None, None, None, None, None)
            .unwrap();
        let manager = MultiTokenManager::new(Config::default(), vec![], None, None, false).unwrap();
        let mut state = AdminState::new(
            Arc::new(RwLock::new("test".into())),
            AdminService::new(Arc::new(manager)),
        )
        .with_api_key_manager(Arc::new(keys));
        state.system_prompts = Some(Arc::new(
            crate::model::system_prompts::PromptStore::load(dir.join("prompts.json")).unwrap(),
        ));
        let app = create_admin_router(state);
        let call = |auth: &str, data: serde_json::Value| {
            let req = Request::builder()
                .uri("/system-prompt-presets")
                .method(if data.is_null() { "GET" } else { "POST" })
                .header("x-api-key", auth)
                .header("content-type", "application/json")
                .body(Body::from(data.to_string()))
                .unwrap();
            app.clone().call(req)
        };
        assert_eq!(call(&key.key, json!(null)).await.unwrap().status(), 401);
        let create = json!({"action":"create","name":"A","text":"test"});
        let resp = call("test", create.clone()).await.unwrap();
        assert_eq!(resp.status(), 200);
        let bytes = axum::body::to_bytes(resp.into_body(), 4096).await.unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let id = saved["presets"].as_object().unwrap().keys().next().unwrap();
        assert_eq!(call("test", create).await.unwrap().status(), 400);
        let bind = |id: &str| json!({"action":"bind","keyId":key.id,"presetId":id});
        assert_eq!(call("test", bind("unknown")).await.unwrap().status(), 404);
        assert_eq!(call("test", bind(id)).await.unwrap().status(), 200);
        let delete = json!({"action":"delete","id":id});
        assert_eq!(call("test", delete).await.unwrap().status(), 409);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 构造真实路由：导出端点漏挂、路径写错或与动态段冲突都会在构建时暴露。
    #[test]
    fn test_credentials_export_route_registered_in_real_router() {
        let manager = MultiTokenManager::new(Config::default(), vec![], None, None, false).unwrap();
        let state = AdminState::new(
            Arc::new(RwLock::new("test".to_string())),
            AdminService::new(Arc::new(manager)),
        );

        let _router = create_admin_router(state);
    }
}
