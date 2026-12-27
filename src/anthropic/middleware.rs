// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Anthropic 层中间件与共享状态：AppState 构建器（装配 provider/API key/usage/RPM/fingerprint 追踪器）、auth_middleware 认证与限流、CORS 配置。

use std::sync::Arc;

use axum::{
    body::Body,
    extract::State,
    http::{Request, StatusCode},
    middleware::Next,
    response::{IntoResponse, Json, Response},
};
use parking_lot::RwLock;

use crate::common::auth;
use crate::kiro::provider::KiroProvider;
use crate::model::api_key::{ApiKeyAuthResult, ApiKeyManager};
use crate::model::rpm::RpmTracker;
use crate::model::usage::UsageTracker;

use super::types::{ErrorResponse, Model};

/// `/v1/models` 动态列表缓存条目
///
/// `fetched_at` 用于 TTL 判断（`Instant::elapsed()`）；TTL 秒数取自 `Config::model_cache_ttl_secs`。
#[derive(Clone)]
pub struct CachedModels {
    /// 缓存的模型列表
    pub models: Vec<Model>,
    /// 缓存写入时刻
    pub fetched_at: std::time::Instant,
}

/// 已认证的 API Key 上下文（注入到 request extensions）
#[derive(Clone, Debug)]
pub struct ApiKeyContext {
    /// API Key ID
    pub id: u32,
    /// 绑定的账号 ID 列表，None 表示不限制
    pub bound_credential_ids: Option<Vec<u64>>,
    /// 仅非空的 Codex 绑定允许访问 Codex。
    pub bound_codex_ids: Option<Vec<u64>>,
}

impl ApiKeyContext {
    /// 只绑定了 Codex 账号（未绑定任何 Kiro 账号）：这类 Key 不得使用 Kiro 账号池
    pub fn codex_only(&self) -> bool {
        self.bound_codex_ids.as_ref().is_some_and(|v| !v.is_empty())
            && self
                .bound_credential_ids
                .as_ref()
                .is_none_or(|v| v.is_empty())
    }
}

/// Codex 专用 Key 请求 Kiro 链路时的拒绝响应
pub fn codex_only_key_rejection() -> Response {
    let error = ErrorResponse::new(
        "permission_error",
        "This API key is bound to Codex accounts only and cannot use Kiro models",
    );
    (StatusCode::FORBIDDEN, Json(error)).into_response()
}

/// 应用共享状态
#[derive(Clone)]
pub struct AppState {
    /// Kiro Provider（可选，用于实际 API 调用）
    pub kiro_provider: Option<Arc<KiroProvider>>,
    /// Profile ARN（可选，用于请求）
    pub profile_arn: Option<String>,
    /// API Key 管理器（可选，启用多用户 API Key）
    pub api_key_manager: Option<Arc<ApiKeyManager>>,
    pub system_prompts: Option<Arc<crate::model::system_prompts::PromptStore>>,
    /// 用量追踪器（可选，启用用量追踪）
    pub usage_tracker: Option<Arc<UsageTracker>>,
    /// RPM 追踪器（可选，启用 RPM 实时监控）
    pub rpm_tracker: Option<Arc<RpmTracker>>,
    /// Prompt cache 指纹追踪器（替代末层兜底）
    pub fingerprint_tracker: Option<Arc<crate::cache::fingerprint::FingerprintTracker>>,
    /// 按 cache_control 断点模拟的缓存记账表（None = 未开启 promptCacheAccounting）
    pub breakpoint_cache: Option<Arc<crate::cache::breakpoint::BreakpointCache>>,
    /// `/v1/models` 动态列表缓存（TTL 见 `Config::model_cache_ttl_secs`），初始为空
    pub model_cache: Arc<RwLock<Option<CachedModels>>>,
    /// Suggestion Mode 输入建议请求放行开关（初始值来自 Config::forward_suggestion_mode）
    ///
    /// Arc<AtomicBool> 支持运行时热切换：Admin API（PUT /api/admin/config/suggestion-mode）
    /// 修改后即时生效，无需重启；请求 handler 每次读取最新值。
    pub forward_suggestion_mode: Arc<std::sync::atomic::AtomicBool>,
    /// Codex 账号池，仅供显式绑定 Codex 的 Key 使用。
    pub codex: Option<Arc<crate::codex::CodexService>>,
}

impl AppState {
    /// 创建新的应用状态
    pub fn new() -> Self {
        Self {
            kiro_provider: None,
            profile_arn: None,
            api_key_manager: None,
            system_prompts: None,
            usage_tracker: None,
            rpm_tracker: None,
            fingerprint_tracker: None,
            breakpoint_cache: None,
            model_cache: Arc::new(RwLock::new(None)),
            forward_suggestion_mode: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            codex: None,
        }
    }

    /// 设置 Codex 账号池
    pub fn with_codex(mut self, codex: Arc<crate::codex::CodexService>) -> Self {
        self.codex = Some(codex);
        self
    }

    /// 设置 KiroProvider
    ///
    /// Admin 的「测试连接」探针与 `/v1` 请求链路必须共用同一个 provider 实例，
    /// 否则并发信号量与端点级 429 桶会各记一套，探针也会绕开全局限流。
    pub fn with_kiro_provider_arc(mut self, provider: Arc<KiroProvider>) -> Self {
        self.kiro_provider = Some(provider);
        self
    }

    /// 设置 Profile ARN
    pub fn with_profile_arn(mut self, arn: impl Into<String>) -> Self {
        self.profile_arn = Some(arn.into());
        self
    }

    /// 设置 API Key 管理器
    pub fn with_api_key_manager(mut self, manager: Arc<ApiKeyManager>) -> Self {
        self.api_key_manager = Some(manager);
        self
    }

    /// 设置用量追踪器
    pub fn with_usage_tracker(mut self, tracker: Arc<UsageTracker>) -> Self {
        self.usage_tracker = Some(tracker);
        self
    }

    /// 设置 RPM 追踪器
    pub fn with_rpm_tracker(mut self, tracker: Arc<RpmTracker>) -> Self {
        self.rpm_tracker = Some(tracker);
        self
    }

    /// 设置 Suggestion Mode 放行开关（初始值；main.rs 实际通过 `_arc` 版本注入共享实例）
    pub fn with_forward_suggestion_mode(self, forward: bool) -> Self {
        self.forward_suggestion_mode
            .store(forward, std::sync::atomic::Ordering::Relaxed);
        self
    }

    /// 替换为外部共享的开关实例（与 AdminState 共用同一 Arc，实现热切换联动）
    pub fn with_forward_suggestion_mode_arc(
        mut self,
        flag: Arc<std::sync::atomic::AtomicBool>,
    ) -> Self {
        self.forward_suggestion_mode = flag;
        self
    }

    /// 设置 Prompt cache 指纹追踪器
    pub fn with_fingerprint_tracker(
        mut self,
        tracker: Arc<crate::cache::fingerprint::FingerprintTracker>,
    ) -> Self {
        self.fingerprint_tracker = Some(tracker);
        self
    }

    /// 设置断点缓存记账表
    pub fn with_breakpoint_cache(
        mut self,
        cache: Arc<crate::cache::breakpoint::BreakpointCache>,
    ) -> Self {
        self.breakpoint_cache = Some(cache);
        self
    }
}

/// API Key 认证中间件
///
/// 认证优先级：
/// 1. 子 API Key（ApiKeyManager）→ 检查启用/过期/额度
/// 2. 不匹配 → 401
pub async fn auth_middleware(
    State(state): State<AppState>,
    mut request: Request<Body>,
    next: Next,
) -> Response {
    let Some(key) = auth::extract_api_key(&request) else {
        let error = ErrorResponse::authentication_error();
        return (StatusCode::UNAUTHORIZED, Json(error)).into_response();
    };

    // 1. 尝试子 API Key 认证
    if let Some(manager) = &state.api_key_manager {
        match manager.authenticate(&key) {
            ApiKeyAuthResult::Valid {
                id,
                name,
                spending_limit,
                limit_unit,
                bound_credential_ids,
                bound_codex_ids,
            } => {
                if crate::model::api_key::validate_bindings(
                    bound_credential_ids.as_deref(),
                    bound_codex_ids.as_deref(),
                )
                .is_err()
                {
                    let error = ErrorResponse::new(
                        "permission_error",
                        "This API key is bound to both Kiro and Codex. Ask the administrator to select one pool.",
                    );
                    return (StatusCode::FORBIDDEN, Json(error)).into_response();
                }
                // 额度检查：limit_unit = "credits" 按真实 credits 累计计量，否则按美元估算计量
                if let (Some(limit), Some(tracker)) = (spending_limit, &state.usage_tracker) {
                    let is_credits = limit_unit.eq_ignore_ascii_case("credits");
                    let used = if is_credits {
                        tracker.get_total_credits(id)
                    } else {
                        tracker.get_total_cost(id)
                    };
                    if used >= limit {
                        tracing::warn!(
                            api_key_id = id,
                            api_key_name = %name,
                            used = used,
                            spending_limit = limit,
                            limit_unit = %limit_unit,
                            "API Key 额度已用尽"
                        );
                        let message = if is_credits {
                            format!(
                                "API key spending limit exceeded. Used: {:.2} credits, Limit: {:.2} credits",
                                used, limit
                            )
                        } else {
                            format!(
                                "API key spending limit exceeded. Used: ${:.2}, Limit: ${:.2}",
                                used, limit
                            )
                        };
                        let error = ErrorResponse::new("forbidden", message);
                        return (StatusCode::FORBIDDEN, Json(error)).into_response();
                    }
                }

                tracing::debug!(api_key_id = id, api_key_name = %name, "子 API Key 认证通过");
                let preset = state.system_prompts.as_ref().and_then(|store| {
                    let ua = request
                        .headers()
                        .get(axum::http::header::USER_AGENT)?
                        .to_str()
                        .ok()?;
                    store.for_client(id, ua)
                });
                request.extensions_mut().insert(ApiKeyContext {
                    id,
                    bound_credential_ids,
                    bound_codex_ids,
                });
                if let Some(text) = preset {
                    return crate::model::system_prompts::ACTIVE
                        .scope(text, next.run(request))
                        .await;
                }
                return next.run(request).await;
            }
            ApiKeyAuthResult::Expired => {
                let error = ErrorResponse::new(
                    "forbidden",
                    "API key has expired. Please contact the administrator to renew it.",
                );
                return (StatusCode::FORBIDDEN, Json(error)).into_response();
            }
            ApiKeyAuthResult::Disabled => {
                let error = ErrorResponse::new(
                    "forbidden",
                    "API key has been disabled. Please contact the administrator.",
                );
                return (StatusCode::FORBIDDEN, Json(error)).into_response();
            }
            ApiKeyAuthResult::NotFound => {
                // 继续到下面的通用 401
            }
        }
    }

    // 2. 不匹配
    let error = ErrorResponse::authentication_error();
    (StatusCode::UNAUTHORIZED, Json(error)).into_response()
}

/// CORS 中间件层
///
/// **安全说明**：当前配置允许所有来源（Any），这是为了支持公开 API 服务。
/// 如果需要更严格的安全控制，请根据实际需求配置具体的允许来源、方法和头信息。
///
/// # 配置说明
/// - `allow_origin(Any)`: 允许任何来源的请求
/// - `allow_methods(Any)`: 允许任何 HTTP 方法
/// - `allow_headers(Any)`: 允许任何请求头
pub fn cors_layer() -> tower_http::cors::CorsLayer {
    use tower_http::cors::{Any, CorsLayer};

    CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any)
}

#[cfg(test)]
mod tests {
    #[test]
    fn codex_only_means_codex_bound_without_kiro_bound() {
        let ctx = |kiro: Option<Vec<u64>>, codex: Option<Vec<u64>>| ApiKeyContext {
            id: 1,
            bound_credential_ids: kiro,
            bound_codex_ids: codex,
        };
        assert!(ctx(None, Some(vec![1])).codex_only());
        assert!(ctx(Some(vec![]), Some(vec![1])).codex_only());
        assert!(!ctx(Some(vec![2]), Some(vec![1])).codex_only());
        assert!(!ctx(None, None).codex_only());
        assert!(!ctx(None, Some(vec![])).codex_only());
    }

    use super::*;
    use crate::model::api_key::ApiKey;
    use axum::handler::Handler;

    #[tokio::test]
    async fn mixed_legacy_key_is_rejected_until_repaired() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("keys.json");
        let mut key = ApiKey::new(
            1,
            "old".into(),
            None,
            None,
            "usd".into(),
            None,
            Some(vec![1]),
        );
        key.bound_codex_ids = Some(vec![1]);
        std::fs::write(&path, serde_json::to_vec(&[&key]).unwrap()).unwrap();
        let manager = Arc::new(ApiKeyManager::load(&path).unwrap());
        let route = axum::routing::get(|| async { StatusCode::OK })
            .layer::<_, std::convert::Infallible>(axum::middleware::from_fn_with_state(
                AppState::new().with_api_key_manager(manager.clone()),
                auth_middleware,
            ));
        let request = || {
            Request::builder()
                .header("x-api-key", &key.key)
                .body(Body::empty())
                .unwrap()
        };
        assert_eq!(
            route.clone().call(request(), ()).await.status(),
            StatusCode::FORBIDDEN
        );
        manager
            .update(1, None, None, None, None, None, None, None, Some(None))
            .unwrap();
        assert_eq!(route.call(request(), ()).await.status(), StatusCode::OK);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn invalid_durations_are_refused_and_legacy_pending_keys_are_migrated() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("keys.json");
        let mut keys: Vec<_> = [0.0, -1.0, 1e12, 1.0]
            .into_iter()
            .enumerate()
            .map(|(i, days)| {
                ApiKey::new(
                    i as u32,
                    format!("key-{i}"),
                    None,
                    None,
                    "usd".into(),
                    Some(days),
                    None,
                )
            })
            .collect();
        // 模拟旧版本遗留的「待激活」Key：有 duration_days，但从未激活
        keys[3].activated_at = None;
        keys[3].expires_at = None;
        std::fs::write(&path, serde_json::to_vec(&keys).unwrap()).unwrap();
        let mut migrated_at = None;
        for _ in 0..2 {
            let manager = Arc::new(ApiKeyManager::load(path.clone()).unwrap());
            let route = axum::routing::get(|| async { StatusCode::OK })
                .layer::<_, std::convert::Infallible>(axum::middleware::from_fn_with_state(
                    AppState::new().with_api_key_manager(manager.clone()),
                    auth_middleware,
                ));
            let request = |i: usize| {
                Request::builder()
                    .header("x-api-key", &keys[i].key)
                    .body(Body::empty())
                    .unwrap()
            };
            // 非法有效期的 Key 始终拒绝
            for i in 0..3 {
                for _ in 0..2 {
                    assert_eq!(
                        route.clone().call(request(i), ()).await.status(),
                        StatusCode::FORBIDDEN
                    );
                }
            }
            // 合法的遗留待激活 Key 在 load 时迁移，请求不再触发写盘
            let activated_at = manager.get_by_id(3).unwrap().activated_at.unwrap();
            assert_eq!(
                route.clone().call(request(3), ()).await.status(),
                StatusCode::OK
            );
            assert_eq!(
                manager.get_by_id(3).unwrap().activated_at,
                Some(activated_at)
            );
            // 迁移结果已落盘，重启后不再重算
            assert_eq!(*migrated_at.get_or_insert(activated_at), activated_at);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
