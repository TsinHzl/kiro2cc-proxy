// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Admin 中间件与状态：AdminState 装配、admin_auth_middleware 管理密码认证，保护 /api/admin 下全部端点。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::{
    body::Body,
    extract::{ConnectInfo, State},
    http::{HeaderMap, Request, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Json, Response},
};
use parking_lot::RwLock;

use super::auth_throttle::AdminAuthThrottle;
use super::service::AdminService;
use super::types::AdminErrorResponse;
use crate::common::auth;
use crate::log_capture::LogCapture;
use crate::model::api_key::ApiKeyManager;
use crate::model::chat_session::ChatSessionStore;
use crate::model::failure_log::FailureLogStore;
use crate::model::geo::GeoStore;
use crate::model::rpm::RpmTracker;
use crate::model::throttle_log::ThrottleLogStore;
use crate::model::ui_preferences::UiPreferencesStore;
use crate::model::usage::UsageTracker;

use super::kiro_login::KiroLoginSessions;

/// Admin API 共享状态
#[derive(Clone)]
pub struct AdminState {
    /// Admin Password（运行时可修改）
    pub admin_psw: Arc<RwLock<String>>,
    /// Admin 服务
    pub service: Arc<AdminService>,
    /// API Key 管理器（可选）
    pub api_key_manager: Option<Arc<ApiKeyManager>>,
    pub system_prompts: Option<Arc<crate::model::system_prompts::PromptStore>>,
    /// 用量追踪器（可选）
    pub usage_tracker: Option<Arc<UsageTracker>>,
    /// RPM 追踪器（可选）
    pub rpm_tracker: Option<Arc<RpmTracker>>,
    /// 限流日志存储（可选）
    pub throttle_log_store: Option<Arc<ThrottleLogStore>>,
    /// 失败日志存储（可选）
    pub failure_log_store: Option<Arc<FailureLogStore>>,
    /// 对话页会话存储（可选）
    pub chat_session_store: Option<Arc<ChatSessionStore>>,
    /// 日志捕获器（可选）
    pub log_capture: Option<Arc<LogCapture>>,
    pub shutdown: Option<tokio::sync::watch::Receiver<bool>>,
    /// 配置文件路径（用于持久化修改）
    pub config_path: Option<PathBuf>,
    /// IP 归属地解析器（可选）
    pub geo_resolver: Option<Arc<GeoStore>>,
    /// Suggestion Mode 输入建议请求放行开关（与 anthropic AppState 共享同一 Arc 实例）
    pub suggestion_mode: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Admin UI 界面偏好存储（可选）
    pub ui_preferences_store: Option<Arc<UiPreferencesStore>>,
    /// config.json 持久化互斥锁：所有 persist_* 写回共享同一把锁，
    /// 防止并发 PUT（如同时改密钥与开关）的读改写互相覆盖导致字段丢失
    pub persist_lock: Arc<parking_lot::Mutex<()>>,
    /// Kiro OAuth 登录会话（Social PKCE / 设备码），进程内存
    pub kiro_login_sessions: Arc<KiroLoginSessions>,
    /// 管理密码连续失败限流（按来源 IP，进程内存）
    pub auth_throttle: Arc<AdminAuthThrottle>,
}

impl AdminState {
    pub fn new(admin_psw: Arc<RwLock<String>>, service: AdminService) -> Self {
        Self {
            admin_psw,
            service: Arc::new(service),
            api_key_manager: None,
            system_prompts: None,
            usage_tracker: None,
            rpm_tracker: None,
            throttle_log_store: None,
            failure_log_store: None,
            chat_session_store: None,
            log_capture: None,
            shutdown: None,
            config_path: None,
            geo_resolver: None,
            suggestion_mode: None,
            ui_preferences_store: None,
            persist_lock: Arc::new(parking_lot::Mutex::new(())),
            kiro_login_sessions: Arc::new(KiroLoginSessions::new()),
            auth_throttle: Arc::new(AdminAuthThrottle::new()),
        }
    }

    pub fn with_api_key_manager(mut self, manager: Arc<ApiKeyManager>) -> Self {
        self.api_key_manager = Some(manager);
        self
    }

    pub fn with_usage_tracker(mut self, tracker: Arc<UsageTracker>) -> Self {
        self.usage_tracker = Some(tracker);
        self
    }

    pub fn with_rpm_tracker(mut self, tracker: Arc<RpmTracker>) -> Self {
        self.rpm_tracker = Some(tracker);
        self
    }

    pub fn with_throttle_log_store(mut self, store: Arc<ThrottleLogStore>) -> Self {
        self.throttle_log_store = Some(store);
        self
    }

    pub fn with_failure_log_store(mut self, store: Arc<FailureLogStore>) -> Self {
        self.failure_log_store = Some(store);
        self
    }

    pub fn with_config_lock(mut self, lock: Arc<parking_lot::Mutex<()>>) -> Self {
        self.persist_lock = lock;
        self
    }

    pub fn with_config_path(mut self, path: PathBuf) -> Self {
        self.config_path = Some(path);
        self
    }

    pub fn with_chat_session_store(mut self, store: Arc<ChatSessionStore>) -> Self {
        self.chat_session_store = Some(store);
        self
    }

    pub fn with_shutdown(mut self, shutdown: tokio::sync::watch::Receiver<bool>) -> Self {
        self.shutdown = Some(shutdown);
        self
    }

    pub fn with_log_capture(mut self, capture: Arc<LogCapture>) -> Self {
        self.log_capture = Some(capture);
        self
    }

    pub fn with_geo_resolver(mut self, resolver: Arc<GeoStore>) -> Self {
        self.geo_resolver = Some(resolver);
        self
    }

    pub fn with_suggestion_mode(mut self, flag: Arc<std::sync::atomic::AtomicBool>) -> Self {
        self.suggestion_mode = Some(flag);
        self
    }

    pub fn with_ui_preferences_store(mut self, store: Arc<UiPreferencesStore>) -> Self {
        self.ui_preferences_store = Some(store);
        self
    }
}

/// 对端是否为可信代理（本机、内网或 Docker 网桥等私有地址）
fn is_trusted_proxy(addr: &std::net::IpAddr) -> bool {
    match addr {
        std::net::IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        std::net::IpAddr::V6(v6) => {
            v6.is_loopback()
                || (v6.segments()[0] & 0xffc0) == 0xfe80 // link-local
                || (v6.segments()[0] & 0xfe00) == 0xfc00 // ULA
        }
    }
}

/// 从请求头与连接信息提取来源 IP：
/// - 对端是公网地址（直连）时只使用对端地址，不采信可伪造的转发头；
/// - 对端是可信代理（本地 / 内网 / Docker 网关）时，优先取 `X-Real-IP`，其次取
///   `X-Forwarded-For` 的最后一个条目（由最近一层代理追加），最后回退对端地址。
pub(crate) fn request_client_ip(
    headers: &HeaderMap,
    addr: Option<&std::net::SocketAddr>,
) -> String {
    let peer = addr.map(|a| a.ip());
    let via_trusted_proxy = peer.is_some_and(|ip| is_trusted_proxy(&ip));
    if via_trusted_proxy || peer.is_none() {
        if let Some(val) = headers.get("x-real-ip").and_then(|v| v.to_str().ok()) {
            let ip = val.trim();
            if !ip.is_empty() {
                return ip.to_string();
            }
        }
        if let Some(val) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            // 取最后一个条目：最近一层可信代理追加的客户端地址
            if let Some(ip) = val
                .rsplit(',')
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return ip.to_string();
            }
        }
    }
    peer.map(|ip| ip.to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

/// 管理密码认证结果：成功 / 未携带凭据 / 凭据错误 / 已锁定
pub(crate) enum AdminAuthOutcome {
    Ok,
    Missing,
    Invalid,
    /// 已锁定，附带剩余等待时长
    Locked(Duration),
}

/// 校验管理密码并按来源 IP 计入失败限流：
/// - 锁定期间先于密码比较直接拒绝（正确密码也不放行）；
/// - 未携带凭据不计入失败次数（避免刷新登录页反复探测把 IP 锁死）；
/// - 携带凭据但比较失败计入一次；认证成功清零该 IP 计数。
pub(crate) fn authenticate_admin(
    state: &AdminState,
    headers: &HeaderMap,
    addr: Option<&std::net::SocketAddr>,
    candidate: Option<&str>,
) -> AdminAuthOutcome {
    let ip = request_client_ip(headers, addr);
    let now = Instant::now();
    if let Some(remaining) = state.auth_throttle.retry_after(&ip, now) {
        return AdminAuthOutcome::Locked(remaining);
    }
    let Some(key) = candidate.filter(|k| !k.trim().is_empty()) else {
        return AdminAuthOutcome::Missing;
    };
    if auth::constant_time_eq(key, &state.admin_psw.read()) {
        state.auth_throttle.reset(&ip);
        AdminAuthOutcome::Ok
    } else {
        match state.auth_throttle.record_failure(&ip, now) {
            Some(remaining) => AdminAuthOutcome::Locked(remaining),
            None => AdminAuthOutcome::Invalid,
        }
    }
}

/// 把认证结果转为 HTTP 响应（未认证 / 锁定）；Ok 时返回 None 交由调用方继续
pub(crate) fn auth_rejection(outcome: AdminAuthOutcome) -> Option<Response> {
    match outcome {
        AdminAuthOutcome::Ok => None,
        AdminAuthOutcome::Locked(remaining) => {
            let secs = remaining.as_secs().max(1);
            let error = AdminErrorResponse::new(
                "rate_limit_error",
                format!("连续输错管理密码次数过多，已暂时锁定，请 {} 秒后重试", secs),
            );
            let mut resp = (StatusCode::TOO_MANY_REQUESTS, Json(error)).into_response();
            if let Ok(value) = header::HeaderValue::from_str(&secs.to_string()) {
                resp.headers_mut().insert(header::RETRY_AFTER, value);
            }
            Some(resp)
        }
        AdminAuthOutcome::Missing | AdminAuthOutcome::Invalid => {
            let error = AdminErrorResponse::authentication_error();
            Some((StatusCode::UNAUTHORIZED, Json(error)).into_response())
        }
    }
}

/// Admin API 认证中间件
pub async fn admin_auth_middleware(
    State(state): State<AdminState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let addr = request
        .extensions()
        .get::<ConnectInfo<std::net::SocketAddr>>()
        .map(|info| info.0);
    let candidate = auth::extract_api_key(&request);
    let outcome = authenticate_admin(
        &state,
        request.headers(),
        addr.as_ref(),
        candidate.as_deref(),
    );
    if let Some(resp) = auth_rejection(outcome) {
        return resp;
    }
    next.run(request).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_with_password(password: &str) -> AdminState {
        let manager = crate::kiro::token_manager::MultiTokenManager::new(
            crate::model::config::Config::default(),
            vec![],
            None,
            None,
            false,
        )
        .unwrap();
        let service = AdminService::new(Arc::new(manager));
        AdminState::new(Arc::new(RwLock::new(password.to_string())), service)
    }

    fn headers_with_key(key: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("x-api-key", key.parse().unwrap());
        headers
    }

    #[test]
    fn missing_credentials_do_not_count_as_failures() {
        let state = state_with_password("secret");
        let headers = HeaderMap::new();
        for _ in 0..10 {
            assert!(matches!(
                authenticate_admin(&state, &headers, None, None),
                AdminAuthOutcome::Missing
            ));
        }
        // 刷新 10 次未携带凭据后仍能正常登录
        assert!(matches!(
            authenticate_admin(&state, &headers_with_key("secret"), None, Some("secret")),
            AdminAuthOutcome::Ok
        ));
    }

    #[test]
    fn five_wrong_passwords_lock_even_correct_one_until_expiry() {
        let state = state_with_password("secret");
        let bad = headers_with_key("wrong");
        for _ in 0..4 {
            assert!(matches!(
                authenticate_admin(&state, &bad, None, Some("wrong")),
                AdminAuthOutcome::Invalid
            ));
        }
        // 第 5 次失败触发锁定
        match authenticate_admin(&state, &bad, None, Some("wrong")) {
            AdminAuthOutcome::Locked(remaining) => {
                assert!(remaining > Duration::from_secs(9 * 60));
                assert!(remaining <= Duration::from_secs(10 * 60));
            }
            _ => panic!("expected locked"),
        }
        // 锁定期间正确密码也不放行
        assert!(matches!(
            authenticate_admin(&state, &headers_with_key("secret"), None, Some("secret")),
            AdminAuthOutcome::Locked(_)
        ));
    }

    #[test]
    fn lock_rejection_is_429_with_retry_after() {
        let state = state_with_password("secret");
        let bad = headers_with_key("wrong");
        for _ in 0..4 {
            let resp = auth_rejection(authenticate_admin(&state, &bad, None, Some("wrong")))
                .expect("失败前 4 次应返回 401");
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        }
        let resp = auth_rejection(authenticate_admin(&state, &bad, None, Some("wrong")))
            .expect("第 5 次失败应返回锁定响应");
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
        let retry = resp
            .headers()
            .get(header::RETRY_AFTER)
            .unwrap()
            .to_str()
            .unwrap();
        let secs: u64 = retry.parse().expect("Retry-After 为秒数");
        assert!(secs > 0 && secs <= 600);
    }

    #[test]
    fn success_resets_failures() {
        let state = state_with_password("secret");
        let bad = headers_with_key("wrong");
        for _ in 0..4 {
            authenticate_admin(&state, &bad, None, Some("wrong"));
        }
        let ok = headers_with_key("secret");
        assert!(matches!(
            authenticate_admin(&state, &ok, None, Some("secret")),
            AdminAuthOutcome::Ok
        ));
        for _ in 0..4 {
            assert!(matches!(
                authenticate_admin(&state, &bad, None, Some("wrong")),
                AdminAuthOutcome::Invalid
            ));
        }
    }

    #[test]
    fn client_ip_trusts_forwarded_headers_only_from_private_peer() {
        let peer: std::net::SocketAddr = "127.0.0.1:5000".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            "203.0.113.5, 198.51.100.7".parse().unwrap(),
        );
        // 可信代理（本机 / 内网）才采信转发头，且取最后一个由代理追加的地址
        assert_eq!(request_client_ip(&headers, Some(&peer)), "198.51.100.7");
        let mut real_ip = HeaderMap::new();
        real_ip.insert("x-real-ip", "198.51.100.7".parse().unwrap());
        assert_eq!(request_client_ip(&real_ip, Some(&peer)), "198.51.100.7");
        // 公网直连时忽略伪造的转发头，只用对端地址
        let public_peer: std::net::SocketAddr = "203.0.113.200:5000".parse().unwrap();
        assert_eq!(
            request_client_ip(&headers, Some(&public_peer)),
            "203.0.113.200"
        );
        assert_eq!(
            request_client_ip(&HeaderMap::new(), Some(&peer)),
            "127.0.0.1"
        );
        assert_eq!(request_client_ip(&HeaderMap::new(), None), "unknown");
    }
}
