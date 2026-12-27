// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Codex 账号池服务：调度与故障转移、令牌刷新、额度探测、OAuth 登录会话、后台维护。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use futures::{StreamExt, stream};
use parking_lot::Mutex;
use reqwest::StatusCode;
use serde_json::{Value, json};

use super::account::{AccountState, AccountStore, CodexAccount, CodexStats, CodexUsage};
use super::models::{AccountModels, Catalog, Manifest, read_manifest};
use super::oauth::{self, TokenSet};
use super::upstream;
mod official;
mod reset_credits;
use crate::http_client::{ProxyConfig, build_client};
use crate::model::config::TlsBackend;

/// 同一请求最多换几个账号重试
const MAX_ATTEMPTS: usize = 3;
/// 令牌剩余有效期低于该值时，请求前先刷新
pub(super) const REFRESH_BEFORE_REQUEST_SECS: i64 = 300;
/// 后台维护提前刷新的窗口
const REFRESH_AHEAD_SECS: i64 = 900;
const UPSTREAM_TIMEOUT_SECS: u64 = 1000;
const MAINTENANCE_INTERVAL: Duration = Duration::from_secs(60);
/// 后台额度探测间隔（按维护轮次计）
const USAGE_PROBE_EVERY: u32 = 10;
const OAUTH_SESSION_TTL: Duration = Duration::from_secs(30 * 60);

/// 一次上游调用失败
#[derive(Debug)]
pub enum SendError {
    /// 本地策略阻止发送，不计作上游账号失败。
    Blocked,
    /// 没有可调度的账号
    NoAccount,
    /// 上游拒绝了请求（原样转给客户端）
    Rejected { status: StatusCode, body: String },
    /// 网络层失败
    Transport(String),
}

/// 成功建立的上游响应与其所属账号
pub struct Upstream {
    pub usage: crate::model::usage::CodexRequest,
    pub account_label: String,
    pub response: reqwest::Response,
}

struct PendingLogin {
    verifier: String,
    state: String,
    created: Instant,
}

/// 「测试连接」结果
pub struct TestOutcome {
    pub success: bool,
    pub message: String,
    pub latency_ms: u64,
}

pub struct CodexService {
    pub store: AccountStore,
    pub(crate) image_allowed: fn() -> bool,
    http: reqwest::Client,
    responses_url: String,
    usage_url: String,
    models_url: String,
    reset_credits_url: String,
    reset_credits_consume_url: String,
    subscriptions_url: String,
    /// 按账号加锁：一个账号的慢续期不拖住其它账号的请求前续期与后台维护
    refresh_locks: Mutex<HashMap<u64, Arc<tokio::sync::Mutex<()>>>>,
    reset_locks: Mutex<HashMap<u64, Arc<tokio::sync::Mutex<()>>>>,
    logins: Mutex<HashMap<String, PendingLogin>>,
}

impl CodexService {
    pub fn new(
        path: PathBuf,
        proxy: Option<&ProxyConfig>,
        tls: TlsBackend,
    ) -> anyhow::Result<Arc<Self>> {
        Ok(Arc::new(Self::build(path, proxy, tls)?))
    }

    pub(crate) fn build(
        path: PathBuf,
        proxy: Option<&ProxyConfig>,
        tls: TlsBackend,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            store: AccountStore::load(path)?,
            image_allowed: || super::enabled() && !crate::redact::Scope::current().any(),
            http: build_client(proxy, UPSTREAM_TIMEOUT_SECS, tls)?,
            responses_url: upstream::RESPONSES_URL.to_string(),
            usage_url: upstream::USAGE_URL.to_string(),
            models_url: upstream::MODELS_URL.to_string(),
            reset_credits_url: upstream::RESET_CREDITS_URL.to_string(),
            reset_credits_consume_url: upstream::RESET_CREDITS_CONSUME_URL.to_string(),
            subscriptions_url: upstream::SUBSCRIPTIONS_URL.to_string(),
            refresh_locks: Mutex::new(HashMap::new()),
            reset_locks: Mutex::new(HashMap::new()),
            logins: Mutex::new(HashMap::new()),
        })
    }

    #[cfg(test)]
    pub(crate) fn set_responses_url_for_test(&mut self, url: String) {
        self.responses_url = url;
    }

    /// 仅检查当前 Key 绑定范围，不使用其他账号兜底。
    pub fn has_accounts(&self, allowed: &[u64]) -> bool {
        self.store.has_enabled(allowed)
    }

    // ===== 请求调度 =====

    /// 在账号池里挑账号发送 Responses 请求：遇到 401 先刷新令牌重试，429 / 5xx / 网络错误换账号
    /// `allowed` 非空时只使用这些账号（API Key 绑定）
    pub async fn send(
        &self,
        body: &Value,
        session_id: &str,
        allowed: &[u64],
    ) -> Result<Upstream, SendError> {
        let mut tried = HashSet::new();
        let mut last: Option<SendError> = None;
        for _ in 0..MAX_ATTEMPTS {
            let Some(mut account) = self.store.pick(&tried, allowed) else {
                break;
            };
            tried.insert(account.id);
            if account.expires_within(REFRESH_BEFORE_REQUEST_SECS)
                && !account.at_only()
                && let Ok(fresh) = self.refresh_account(account.id, false).await
            {
                account = fresh;
            }
            match self.send_via(&account, body, session_id, || true).await {
                Ok(response) => {
                    return Ok(Upstream {
                        usage: crate::model::usage::CodexRequest {
                            account: account.usage_identity(),
                            retried: tried.len() > 1,
                        },
                        account_label: account.usage_label(),
                        response,
                    });
                }
                Err(err @ SendError::Rejected { status, .. })
                    if !matches!(status.as_u16(), 401 | 403 | 429 | 500..=599) =>
                {
                    // send_via 已按状态码落账，这里只决定不换账号，不能重复计数
                    return Err(err);
                }
                Err(err) => last = Some(err),
            }
        }
        Err(last.unwrap_or(SendError::NoAccount))
    }

    /// 经指定账号发送；401 时刷新令牌后重试一次，并按状态码更新账号状态
    pub(super) async fn send_via(
        &self,
        account: &CodexAccount,
        body: &Value,
        session_id: &str,
        can_send: fn() -> bool,
    ) -> Result<reqwest::Response, SendError> {
        let mut account = account.clone();
        let mut refreshed = false;
        loop {
            let request =
                upstream::with_codex_headers(self.http.post(&self.responses_url), &account);
            let request = upstream::with_session_headers(request, session_id).json(body);
            if !can_send() {
                return Err(SendError::Blocked);
            }
            let response = request.send().await.map_err(|e| {
                let message = format!("请求上游失败: {e}");
                self.store.record_error(account.id, &message);
                SendError::Transport(message)
            })?;
            let status = response.status();
            if status.is_success() {
                let headers = response.headers().clone();
                self.store.update(account.id, |a| {
                    upstream::apply_usage_headers(&mut a.usage, &headers);
                    if let Some(plan) = headers
                        .get("x-codex-plan-type")
                        .and_then(|v| v.to_str().ok())
                        .filter(|p| !p.is_empty())
                    {
                        a.plan_type = plan.to_lowercase();
                    }
                });
                return Ok(response);
            }
            let headers = response.headers().clone();
            let text = response.text().await.unwrap_or_default();
            match status.as_u16() {
                401 if !refreshed && !account.at_only() => {
                    refreshed = true;
                    match self.refresh_account(account.id, true).await {
                        Ok(fresh) => {
                            account = fresh;
                            continue;
                        }
                        Err(_) => {
                            return Err(SendError::Rejected { status, body: text });
                        }
                    }
                }
                401 => {
                    self.store.update(account.id, |a| {
                        a.state = AccountState::Unauthorized;
                        a.last_error = Some("上游返回 401，令牌无效".into());
                    });
                }
                429 => {
                    let cooldown = upstream::cooldown_after_429(&text, &headers);
                    self.store.update(account.id, |a| {
                        upstream::apply_usage_headers(&mut a.usage, &headers);
                        a.cooldown_until = Some(
                            Utc::now()
                                + chrono::Duration::from_std(cooldown)
                                    .unwrap_or_else(|_| chrono::Duration::minutes(2)),
                        );
                        a.stats.rate_limit_hits += 1;
                        a.last_error = Some("上游返回 429，额度已用尽".into());
                    });
                }
                _ => self
                    .store
                    .record_error(account.id, &format!("上游返回 {status}")),
            }
            return Err(SendError::Rejected { status, body: text });
        }
    }

    // ===== 令牌 =====

    /// 刷新账号令牌。`force=false` 时若令牌已被他人刷新（不再临近过期）则直接返回现状。
    pub async fn refresh_account(&self, id: u64, force: bool) -> Result<CodexAccount, String> {
        let lock = self
            .refresh_locks
            .lock()
            .entry(id)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone();
        let _guard = lock.lock().await;
        let account = self.store.get(id).ok_or("账号不存在")?;
        if !force && !account.expires_within(REFRESH_BEFORE_REQUEST_SECS) {
            return Ok(account);
        }
        let refresh_token = account
            .refresh_token
            .clone()
            .ok_or("该账号只有 access_token，无法刷新")?;
        match oauth::refresh(&self.http, &refresh_token).await {
            Ok(tokens) => self.apply_tokens(id, tokens),
            Err(e) => {
                self.store.update(id, |a| {
                    a.state = if e.permanent {
                        AccountState::Unauthorized
                    } else {
                        AccountState::Error
                    };
                    a.last_error = Some(e.message.clone());
                });
                Err(e.message)
            }
        }
    }

    fn apply_tokens(&self, id: u64, tokens: TokenSet) -> Result<CodexAccount, String> {
        let identity = tokens.identity();
        self.store
            .update(id, |a| {
                a.access_token = tokens.access_token;
                if tokens.refresh_token.is_some() {
                    a.refresh_token = tokens.refresh_token;
                }
                a.expires_at = identity.expires_at;
                if identity.subscription_expires_at.is_some() {
                    a.subscription_expires_at = identity.subscription_expires_at;
                }
                if !identity.plan_type.is_empty() {
                    a.plan_type = identity.plan_type.to_lowercase();
                }
                a.state = AccountState::Active;
                a.last_error = None;
                a.last_refresh_at = Some(Utc::now());
                a.clone()
            })
            .ok_or_else(|| "账号不存在".to_string())
    }

    // ===== 额度探测与测试连接 =====

    async fn manifest_for(&self, mut account: CodexAccount) -> anyhow::Result<Manifest> {
        let mut response = upstream::get_models(&self.http, &self.models_url, &account).await?;
        if response.status() == StatusCode::UNAUTHORIZED && !account.at_only() {
            account = self
                .refresh_account(account.id, true)
                .await
                .map_err(|_| anyhow::anyhow!("模型查询令牌刷新失败"))?;
            response = upstream::get_models(&self.http, &self.models_url, &account).await?;
        }
        read_manifest(response).await
    }

    pub(super) async fn account_models(&self, allowed: Option<&[u64]>) -> AccountModels {
        const CONCURRENCY: usize = 4;
        let accounts: Vec<_> = self
            .store
            .list()
            .into_iter()
            .filter(|a| !a.disabled && allowed.is_none_or(|ids| ids.contains(&a.id)))
            .collect();
        let total = accounts.len();
        let mut queries = stream::iter(accounts)
            .map(|account| async move {
                let id = account.id;
                (id, self.manifest_for(account).await)
            })
            .buffer_unordered(CONCURRENCY);
        let mut catalog = Catalog::default();
        let mut succeeded = 0;
        let deadline = tokio::time::sleep(Duration::from_secs(30));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                _ = &mut deadline => {
                    tracing::warn!("Codex 模型清单查询超时");
                    break;
                }
                next = queries.next() => match next {
                    Some((_, Ok(models))) => {
                        catalog.merge(models);
                        succeeded += 1;
                    }
                    Some((id, Err(e))) => tracing::warn!(id, "Codex 模型清单查询失败: {e}"),
                    None => break,
                }
            }
        }
        AccountModels::from_catalog(catalog, succeeded, total - succeeded)
    }

    /// 查询指定账号支持且可路由的 Codex 模型（测试连接弹窗用；不检查禁用状态）
    pub(super) async fn account_supported_models(
        &self,
        id: u64,
    ) -> Result<Option<AccountModels>, String> {
        let Some(account) = self.store.get(id) else {
            return Ok(None);
        };
        // get_models 自带 15s，但 401 → 刷新令牌 → 重试路径只受客户端级 1000s 超时约束；与 account_models 的 30s 兜底对齐
        let manifest = tokio::time::timeout(Duration::from_secs(30), self.manifest_for(account))
            .await
            .map_err(|_| "Codex 模型清单查询超时".to_string())?
            .map_err(|e| {
                // 原始错误含 "for url (https://…)"，管理端 parseError 按「:」切分会截断标题；明细只进日志
                tracing::warn!(account = id, error = %e, "Codex 单账号模型清单查询失败");
                match e
                    .downcast_ref::<reqwest::Error>()
                    .and_then(|err| err.status())
                {
                    Some(status) => format!("Codex 模型清单查询失败（上游返回 {status}）"),
                    None => "Codex 模型清单查询失败（网络异常或响应无法解析）".to_string(),
                }
            })?;
        let mut catalog = Catalog::default();
        catalog.merge(manifest);
        Ok(Some(AccountModels::from_catalog(catalog, 1, 0)))
    }

    /// 调 wham/usage 刷新账号的 5h / 7d 额度快照（不消耗额度）
    pub async fn refresh_usage(&self, id: u64) -> Result<CodexAccount, String> {
        let mut account = self.store.get(id).ok_or("账号不存在")?;
        if account.expires_within(REFRESH_BEFORE_REQUEST_SECS)
            && !account.at_only()
            && let Ok(fresh) = self.refresh_account(id, false).await
        {
            account = fresh;
        }
        let mut retried = false;
        let response = loop {
            let request = upstream::with_codex_headers(self.http.get(&self.usage_url), &account)
                .header("Accept", "application/json");
            let response = request
                .send()
                .await
                .map_err(|e| format!("请求额度接口失败: {e}"))?;
            let status = response.status();
            if status == StatusCode::UNAUTHORIZED && !retried && !account.at_only() {
                // 令牌可能刚好失效：先续期再重试一次
                retried = true;
                account = self.refresh_account(id, true).await?;
                continue;
            }
            if !status.is_success() {
                if status == StatusCode::UNAUTHORIZED {
                    self.store.update(id, |a| {
                        a.state = AccountState::Unauthorized;
                        a.last_error = Some("额度接口返回 401，令牌无效".into());
                    });
                }
                return Err(format!("额度接口返回 {status}"));
            }
            break response;
        };
        let body: Value = response
            .json()
            .await
            .map_err(|e| format!("解析额度响应失败: {e}"))?;
        let subscription_expires_at = upstream::wham_subscription_expires_at(&body);
        let account = self
            .store
            .update(id, |a| {
                if let Some(plan) = upstream::apply_wham_usage(&mut a.usage, &body) {
                    a.plan_type = plan;
                }
                if subscription_expires_at.is_some() {
                    a.subscription_expires_at = subscription_expires_at;
                }
                a.clone()
            })
            .ok_or_else(|| "账号不存在".to_string())?;
        // wham/usage 实测不返回订阅到期字段：额度刷新后顺带同步一次订阅到期时间
        // （best-effort，失败不影响额度刷新结果）
        if subscription_needs_sync(&account) {
            let _ = self.sync_subscription(id).await;
        }
        self.store.get(id).ok_or_else(|| "账号不存在".to_string())
    }

    /// 从网页端 `/backend-api/subscriptions` 同步账号订阅到期时间（best-effort）。
    ///
    /// 参考 codex2api：先用与 wham 一致的 Codex 身份请求，403 时回退浏览器伪装头；
    /// 404 视为无订阅记录（k12/edu 等）；仅在解析到有效 `active_until` 时写回账号。
    /// 返回是否写入了新的到期时间。
    pub async fn sync_subscription(&self, id: u64) -> bool {
        let mut account = match self.store.get(id) {
            Some(a) => a,
            None => return false,
        };
        let account_id = account.chatgpt_account_id.trim().to_string();
        if account_id.is_empty() || account_id.starts_with("user-") {
            return false;
        }
        let mut retried = false;
        let sub: upstream::ChatGPTSubscription = loop {
            let response = match upstream::get_subscription(
                &self.http,
                &self.subscriptions_url,
                &account,
                &account_id,
                false,
            )
            .await
            {
                Ok(r) => r,
                Err(e) => {
                    tracing::debug!(account = id, error = %e, "查询订阅信息失败");
                    return false;
                }
            };
            let status = response.status();
            if status == StatusCode::UNAUTHORIZED && !retried && !account.at_only() {
                retried = true;
                if let Ok(fresh) = self.refresh_account(id, true).await {
                    account = fresh;
                    continue;
                }
                return false;
            }
            if status == StatusCode::FORBIDDEN {
                // Codex 身份被网页端挑战：回退浏览器伪装头重试一次
                let response = match upstream::get_subscription(
                    &self.http,
                    &self.subscriptions_url,
                    &account,
                    &account_id,
                    true,
                )
                .await
                {
                    Ok(r) => r,
                    Err(_) => return false,
                };
                if !response.status().is_success() {
                    return false;
                }
                break match response.json().await {
                    Ok(sub) => sub,
                    Err(_) => return false,
                };
            }
            if !status.is_success() {
                return false;
            }
            break match response.json().await {
                Ok(sub) => sub,
                Err(_) => return false,
            };
        };
        let Some(active_until) = sub.active_until_time() else {
            return false;
        };
        // 已过去的 active_until 不写入（与 codex2api 一致，避免展示陈旧过期状态）
        if active_until <= Utc::now() {
            return false;
        }
        self.store
            .update(id, |a| {
                a.subscription_expires_at = Some(active_until);
            })
            .is_some()
    }

    /// 用一个最小对话请求验证账号可用性
    pub async fn test_account(&self, id: u64, model: &str) -> Result<TestOutcome, String> {
        let account = self.store.get(id).ok_or("账号不存在")?;
        let mut body = json!({
            "model": model,
            "input": [{"role": "user", "content": "Reply with the single word: OK"}],
            "reasoning": {"effort": "low"},
        });
        let session_id = uuid::Uuid::new_v4().to_string();
        upstream::prepare_body(&mut body, &session_id);
        let started = Instant::now();
        let outcome = match self.send_via(&account, &body, &session_id, || true).await {
            Ok(response) => match super::sse::collect_final(response).await {
                Ok(done) => {
                    let usage = upstream::TokenUsage::from_response_usage(&done.response["usage"]);
                    self.store.record_success(id, usage.input, usage.output);
                    TestOutcome {
                        success: true,
                        message: super::sse::output_text(&done.response),
                        latency_ms: started.elapsed().as_millis() as u64,
                    }
                }
                Err(message) => TestOutcome {
                    success: false,
                    message,
                    latency_ms: started.elapsed().as_millis() as u64,
                },
            },
            Err(SendError::Rejected { status, body }) => TestOutcome {
                success: false,
                message: format!("{status}: {}", body.chars().take(300).collect::<String>()),
                latency_ms: started.elapsed().as_millis() as u64,
            },
            Err(SendError::Transport(message)) => TestOutcome {
                success: false,
                message,
                latency_ms: started.elapsed().as_millis() as u64,
            },
            Err(SendError::NoAccount | SendError::Blocked) => {
                unreachable!("固定账号连接测试不执行选号与生图门控")
            }
        };
        Ok(outcome)
    }

    /// 清除账号的冷却与错误状态
    pub fn reset_account(&self, id: u64) -> Option<CodexAccount> {
        self.store.update(id, |a| {
            a.state = AccountState::Active;
            a.last_error = None;
            a.cooldown_until = None;
            a.clone()
        })
    }

    // ===== 添加账号 =====

    /// 用 refresh_token 添加账号：先换取令牌以验证其有效
    pub async fn add_by_refresh_token(&self, refresh_token: &str) -> Result<CodexAccount, String> {
        let tokens = oauth::refresh(&self.http, refresh_token.trim())
            .await
            .map_err(|e| e.message)?;
        self.insert_tokens(tokens)
    }

    /// 用 access_token 添加账号（无法续期，过期后需重新添加）
    pub fn add_by_access_token(&self, access_token: &str) -> Result<CodexAccount, String> {
        let access_token = access_token.trim().to_string();
        let identity = oauth::identity_from_tokens(&[&access_token]);
        if identity.chatgpt_account_id.is_empty() {
            return Err("access_token 无法解析出 ChatGPT 账号信息".into());
        }
        Ok(self.store.upsert(new_account(access_token, None, identity)))
    }

    fn insert_tokens(&self, tokens: TokenSet) -> Result<CodexAccount, String> {
        let identity = tokens.identity();
        if identity.chatgpt_account_id.is_empty() {
            return Err("令牌里没有 ChatGPT 账号信息，请确认账号已开通 ChatGPT".into());
        }
        Ok(self.store.upsert(new_account(
            tokens.access_token,
            tokens.refresh_token,
            identity,
        )))
    }

    /// 生成授权链接并登记 PKCE 会话
    pub fn start_login(&self) -> (String, String) {
        let pkce = oauth::new_pkce();
        let session_id = uuid::Uuid::new_v4().to_string();
        let mut logins = self.logins.lock();
        logins.retain(|_, p| p.created.elapsed() < OAUTH_SESSION_TTL);
        logins.insert(
            session_id.clone(),
            PendingLogin {
                verifier: pkce.verifier,
                state: pkce.state,
                created: Instant::now(),
            },
        );
        (session_id, pkce.auth_url)
    }

    /// 用户粘贴回调地址后兑换授权码并添加账号。会话一经使用即作废。
    pub async fn finish_login(
        &self,
        session_id: &str,
        callback: &str,
    ) -> Result<CodexAccount, String> {
        let pending = self
            .logins
            .lock()
            .remove(session_id)
            .filter(|p| p.created.elapsed() < OAUTH_SESSION_TTL)
            .ok_or("登录会话不存在或已过期，请重新开始")?;
        let (code, state) = oauth::parse_callback(callback)?;
        if state != pending.state {
            return Err("state 不匹配，请重新发起授权".into());
        }
        let tokens = oauth::exchange_code(&self.http, &code, &pending.verifier)
            .await
            .map_err(|e| e.message)?;
        if tokens.refresh_token.is_none() {
            return Err("授权服务未返回 refresh_token".into());
        }
        self.insert_tokens(tokens)
    }

    // ===== 后台维护 =====

    /// 周期任务：提前刷新临近过期的令牌、探测额度、落盘账号池。停机时做最后一次落盘。
    pub fn start_maintenance(
        self: &Arc<Self>,
        mut shutdown: tokio::sync::watch::Receiver<bool>,
    ) -> tokio::task::JoinHandle<()> {
        let service = Arc::clone(self);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(MAINTENANCE_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut round = 0u32;
            loop {
                tokio::select! {
                    _ = interval.tick() => {}
                    _ = shutdown.changed() => break,
                }
                if super::enabled() {
                    service
                        .maintain(round.is_multiple_of(USAGE_PROBE_EVERY))
                        .await;
                }
                if let Err(e) = service.store.flush() {
                    tracing::error!(error = %e, "Codex 账号池落盘失败");
                }
                round = round.wrapping_add(1);
            }
            if let Err(e) = service.store.flush() {
                tracing::error!(error = %e, "Codex 账号池最终落盘失败");
            }
        })
    }

    async fn maintain(&self, probe_usage: bool) {
        for account in self.store.list().into_iter().filter(|a| !a.disabled) {
            if account.state == AccountState::Unauthorized {
                continue;
            }
            if !account.at_only()
                && account.expires_within(REFRESH_AHEAD_SECS)
                && let Err(e) = self.refresh_account(account.id, true).await
            {
                tracing::warn!(account = account.id, error = %e, "Codex 令牌刷新失败");
            }
            // refresh_usage 成功时已在内部补查订阅到期；这里只在它失败时兜底，避免每轮重复请求
            if probe_usage && let Err(e) = self.refresh_usage(account.id).await {
                tracing::warn!(account = account.id, error = %e, "Codex 额度探测失败");
                if self
                    .store
                    .get(account.id)
                    .is_some_and(|a| subscription_needs_sync(&a))
                {
                    let _ = self.sync_subscription(account.id).await;
                }
            }
        }
    }
}

/// 订阅到期时间缺失或已过期（可能已续费）时需要重新同步；
/// 仅判断「缺失」会让已过期的旧日期永远阻止续费后的同步
fn subscription_needs_sync(account: &CodexAccount) -> bool {
    account
        .subscription_expires_at
        .is_none_or(|expires| expires <= Utc::now())
}

fn new_account(
    access_token: String,
    refresh_token: Option<String>,
    identity: oauth::Identity,
) -> CodexAccount {
    CodexAccount {
        id: 0,
        email: identity.email,
        chatgpt_account_id: identity.chatgpt_account_id,
        plan_type: identity.plan_type.to_lowercase(),
        access_token,
        refresh_token,
        expires_at: identity.expires_at,
        subscription_expires_at: identity.subscription_expires_at,
        disabled: false,
        state: AccountState::Active,
        last_error: None,
        cooldown_until: None,
        created_at: Utc::now(),
        last_used_at: None,
        last_refresh_at: Some(Utc::now()),
        usage: CodexUsage::default(),
        stats: CodexStats::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    mod models;
    mod usage;
    use axum::http::HeaderMap;
    use axum::response::IntoResponse;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// 假上游：access_token 为 `bad` 的请求返回 429，`boom` 返回 500，`bad-request` 返回 400，其余返回事件流
    async fn fake_upstream(hits: Arc<AtomicUsize>) -> String {
        let app = axum::Router::new()
            .route(
                "/models",
                axum::routing::get(|uri: axum::http::Uri, headers: HeaderMap| async move {
                    let version = headers["version"].to_str().unwrap();
                    assert_eq!(uri.query().unwrap(), format!("client_version={version}"));
                    assert_eq!(headers["accept"], "application/json");
                    assert!(headers.contains_key("chatgpt-account-id"));
                    let body = match headers["authorization"].to_str().unwrap() {
                        "Bearer one" => json!({"models":[{"slug":"gpt-5.5"},{"slug":"unknown"}]}),
                        "Bearer two" => json!({"models":[{"slug":" GPT-5.5 "},{"slug":"gpt-6.3-astra"}]}),
                        "Bearer empty" => json!({"models":[]}),
                        "Bearer invalid" => json!({"models":null}),
                        _ => return StatusCode::UNAUTHORIZED.into_response(),
                    };
                    axum::Json(body).into_response()
                }),
            )
            .route(
                "/usage",
                axum::routing::get(|headers: HeaderMap| async move {
                    if headers["authorization"] == "Bearer good" {
                        axum::response::Json(json!({
                            "plan_type": "pro",
                            "rate_limit": {
                                "primary_window": {"used_percent": 25.0, "limit_window_seconds": 18000, "reset_after_seconds": 600},
                                "secondary_window": {"used_percent": 50.0, "limit_window_seconds": 604800, "reset_after_seconds": 7200}
                            }
                        }))
                        .into_response()
                    } else {
                        StatusCode::UNAUTHORIZED.into_response()
                    }
                }),
            )
            .route(
            "/responses",
            axum::routing::post(move |headers: HeaderMap| {
                let hits = Arc::clone(&hits);
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    let auth = headers["authorization"].to_str().unwrap().to_string();
                    let (status, body) = match auth.as_str() {
                        "Bearer bad" => (429, r#"{"error":{"type":"usage_limit_reached","resets_in_seconds":600}}"#),
                        "Bearer boom" => (500, "oops"),
                        "Bearer bad-request" => (400, r#"{"error":{"message":"unsupported model"}}"#),
                        _ => (200, "data: {\"type\":\"response.completed\",\"response\":{}}\n\n"),
                    };
                    axum::response::Response::builder()
                        .status(status)
                        .body(axum::body::Body::from(body))
                        .unwrap()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn service(base: String, tokens: &[&str]) -> Arc<CodexService> {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let mut svc =
            CodexService::build(dir.join("codex_accounts.json"), None, TlsBackend::Rustls).unwrap();
        svc.responses_url = format!("{base}/responses");
        svc.usage_url = format!("{base}/usage");
        svc.models_url = format!("{base}/models");
        svc.reset_credits_url = format!("{base}/reset-credits");
        svc.reset_credits_consume_url = format!("{base}/reset-credits/consume");
        svc.subscriptions_url = format!("{base}/subscriptions");
        for (i, token) in tokens.iter().enumerate() {
            let identity = oauth::Identity {
                email: format!("{i}@x.com"),
                chatgpt_account_id: format!("acct-{i}"),
                plan_type: "plus".into(),
                expires_at: None,
                subscription_expires_at: None,
            };
            svc.store
                .upsert(new_account(token.to_string(), None, identity));
        }
        Arc::new(svc)
    }

    #[test]
    fn subscription_sync_is_needed_when_missing_or_expired() {
        let mut account = new_account(
            "t".into(),
            None,
            oauth::Identity {
                email: "a@x.com".into(),
                chatgpt_account_id: "acct".into(),
                plan_type: "plus".into(),
                expires_at: None,
                subscription_expires_at: None,
            },
        );
        assert!(subscription_needs_sync(&account));
        account.subscription_expires_at = Some(Utc::now() - chrono::Duration::days(1));
        assert!(
            subscription_needs_sync(&account),
            "旧日期已过期，续费后必须重新同步"
        );
        account.subscription_expires_at = Some(Utc::now() + chrono::Duration::days(20));
        assert!(!subscription_needs_sync(&account));
    }

    #[tokio::test]
    async fn rate_limited_account_is_cooled_down_and_next_account_serves() {
        let hits = Arc::new(AtomicUsize::new(0));
        let svc = service(fake_upstream(hits.clone()).await, &["bad", "good"]);
        let upstream = svc
            .send(&json!({}), "s", &[])
            .await
            .unwrap_or_else(|_| panic!("第二个账号应成功"));
        assert_eq!(upstream.usage.account.id, 2);
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        let limited = svc.store.get(1).unwrap();
        assert_eq!(limited.status(), "rate_limited");
        assert_eq!(limited.stats.rate_limit_hits, 1);
        let remaining = limited.cooldown_until.unwrap() - Utc::now();
        assert!((590..=610).contains(&remaining.num_seconds()));
        // 冷却中的账号不再被调度：后续请求只命中 good
        let again = svc.send(&json!({}), "s", &[]).await.ok().unwrap();
        assert_eq!(again.usage.account.id, 2);
        assert_eq!(hits.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn server_errors_fail_over_but_client_errors_do_not() {
        let hits = Arc::new(AtomicUsize::new(0));
        let svc = service(fake_upstream(hits.clone()).await, &["boom", "good"]);
        let response = svc.send(&json!({}), "s", &[]).await.ok().unwrap();
        assert_eq!(response.usage.account.id, 2);
        assert_eq!(svc.store.get(1).unwrap().stats.error_requests, 1);

        let hits = Arc::new(AtomicUsize::new(0));
        let svc = service(fake_upstream(hits.clone()).await, &["bad-request", "good"]);
        match svc.send(&json!({}), "s", &[]).await {
            Err(SendError::Rejected { status, body }) => {
                assert_eq!(status, StatusCode::BAD_REQUEST);
                assert!(body.contains("unsupported model"));
            }
            _ => panic!("400 应原样返回而不是换账号"),
        }
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        // 单次 400 只计一次失败，不能被 send / send_via 重复落账
        let stats = svc.store.get(1).unwrap().stats;
        assert_eq!(stats.error_requests, 1);
        assert_eq!(stats.today_requests, 1);
    }

    #[tokio::test]
    async fn exhausted_pool_reports_last_failure_or_no_account() {
        let hits = Arc::new(AtomicUsize::new(0));
        let svc = service(fake_upstream(hits.clone()).await, &["bad"]);
        assert!(matches!(
            svc.send(&json!({}), "s", &[]).await,
            Err(SendError::Rejected {
                status: StatusCode::TOO_MANY_REQUESTS,
                ..
            })
        ));
        // 唯一账号已在冷却，下一次直接无可用账号，不再打上游
        assert!(matches!(
            svc.send(&json!({}), "s", &[]).await,
            Err(SendError::NoAccount)
        ));
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn account_models_union_only_enabled_and_routable_models() {
        let base = fake_upstream(Arc::new(AtomicUsize::new(0))).await;
        let svc = service(base, &["one", "two", "bad", "invalid"]);
        let result = svc.account_models(None).await;
        assert_eq!((result.succeeded, result.failed), (2, 2));
        let ids: Vec<_> = result.data.iter().map(|m| m.model.id.as_str()).collect();
        assert_eq!(ids, ["gpt-6.3-astra", "gpt-5.5"]);
        svc.store.update(2, |a| a.disabled = true);
        let result = svc.account_models(None).await;
        assert_eq!((result.succeeded, result.failed), (1, 2));
        assert_eq!(result.data.len(), 1);
        assert_eq!(result.data[0].model.id, "gpt-5.5");
    }

    #[tokio::test]
    async fn account_models_distinguishes_empty_failure_and_no_accounts() {
        let base = fake_upstream(Arc::new(AtomicUsize::new(0))).await;
        let svc = service(base, &["empty", "bad"]);
        let result = svc.account_models(None).await;
        assert_eq!((result.succeeded, result.failed), (1, 1));
        assert!(result.data.is_empty());
        svc.store.update(1, |a| a.disabled = true);
        let result = svc.account_models(None).await;
        assert_eq!((result.succeeded, result.failed), (0, 1));
        assert!(result.data.is_empty());
        svc.store.update(2, |a| a.disabled = true);
        let result = svc.account_models(None).await;
        assert_eq!((result.succeeded, result.failed), (0, 0));
        assert!(result.data.is_empty());
    }

    #[tokio::test]
    async fn usage_probe_updates_quota_and_flags_rejected_tokens() {
        let svc = service(
            fake_upstream(Arc::new(AtomicUsize::new(0))).await,
            &["good", "stale"],
        );
        let probed = svc.refresh_usage(1).await.unwrap();
        assert_eq!(probed.plan_type, "pro");
        assert_eq!(
            (probed.usage.percent_5h, probed.usage.percent_7d),
            (Some(25.0), Some(50.0))
        );
        assert!(probed.usage.updated_at.is_some());

        // 只有 access_token 的账号被拒后无法续期，直接标记为未授权
        assert!(svc.refresh_usage(2).await.is_err());
        assert_eq!(svc.store.get(2).unwrap().status(), "unauthorized");
        assert!(svc.refresh_usage(99).await.is_err());
    }
}
