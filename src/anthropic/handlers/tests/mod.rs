// Copyright (c) 2026 Harllan He. Licensed under MIT.
// Handler 测试（自原 handlers/tests.rs 单文件拆分，纯代码搬移）
mod bridge;
mod error;
mod final_events;
mod models;
mod websearch;

use crate::kiro::model::credentials::KiroCredentials;
use crate::kiro::token_manager::MultiTokenManager;
use crate::model::config::Config;
use chrono::Utc;

/// 构造"必然刷新失败"的测试 Provider：凭据已过期且无 refreshToken，
/// validate_refresh_token 阶段立即失败（无需真实网络请求），
/// MCP 调用与续请求 call_api_stream 均快速返回 Err
fn bridge_test_provider() -> crate::kiro::provider::KiroProvider {
    let cred = KiroCredentials {
        access_token: Some("test-invalid-token".to_string()),
        expires_at: Some((Utc::now() - chrono::Duration::hours(1)).to_rfc3339()),
        ..Default::default()
    };
    let manager = std::sync::Arc::new(
        MultiTokenManager::new(Config::default(), vec![cred], None, None, false)
            .expect("构造 MultiTokenManager 失败"),
    );
    crate::kiro::provider::KiroProvider::new(manager)
}
