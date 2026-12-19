// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Admin API 模块
//!
//! 提供账号管理和监控功能的 HTTP API
//!
//! # 功能
//! - 查询所有账号状态
//! - 启用/禁用账号
//! - 修改账号优先级
//! - 重置失败计数
//! - 查询账号余额
//! - API Key 多用户管理
//!
//! # 使用
//! ```ignore
//! let admin_service = AdminService::new(token_manager.clone());
//! let admin_state = AdminState::new(admin_psw, admin_service);
//! let admin_router = create_admin_router(admin_state);
//! ```

mod api_keys;
mod auth_throttle;
mod changelog;
mod changelog_data;
mod chat_session_handler;
mod dump_handler;
mod error;
mod handlers;
mod kiro_login;
mod log_handler;
mod middleware;
mod model_pricing;
mod model_release;
mod router;
mod service;
mod system_prompts;
pub mod types;
mod ui_preferences_handler;
mod zip;

pub(crate) use handlers::persist_config_field;
pub use handlers::remove_legacy_max_rpm_key;
pub use middleware::AdminState;
pub(crate) use model_pricing::codex_model_pricing;
pub use router::create_admin_router;
pub use service::AdminService;
