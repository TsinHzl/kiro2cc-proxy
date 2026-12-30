//! MultiTokenManager 核心：构造初始化、配置读取、每凭据 RPM 上限等基础能力。
use super::super::entry::{CredentialEntry, DisabledReason, HealthStatus};
use super::super::refresh::{
    KIRO_HTTP_SHORT_TIMEOUT_SECS, RefreshThrottledError, RefreshTokenInvalidError,
    is_token_expired, is_token_expiring_soon, refresh_token_with_client,
};
use super::super::types::{
    CallContext, HTTP_CLIENT_CACHE_MAX_ENTRIES, MAX_STICKY_CACHE_ENTRIES, MultiTokenManager,
    ROTATION_BIAS_TTL, STICKY_CACHE_TTL, STICKY_THROTTLE_EVICT_THRESHOLD, StickyCacheEntry,
    TOKEN_REFRESH_COOLDOWN,
};
use std::sync::Arc;

use crate::http_client::{ProxyConfig, build_client};
use crate::kiro::machine_id;
use crate::kiro::model::credentials::KiroCredentials;
use crate::model::config::Config;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;
use tokio::sync::Mutex as TokioMutex;

#[cfg(test)]
tokio::task_local! {
    pub(super) static REFRESH_RESPONSE: (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>);
}

impl MultiTokenManager {
    /// 距离该账号上一次成功刷新 Token 已过去的时间（本进程内）。
    ///
    /// 进程启动后尚未刷新过的账号返回 `None`。仅用于诊断日志。
    pub(crate) fn last_refreshed_elapsed(&self, id: u64) -> Option<std::time::Duration> {
        self.entries
            .lock()
            .iter()
            .find(|e| e.id == id)
            .and_then(|e| e.last_refreshed_at)
            .map(|t| t.elapsed())
    }

    /// 创建多账号 Token 管理器
    ///
    /// # Arguments
    /// * `config` - 应用配置
    /// * `credentials` - 账号列表
    /// * `proxy` - 可选的代理配置
    /// * `credentials_path` - 账号文件路径（用于回写）
    /// * `is_multiple_format` - 是否为多账号格式（决定回写 JSON 形状：数组 vs 单对象，不再影响是否回写）
    #[cfg(test)]
    pub fn new(
        config: Config,
        credentials: Vec<KiroCredentials>,
        proxy: Option<ProxyConfig>,
        credentials_path: Option<PathBuf>,
        is_multiple_format: bool,
    ) -> anyhow::Result<Self> {
        Self::new_with_config_lock(
            config,
            credentials,
            proxy,
            credentials_path,
            is_multiple_format,
            Arc::default(),
        )
    }

    pub fn new_with_config_lock(
        config: Config,
        credentials: Vec<KiroCredentials>,
        proxy: Option<ProxyConfig>,
        credentials_path: Option<PathBuf>,
        is_multiple_format: bool,
        config_lock: Arc<Mutex<()>>,
    ) -> anyhow::Result<Self> {
        // 计算当前最大 ID，为没有 ID 的账号分配新 ID
        //
        // 注意：不能只看当前 credentials 列表的最大 ID —— 账号删除后其 ID 会从列表中消失，
        // 若后续新增账号仅按“当前列表最大值 + 1”分配，会复用已删除账号曾用过的 ID，
        // 导致新账号继承该 ID 下遗留的历史用量/失败/限流日志（表现为“从未使用的新账号却有历史请求记录”）。
        // 因此需要额外加载持久化的历史最大 ID 计数器，取二者较大值，确保 ID 只增不减、永不复用。
        let max_existing_id = credentials.iter().filter_map(|c| c.id).max().unwrap_or(0);
        let persisted_max_id = Self::load_id_counter_from_path(credentials_path.as_deref());
        let starting_max_id = max_existing_id.max(persisted_max_id);
        // checked_add 防御：ID 计数器逼近 u64::MAX 时报错而非静默回绕（cr-result C7）
        let mut next_id = starting_max_id
            .checked_add(1)
            .expect("credential id 计数器溢出（u64::MAX），credentials.json 异常");
        let mut has_new_ids = false;
        let mut has_new_machine_ids = false;
        let mut has_new_profile_arns = false;
        let mut has_new_created_ats = false;
        let config_ref = &config;

        let entries: Vec<CredentialEntry> = credentials
            .into_iter()
            .map(|mut cred| {
                cred.canonicalize_auth_method();
                let id = cred.id.unwrap_or_else(|| {
                    let id = next_id;
                    next_id = next_id
                        .checked_add(1)
                        .expect("credential id 计数器溢出（u64::MAX），请检查 credentials.json 中的 id 字段");
                    cred.id = Some(id);
                    has_new_ids = true;
                    id
                });
                if cred.machine_id.is_none() {
                    cred.machine_id =
                        Some(machine_id::generate_from_credentials(&cred, config_ref));
                    has_new_machine_ids = true;
                }
                // 存量账号补写添加时间：旧版 credentials.json 无此字段，
                // 首次加载时补当前时间（近似值）并落盘
                if cred.created_at.is_none() {
                    cred.created_at = Some(chrono::Utc::now().to_rfc3339());
                    has_new_created_ats = true;
                }
                // 存量账号补全：旧版本添加的 social/idc 账号可能没有 profileArn，
                // 启动加载时按账号类型补全并标记写回配置文件
                if cred.fill_missing_profile_arn() {
                    has_new_profile_arns = true;
                }
                CredentialEntry {
                    id,
                    credentials: cred.clone(),
                    failure_count: 0,
                    refresh_failure_count: 0,
                    disabled: cred.disabled, // 从配置文件读取 disabled 状态
                    // 暂定 Manual；load_stats() 会用持久化的真实原因覆盖
                    // （额度耗尽/连续失败也会被 persist_credentials 写成 disabled: true，
                    //   若在此直接认定 Manual，自愈逻辑将永远跳过它们）
                    disabled_reason: if cred.disabled {
                        Some(DisabledReason::Manual)
                    } else {
                        None
                    },
                    success_count: 0,
                    last_used_at: None,
                    throttle_count: 0,
                    last_throttled_at: None,
                    last_throttled_wall: None,
                    last_refreshed_at: None,
                    rotation_bias: 0,
                    rotation_biased_at: None,
                    quota_exhausted_at: None,
                    quota_reset_at: None,
                    quota_reserve_fingerprint: None,
                    identity_version: 0,
                }
            })
            .collect();

        // 检测重复 ID
        let mut seen_ids = std::collections::HashSet::new();
        let mut duplicate_ids = Vec::new();
        for entry in &entries {
            if !seen_ids.insert(entry.id) {
                duplicate_ids.push(entry.id);
            }
        }
        if !duplicate_ids.is_empty() {
            anyhow::bail!("检测到重复的账号 ID: {:?}", duplicate_ids);
        }

        // 选择初始账号：优先级最高（priority 最小）的账号，无账号时为 0
        let initial_id = entries
            .iter()
            .min_by_key(|e| e.credentials.priority)
            .map(|e| e.id)
            .unwrap_or(0);

        // 历史最大 ID = 本次结束后 entries 中的最大值 与 持久化计数器 的较大值。
        // 二者缺一不可：entries 为空时需兜底 starting_max_id；entries 非空但其账号
        // 均携带小于 persisted_max_id 的显式 id 时（如本次重启后仅剩 #1，但磁盘计数器
        // 已因此前存在过 #2 而记录为 2），entries.max() 本身小于 starting_max_id，
        // 仍需与其取较大值，否则会丢失磁盘上记录的历史高位 ID，导致 ID 复用。
        let final_max_id = entries
            .iter()
            .map(|e| e.id)
            .max()
            .unwrap_or(0)
            .max(starting_max_id);

        let load_balancing_mode = config.load_balancing_mode.clone();
        let cli_protocol = config.cli_protocol;
        let state = super::super::types::ManagerState {
            refresh_tasks: Mutex::new(Some(tokio::task::JoinSet::new())),
            credentials_save_pending: AtomicBool::new(false),
            config,
            config_lock,
            proxy,
            entries: Mutex::new(entries),
            current_id: Mutex::new(initial_id),
            refresh_locks: Mutex::new(HashMap::new()),
            credential_identity_lock: TokioMutex::new(()),
            credential_admin_lock: TokioMutex::new(()),
            credentials_path,
            is_multiple_format: AtomicBool::new(is_multiple_format),
            load_balancing_mode: Mutex::new(load_balancing_mode),
            last_stats_save_at: Mutex::new(None),
            stats_generation: AtomicU64::new(0),
            stats_flushed_generation: AtomicU64::new(0),
            rr_counter: AtomicU64::new(0),
            sticky_cache: Mutex::new(HashMap::new()),
            sticky_hits: AtomicU64::new(0),
            sticky_misses: AtomicU64::new(0),
            persist_lock: Mutex::new(()),
            next_id_counter: AtomicU64::new(final_max_id),
            cli_protocol: AtomicBool::new(cli_protocol),
            model_support: Mutex::new(HashMap::new()),
            model_support_refresh_lock: TokioMutex::new(()),
            http_client_cache: Mutex::new(HashMap::new()),
            balance_snapshots: Mutex::new(HashMap::new()),
            balance_refresh_locks: Mutex::new(HashMap::new()),
            balance_snapshot_seq: AtomicU64::new(0),
        };
        let manager = Self(Arc::new(state));

        // 持久化历史最大 ID 计数器（即使本次没有新增账号，也要确保计数器文件与内存一致，
        // 避免文件丢失/首次运行时缺失导致回退到仅按当前列表推算）
        manager.save_id_counter_at_least(final_max_id);

        // 如果有新分配的 ID、新生成的 machineId、补全的 profileArn 或补写的添加时间，立即持久化到配置文件
        if has_new_ids || has_new_machine_ids || has_new_profile_arns || has_new_created_ats {
            if let Err(e) = manager.persist_credentials() {
                tracing::warn!(
                    "补全账号 ID/machineId/profileArn/添加时间 后持久化失败: {}",
                    e
                );
            } else {
                tracing::info!("已补全账号 ID/machineId/profileArn/添加时间 并写回配置文件");
            }
        }

        // 加载持久化的统计数据（success_count, last_used_at, disabled_reason）
        manager.load_stats();

        // 启动校验：若 credentials.json 已清除保留规则但 stats 仍残留 QuotaLimitReached，立即清理
        manager.cleanup_stale_reserve_disables();

        // 启动即检查：跨自然月后自动恢复因额度用尽被禁用的账号
        manager.recover_expired_quota_disables();

        Ok(manager)
    }

    /// 获取配置的引用
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// 供 admin OAuth 登录使用的 HTTP Client（继承全局代理与 TLS 后端）
    pub(crate) fn oauth_http_client(&self) -> anyhow::Result<reqwest::Client> {
        let proxy = self.proxy.clone();
        self.http_client_for(proxy.as_ref())
    }

    /// 获取（或惰性创建）指定账号的 Token 刷新串行锁，允许不同账号并行刷新
    pub(crate) fn refresh_lock_for(&self, id: u64) -> Arc<TokioMutex<()>> {
        let mut locks = self.refresh_locks.lock();
        Arc::clone(
            locks
                .entry(id)
                .or_insert_with(|| Arc::new(TokioMutex::new(()))),
        )
    }

    /// 获取（或懒创建并缓存）控制面共用的 `reqwest::Client`（按有效代理隔离连接池）。
    ///
    /// 复用 Client 可保持 HTTP/2 连接池与长连接复用，避免每次控制面请求新建并立即
    /// drop Client 导致 `h2` 发送 `GoAway(NO_ERROR)` 拆链以及反复进行代理/TLS 握手。
    pub(crate) fn http_client_for(
        &self,
        proxy: Option<&ProxyConfig>,
    ) -> anyhow::Result<reqwest::Client> {
        let key = proxy.cloned();
        if let Some(client) = self.http_client_cache.lock().get(&key).cloned() {
            return Ok(client);
        }
        // 在锁外构建 TLS/连接池，避免持锁阻塞所有其它线程
        let client = build_client(proxy, KIRO_HTTP_SHORT_TIMEOUT_SECS, self.config.tls_backend)?;
        let mut cache = self.http_client_cache.lock();
        if let Some(existing) = cache.get(&key) {
            return Ok(existing.clone());
        }
        if cache.len() >= HTTP_CLIENT_CACHE_MAX_ENTRIES
            && let Some(evict) = cache
                .keys()
                .find(|k| *k != &self.proxy)
                .or_else(|| cache.keys().next())
                .cloned()
        {
            cache.remove(&evict);
        }
        cache.insert(key, client.clone());
        Ok(client)
    }

    /// Run the whole exchange (including commit and local persistence) independently
    /// of the HTTP caller. Registration and shutdown admission use the same lock.
    pub(super) async fn run_refresh<T, F>(&self, operation: F) -> anyhow::Result<T>
    where
        T: Send + 'static,
        F: Future<Output = anyhow::Result<T>> + Send + 'static,
    {
        let (reply, result) = tokio::sync::oneshot::channel();
        {
            let mut tasks = self.refresh_tasks.lock();
            let tasks = tasks
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("服务正在停机，无法刷新账号"))?;
            while let Some(done) = tasks.try_join_next() {
                if let Err(error) = done {
                    tracing::error!("令牌刷新任务异常终止: {error}");
                }
            }
            tasks.spawn(async move {
                let _ = reply.send(operation.await);
            });
        }
        result
            .await
            .map_err(|_| anyhow::anyhow!("令牌刷新任务异常终止"))?
    }

    /// Close admission before checking outstanding work. A detached model probe
    /// that has not sent its request yet can no longer start a rotation.
    pub async fn wait_inflight_refreshes(
        &self,
        timeout: std::time::Duration,
    ) -> anyhow::Result<()> {
        let Some(mut tasks) = self.refresh_tasks.lock().take() else {
            return Ok(());
        };
        let mut task_error = None;
        let drain = async {
            while let Some(result) = tasks.join_next().await {
                if let Err(error) = result {
                    task_error = Some(error);
                }
            }
        };
        if tokio::time::timeout(timeout, drain).await.is_err() {
            tasks.shutdown().await;
            anyhow::bail!("等待令牌刷新提交超时");
        }
        if let Some(error) = task_error {
            return Err(error.into());
        }
        Ok(())
    }

    /// 使用按有效代理复用的控制面 HTTP Client 刷新指定账号的 Token。
    pub(crate) async fn refresh_with_cached_client(
        &self,
        credentials: &KiroCredentials,
    ) -> anyhow::Result<KiroCredentials> {
        // An admitted admin operation may have waited for a lock before reaching the wire.
        anyhow::ensure!(
            self.refresh_tasks.lock().is_some(),
            "服务正在停机，无法刷新账号"
        );
        let proxy = credentials.effective_proxy(self.proxy.as_ref());
        let client = self.http_client_for(proxy.as_ref())?;
        refresh_token_with_client(credentials, &self.config, &client).await
    }

    /// Caller owns the per-account lock and already checked the token after acquiring it.
    pub(super) async fn rotate_account(
        &self,
        id: u64,
        current: KiroCredentials,
        guard: tokio::sync::OwnedMutexGuard<()>,
    ) -> anyhow::Result<KiroCredentials> {
        let manager = self.clone();
        #[cfg(test)]
        let mock = REFRESH_RESPONSE.try_with(Clone::clone).ok();
        self.run_refresh(async move {
            let _guard = guard;
            let request = manager.refresh_with_cached_client(&current);
            #[cfg(test)]
            let request = async {
                if let Some((sent, respond)) = mock {
                    sent.notify_one();
                    respond.notified().await;
                    Ok(KiroCredentials {
                        refresh_token: Some("rotated".into()),
                        ..current.clone()
                    })
                } else {
                    request.await
                }
            };
            let refreshed = request.await?;
            let committed = manager
                .commit_refreshed_credentials_if_identity_matches(id, &current, &refreshed)?;
            if let Err(e) = manager.persist_credentials() {
                tracing::warn!("Token 刷新后持久化失败，等待补写: {e}");
            }
            Ok(committed)
        })
        .await
    }

    /// 全局 kiro-cli 请求形态开关的当前值（运行时热切换后的值）
    pub fn cli_protocol(&self) -> bool {
        self.cli_protocol.load(Ordering::Relaxed)
    }

    /// 热切换全局 kiro-cli 请求形态开关
    pub fn set_cli_protocol(&self, value: bool) {
        self.cli_protocol.store(value, Ordering::Relaxed);
    }

    /// 查询指定账号的每分钟请求上限（0 = 不限）；账号不存在（如请求期间被删除）返回 `None`。
    pub fn max_rpm_of(&self, id: u64) -> Option<u32> {
        self.entries
            .lock()
            .iter()
            .find(|e| e.id == id)
            .map(|e| e.credentials.max_rpm)
    }

    /// 把旧版全局 maxRpmPerCredential 写入尚未设置账号级上限的账号并落盘，返回迁移的账号数。
    pub fn migrate_legacy_max_rpm(&self, legacy: u32) -> anyhow::Result<usize> {
        if legacy == 0 {
            return Ok(0);
        }
        let migrated = {
            let mut entries = self.entries.lock();
            let mut count = 0;
            for e in entries.iter_mut().filter(|e| e.credentials.max_rpm == 0) {
                e.credentials.max_rpm = legacy;
                count += 1;
            }
            count
        };
        if migrated > 0 {
            self.persist_credentials()?;
        }
        Ok(migrated)
    }

    /// 获取当前活动账号的克隆（仅测试使用）
    #[cfg(test)]
    pub fn credentials(&self) -> KiroCredentials {
        let entries = self.entries.lock();
        let current_id = *self.current_id.lock();
        entries
            .iter()
            .find(|e| e.id == current_id)
            .map(|e| e.credentials.clone())
            .unwrap_or_default()
    }

    /// 查询指定账号的 thinking adaptive 开关；账号不存在（如请求期间被删除）返回 `None`。
    pub fn thinking_adaptive_of(&self, id: u64) -> Option<bool> {
        self.entries
            .lock()
            .iter()
            .find(|e| e.id == id)
            .map(|e| e.credentials.thinking_adaptive)
    }

    /// 获取账号总数
    pub fn total_count(&self) -> usize {
        self.entries.lock().len()
    }

    /// 获取可用账号数量
    pub fn available_count(&self) -> usize {
        self.entries.lock().iter().filter(|e| !e.disabled).count()
    }

    /// `ids` 中未禁用账号的数量
    pub fn available_count_in(&self, ids: &[u64]) -> usize {
        self.entries
            .lock()
            .iter()
            .filter(|e| !e.disabled && ids.contains(&e.id))
            .count()
    }

    /// 返回当前未禁用账号的 id 列表
    pub fn credential_ids(&self) -> Vec<u64> {
        self.entries
            .lock()
            .iter()
            .filter(|e| !e.disabled)
            .map(|e| e.id)
            .collect()
    }

    /// 返回 (sticky_hits, sticky_misses) 累计计数
    pub fn sticky_metrics(&self) -> (u64, u64) {
        (
            self.sticky_hits.load(Ordering::Relaxed),
            self.sticky_misses.load(Ordering::Relaxed),
        )
    }

    /// 根据负载均衡模式选择下一个账号
    ///
    /// - priority 模式：选择优先级最高（priority 最小）的可用账号
    /// - balanced 模式：轮询选择可用账号
    ///
    /// # 参数
    /// - `model`: 可选的模型名称，用于过滤支持该模型的账号（如 opus 模型需要付费订阅）
    fn select_next_credential(
        &self,
        model: Option<&str>,
        allowed_ids: &[u64],
        excluded: &[u64],
    ) -> Option<(u64, KiroCredentials, u64)> {
        let mut entries = self.entries.lock();
        for e in entries.iter_mut() {
            if e.rotation_biased_at
                .is_some_and(|t| t.elapsed() >= ROTATION_BIAS_TTL)
            {
                e.rotation_bias = 0;
                e.rotation_biased_at = None;
            }
        }

        // 过滤可用账号
        let available: Vec<_> = entries
            .iter()
            .filter(|e| {
                if e.disabled || excluded.contains(&e.id) {
                    return false;
                }
                // 账号 ID 白名单过滤（空列表表示不限制）
                if !allowed_ids.is_empty() && !allowed_ids.contains(&e.id) {
                    return false;
                }
                // opus 模型需要检查订阅等级（Free 账号仅在上游模型列表明确包含时放行）
                if !self.tier_allows_model(e.id, &e.credentials, model) {
                    return false;
                }
                true
            })
            .collect();

        // 按账号实际可用模型过滤（探测结果未知时不排除，详见 prefer_model_supporters）
        let available = self.prefer_model_supporters(available, model);

        if available.is_empty() {
            return None;
        }

        // 优先选择健康状态不为 Unhealthy 的账号；全部不健康时才 fallback 避免完全不可用
        let preferred: Vec<_> = available
            .iter()
            .filter(|e| Self::compute_health(e) != HealthStatus::Unhealthy)
            .copied()
            .collect();
        let pool: &[&CredentialEntry] = if preferred.is_empty() {
            &available
        } else {
            &preferred
        };

        let mode = self.load_balancing_mode.lock().clone();
        let mode = mode.as_str();

        match mode {
            "balanced" => {
                // Round-Robin + rotation_bias：优先选 bias 最小的子集，再 round-robin
                let min_bias = pool.iter().map(|e| e.rotation_bias).min().unwrap_or(0);
                let low_bias: Vec<&CredentialEntry> = pool
                    .iter()
                    .filter(|e| e.rotation_bias == min_bias)
                    .copied()
                    .collect();
                let idx = self.rr_counter.fetch_add(1, Ordering::Relaxed) as usize;
                let entry = low_bias[idx % low_bias.len()];
                Some((entry.id, entry.credentials.clone(), entry.identity_version))
            }
            _ => {
                // priority 模式：同优先级内按 rotation_bias 排序后 round-robin
                let min_priority = pool.iter().map(|e| e.credentials.priority).min()?;
                let top_tier: Vec<&CredentialEntry> = pool
                    .iter()
                    .filter(|e| e.credentials.priority == min_priority)
                    .copied()
                    .collect();
                if top_tier.len() == 1 {
                    Some((
                        top_tier[0].id,
                        top_tier[0].credentials.clone(),
                        top_tier[0].identity_version,
                    ))
                } else {
                    let min_bias = top_tier.iter().map(|e| e.rotation_bias).min().unwrap_or(0);
                    let low_bias: Vec<&CredentialEntry> = top_tier
                        .iter()
                        .filter(|e| e.rotation_bias == min_bias)
                        .copied()
                        .collect();
                    let idx = self.rr_counter.fetch_add(1, Ordering::Relaxed) as usize;
                    let entry = low_bias[idx % low_bias.len()];
                    Some((entry.id, entry.credentials.clone(), entry.identity_version))
                }
            }
        }
    }

    /// 获取 API 调用上下文
    ///
    /// 返回绑定了 id、credentials 和 token 的调用上下文
    /// 确保整个 API 调用过程中使用一致的账号信息
    ///
    /// 如果 Token 过期或即将过期，会自动刷新
    /// Token 刷新失败时会尝试下一个可用账号（不计入失败次数）
    ///
    /// # 参数
    /// - `model`: 可选的模型名称，用于过滤支持该模型的账号（如 opus 模型需要付费订阅）
    pub async fn acquire_context(&self, model: Option<&str>) -> anyhow::Result<CallContext> {
        self.acquire_global(model, &mut Vec::new()).await
    }

    async fn acquire_global(
        &self,
        model: Option<&str>,
        throttled_ids: &mut Vec<u64>,
    ) -> anyhow::Result<CallContext> {
        // 跨自然月后，额度已重置，先把此前判定耗尽的账号放回可用池
        self.recover_expired_quota_disables();

        let total = self.total_count();
        let mut tried_count = 0;

        loop {
            if tried_count >= total {
                // 统一走 describe_unavailable，确保全局池首次全部触线/耗尽时也能携带
                // QUOTA_EXHAUSTED_ALL_MARKER 正确映射为 HTTP 402
                if self.available_count() == 0 {
                    return Err(self.selection_error(model, &[]));
                }
                anyhow::bail!(
                    "所有账号均无法获取有效 Token（可用: {}/{}）",
                    self.available_count(),
                    total
                );
            }

            let (id, credentials, captured_ver) = {
                let is_balanced = self.load_balancing_mode.lock().as_str() == "balanced";

                // balanced 模式：每次请求都轮询选择，不固定 current_id
                // priority 模式：优先使用 current_id 指向的账号
                let current_hit = if is_balanced {
                    None
                } else {
                    let entries = self.entries.lock();
                    let current_id = *self.current_id.lock();
                    entries
                        .iter()
                        .find(|e| {
                            e.id == current_id
                                && !throttled_ids.contains(&e.id)
                                && !e.disabled
                                && Self::compute_health(e) != HealthStatus::Unhealthy
                                && self.tier_allows_model(e.id, &e.credentials, model)
                                && !self.is_known_unsupported(e.id, model)
                        })
                        .map(|e| (e.id, e.credentials.clone(), e.identity_version))
                };

                if let Some(hit) = current_hit {
                    hit
                } else {
                    // 当前账号不可用或 balanced 模式，根据负载均衡策略选择
                    let mut best = self.select_next_credential(model, &[], throttled_ids);

                    // 没有可用账号：如果是"自动禁用导致全灭"，做一次类似重启的自愈
                    if best.is_none() && throttled_ids.is_empty() {
                        let mut entries = self.entries.lock();
                        if entries.iter().any(|e| {
                            e.disabled
                                && matches!(
                                    e.disabled_reason,
                                    Some(DisabledReason::TooManyFailures)
                                        | Some(DisabledReason::TooManyRefreshFailures)
                                )
                        }) {
                            tracing::warn!(
                                "所有账号均已被自动禁用，执行自愈：重置失败计数并重新启用（等价于重启）"
                            );
                            for e in entries.iter_mut() {
                                match e.disabled_reason {
                                    Some(DisabledReason::TooManyFailures) => {
                                        e.disabled = false;
                                        e.disabled_reason = None;
                                        e.failure_count = 0;
                                    }
                                    Some(DisabledReason::TooManyRefreshFailures) => {
                                        e.disabled = false;
                                        e.disabled_reason = None;
                                        e.refresh_failure_count = 0;
                                    }
                                    _ => {}
                                }
                            }
                            drop(entries);
                            // 落盘清除的禁用原因，否则重启后 load_stats 会让禁用态复活
                            self.save_changed_stats();
                            best = self.select_next_credential(model, &[], throttled_ids);
                        }
                    }

                    if let Some((new_id, new_creds, new_ver)) = best {
                        // 更新 current_id
                        let mut current_id = self.current_id.lock();
                        *current_id = new_id;
                        (new_id, new_creds, new_ver)
                    } else {
                        // describe_unavailable 内部会获取 entries 锁，
                        // 因此必须在任何 entries 锁作用域之外调用，否则死锁
                        return Err(self.selection_error(model, &[]));
                    }
                }
            };

            // 尝试获取/刷新 Token（传入同一次加锁捕获的 captured_ver，避免选号后换凭据导致旧 token 绑到新版本）
            match self.try_ensure_token(id, &credentials, captured_ver).await {
                Ok(ctx) => {
                    if !self.ensure_within_reserve(id, ctx.identity_version).await {
                        tried_count += 1;
                        continue;
                    }
                    return Ok(ctx);
                }
                Err(e) => {
                    tracing::warn!("账号 #{} Token 刷新失败，尝试下一个账号: {}", id, e);

                    if e.downcast_ref::<RefreshTokenInvalidError>().is_some() {
                        self.report_refresh_token_invalid(id);
                    } else if e.downcast_ref::<RefreshThrottledError>().is_none() {
                        self.report_refresh_failure(id);
                    } else {
                        throttled_ids.push(id);
                    }

                    // 切换到下一个优先级的账号
                    self.switch_to_next_by_priority(throttled_ids);
                    tried_count += 1;
                }
            }
        }
    }

    /// 带账号 ID 白名单的调用上下文获取
    ///
    /// 与 acquire_context 逻辑相同，但只在 allowed_ids 指定的账号中选择。
    /// 白名单内所有账号均不可用时直接返回错误，不回退到全局池。
    pub async fn acquire_context_filtered(
        &self,
        model: Option<&str>,
        allowed_ids: &[u64],
    ) -> anyhow::Result<CallContext> {
        self.acquire_scoped(model, allowed_ids, &mut Vec::new())
            .await
    }

    async fn acquire_scoped(
        &self,
        model: Option<&str>,
        allowed_ids: &[u64],
        throttled_ids: &mut Vec<u64>,
    ) -> anyhow::Result<CallContext> {
        if allowed_ids.is_empty() {
            return self.acquire_global(model, throttled_ids).await;
        }

        // 跨自然月后，额度已重置，先把此前判定耗尽的账号放回可用池
        self.recover_expired_quota_disables();

        let mut tried_ids: Vec<u64> = Vec::new();

        loop {
            if tried_ids.len() >= allowed_ids.len() {
                return Err(self.selection_error(model, allowed_ids));
            }

            // 从白名单中排除已尝试过的账号
            let effective_ids: Vec<u64> = allowed_ids
                .iter()
                .filter(|id| !tried_ids.contains(id))
                .copied()
                .collect();

            if effective_ids.is_empty() {
                return Err(self.selection_error(model, allowed_ids));
            }
            let (id, credentials, captured_ver) = {
                match self.select_next_credential(model, &effective_ids, throttled_ids) {
                    Some((new_id, new_creds, new_ver)) => (new_id, new_creds, new_ver),
                    None => {
                        return Err(self.selection_error(model, allowed_ids));
                    }
                }
            };

            match self.try_ensure_token(id, &credentials, captured_ver).await {
                Ok(ctx) => {
                    if !self.ensure_within_reserve(id, ctx.identity_version).await {
                        tried_ids.push(id);
                        continue;
                    }
                    return Ok(ctx);
                }
                Err(e) => {
                    tracing::warn!("绑定账号 #{} Token 刷新失败，尝试下一个: {}", id, e);

                    if e.downcast_ref::<RefreshTokenInvalidError>().is_some() {
                        self.report_refresh_token_invalid(id);
                    } else if e.downcast_ref::<RefreshThrottledError>().is_none() {
                        self.report_refresh_failure(id);
                    } else {
                        throttled_ids.push(id);
                    }

                    tried_ids.push(id);
                }
            }
        }
    }

    /// 在排除 `avoid_ids` 的前提下选账号
    ///
    /// 用于同一请求内的重试：绑定账号刚被限流时换个账号完成本次调用。
    /// 排除后无账号可用时回退到不排除的选择逻辑，保证不会因避让而彻底失败。
    async fn acquire_context_avoiding(
        &self,
        model: Option<&str>,
        allowed_ids: &[u64],
        avoid_ids: &[u64],
        throttled_ids: &mut Vec<u64>,
    ) -> anyhow::Result<CallContext> {
        let base_ids: Vec<u64> = if allowed_ids.is_empty() {
            self.entries.lock().iter().map(|e| e.id).collect()
        } else {
            allowed_ids.to_vec()
        };
        let remaining: Vec<u64> = base_ids
            .iter()
            .filter(|id| !avoid_ids.contains(id))
            .copied()
            .collect();

        if !remaining.is_empty()
            && let Ok(ctx) = self.acquire_scoped(model, &remaining, throttled_ids).await
        {
            return Ok(ctx);
        }
        // 端点避让允许回退，但本轮刷新已被限流的账号仍须排除。
        self.acquire_scoped(model, allowed_ids, throttled_ids).await
    }

    /// 基于 agentContinuationId 的 sticky 路由
    ///
    /// 同一会话优先路由到缓存中的同一账号，保证 Kiro prompt cache 命中率。
    /// 缓存条目 TTL 60 分钟（每次命中续期），不健康时自动驱逐并重选。
    ///
    /// `avoid_ids` 是本次请求内已经限流过的账号：绑定命中这些账号时跳过复用改选其它
    /// 账号，但**不删除绑定关系**，下一次请求仍可回到原账号继续命中 prompt cache。
    pub async fn acquire_context_sticky(
        &self,
        model: Option<&str>,
        allowed_ids: &[u64],
        continuation_id: Option<&str>,
        avoid_ids: &[u64],
    ) -> anyhow::Result<CallContext> {
        let mut throttled_ids = Vec::new();
        let Some(cid) = continuation_id else {
            // 新会话无 continuation_id 是正常流程，不计入 miss；但若本次请求内已有避让列表，
            // 仍需尊重 avoid_ids 以免重试时反复打回刚限流的同一账号。
            return if avoid_ids.is_empty() {
                self.acquire_context_filtered(model, allowed_ids).await
            } else {
                self.acquire_context_avoiding(model, allowed_ids, avoid_ids, &mut throttled_ids)
                    .await
            };
        };

        // 绑定是否指向本次请求内已限流的账号：决定后续是否保留绑定
        let bound_to_avoided = {
            let cache = self.sticky_cache.lock();
            cache
                .get(cid)
                .is_some_and(|e| avoid_ids.contains(&e.credential_id))
        };

        // 步骤 ①②：从 sticky_cache 查找，验证 TTL + 健康状态
        let cached = {
            let cache = self.sticky_cache.lock();
            if let Some(entry) = cache.get(cid) {
                if entry.inserted_at.elapsed() < STICKY_CACHE_TTL {
                    // TTL 未过期，检查账号健康状态
                    let entries = self.entries.lock();
                    // 健康度门槛：仅 Unhealthy/Disabled 才放弃绑定。
                    // Degraded/Warning 表示账号近期有限流但仍可服务，此时保留绑定
                    // 更有利于 prompt cache 命中；真正不可用时下面的调用链会重选。
                    entries
                        .iter()
                        .find(|e| {
                            e.id == entry.credential_id
                                && !avoid_ids.contains(&e.id)
                                && !e.disabled
                                && !matches!(
                                    Self::compute_health(e),
                                    HealthStatus::Unhealthy | HealthStatus::Disabled
                                )
                                && (allowed_ids.is_empty() || allowed_ids.contains(&e.id))
                                && self.tier_allows_model(e.id, &e.credentials, model)
                                && !self.is_known_unsupported(e.id, model)
                        })
                        .map(|e| (e.id, e.credentials.clone(), e.identity_version))
                } else {
                    None
                }
            } else {
                None
            }
        };

        // 步骤 ③：尝试使用缓存账号
        if let Some((id, credentials, captured_ver)) = cached {
            match self.try_ensure_token(id, &credentials, captured_ver).await {
                Ok(ctx) => {
                    if !self.ensure_within_reserve(id, ctx.identity_version).await {
                        self.sticky_cache.lock().remove(cid);
                        self.sticky_misses.fetch_add(1, Ordering::Relaxed);
                    } else {
                        // 命中成功，续期（直接 get_mut 避免热路径分配 String）
                        self.sticky_hits.fetch_add(1, Ordering::Relaxed);
                        if let Some(e) = self.sticky_cache.lock().get_mut(cid) {
                            e.inserted_at = Instant::now();
                            // 成功命中说明该账号仍可承载此会话，清零连续限流计数
                            e.consecutive_throttles = 0;
                        }
                        return Ok(ctx);
                    }
                }
                Err(e) => {
                    tracing::warn!(
                        "sticky cache 账号 #{} token 刷新失败，驱逐并重选: {}",
                        id,
                        e
                    );

                    if e.downcast_ref::<RefreshTokenInvalidError>().is_some() {
                        self.report_refresh_token_invalid(id);
                    } else if e.downcast_ref::<RefreshThrottledError>().is_none() {
                        self.report_refresh_failure(id);
                    } else {
                        throttled_ids.push(id);
                    }

                    self.sticky_cache.lock().remove(cid);
                    self.sticky_misses.fetch_add(1, Ordering::Relaxed);
                }
            }
        } else if bound_to_avoided {
            // 本次请求内该账号已限流：换账号完成这次调用，但保留绑定关系，
            // 让后续请求仍能回到原账号命中 prompt cache。不计 miss，避免稀释掉线率。
        } else {
            // TTL 过期或不健康，清理旧条目
            self.sticky_cache.lock().remove(cid);
            self.sticky_misses.fetch_add(1, Ordering::Relaxed);
        }

        // 步骤 ④：走原有选择逻辑（排除本次请求内已限流的账号）
        let ctx = if avoid_ids.is_empty() {
            self.acquire_scoped(model, allowed_ids, &mut throttled_ids)
                .await?
        } else {
            self.acquire_context_avoiding(model, allowed_ids, avoid_ids, &mut throttled_ids)
                .await?
        };

        // 步骤 ⑤⑥：写入 sticky_cache，懒惰 GC
        {
            let mut cache = self.sticky_cache.lock();
            // 绑定仍指向本次请求内被避让的账号时保留原绑定，不要改写为临时替补账号
            if !bound_to_avoided {
                cache.insert(
                    cid.to_string(),
                    StickyCacheEntry {
                        credential_id: ctx.id,
                        inserted_at: Instant::now(),
                        consecutive_throttles: 0,
                    },
                );
            }
            // 懒惰 GC：清理所有过期条目
            cache.retain(|_, v| v.inserted_at.elapsed() < STICKY_CACHE_TTL);
            // 容量上限防线：极端高基数 continuation_id 下淘汰最久未命中的条目
            if cache.len() > MAX_STICKY_CACHE_ENTRIES {
                // The lock spans insertion and eviction, so only one item can exceed the cap.
                if let Some(oldest_key) = cache
                    .iter()
                    .min_by_key(|(_, entry)| entry.inserted_at)
                    .map(|(key, _)| key.clone())
                {
                    cache.remove(&oldest_key);
                }
            }
        }

        Ok(ctx)
    }

    /// 记录一次 429 并按阈值决定是否解除 sticky 绑定
    ///
    /// Kiro 的 429 多为端点级瞬时限流，此时 `rotation_bias` 递增与端点桶封禁已能让
    /// 新会话避让该账号；若同时立刻解绑，长会话会反复丢失 prompt cache，触发更多
    /// 输入 token 重算，反而加剧限流。因此仅当同一会话在同一账号上连续限流达到
    /// `STICKY_THROTTLE_EVICT_THRESHOLD` 次，才认为该账号确实无法承载此会话。
    ///
    /// 返回 `true` 表示本次已解除绑定。
    pub fn report_sticky_throttled(&self, continuation_id: &str, credential_id: u64) -> bool {
        let mut cache = self.sticky_cache.lock();
        let Some(entry) = cache.get_mut(continuation_id) else {
            return false;
        };
        // 绑定已指向其它账号：本次限流与当前绑定无关，保留绑定
        if entry.credential_id != credential_id {
            return false;
        }
        entry.consecutive_throttles = entry.consecutive_throttles.saturating_add(1);
        if entry.consecutive_throttles < STICKY_THROTTLE_EVICT_THRESHOLD {
            tracing::debug!(
                "sticky 绑定保留: continuation_id={} 账号 #{} 连续限流 {}/{}",
                continuation_id,
                credential_id,
                entry.consecutive_throttles,
                STICKY_THROTTLE_EVICT_THRESHOLD
            );
            return false;
        }
        cache.remove(continuation_id);
        tracing::info!(
            "sticky 绑定已解除: continuation_id={} 账号 #{} 连续限流达到 {} 次",
            continuation_id,
            credential_id,
            STICKY_THROTTLE_EVICT_THRESHOLD
        );
        true
    }

    /// 切换到下一个优先级最高的可用账号（内部方法）
    fn switch_to_next_by_priority(&self, skip_ids: &[u64]) {
        let entries = self.entries.lock();
        let mut current_id = self.current_id.lock();

        // 选择优先级最高的未禁用账号（排除当前账号和 skip_ids）
        if let Some(entry) = entries
            .iter()
            .filter(|e| !e.disabled && e.id != *current_id && !skip_ids.contains(&e.id))
            .min_by_key(|e| e.credentials.priority)
        {
            *current_id = entry.id;
            tracing::info!(
                "已切换到账号 #{}（优先级 {}）",
                entry.id,
                entry.credentials.priority
            );
        }
    }

    /// 选择优先级最高的未禁用账号作为当前账号（内部方法）
    ///
    /// 与 `switch_to_next_by_priority` 不同，此方法不排除当前账号，
    /// 纯粹按优先级选择，用于优先级变更后立即生效
    pub(crate) fn select_highest_priority(&self) {
        let entries = self.entries.lock();
        let mut current_id = self.current_id.lock();

        // 选择优先级最高的未禁用账号（不排除当前账号）
        if let Some(best) = entries
            .iter()
            .filter(|e| !e.disabled)
            .min_by_key(|e| e.credentials.priority)
            && best.id != *current_id
        {
            tracing::info!(
                "优先级变更后切换账号: #{} -> #{}（优先级 {}）",
                *current_id,
                best.id,
                best.credentials.priority
            );
            *current_id = best.id;
        }
    }

    /// 尝试使用指定账号获取有效 Token
    ///
    /// 使用双重检查锁定模式，确保同一时间只有一个刷新操作
    ///
    /// # Arguments
    /// * `id` - 账号 ID，用于更新正确的条目
    /// * `credentials` - 账号信息
    pub(crate) async fn try_ensure_token(
        &self,
        id: u64,
        credentials: &KiroCredentials,
        captured_identity_version: u64,
    ) -> anyhow::Result<CallContext> {
        // 第一次检查（无锁）：快速判断是否需要刷新
        let needs_refresh = is_token_expired(credentials) || is_token_expiring_soon(credentials);

        let (creds, identity_version) = if needs_refresh {
            // 按账号粒度的刷新锁：同账号去重，不同账号可并发刷新
            let refresh_lock = self.refresh_lock_for(id);
            let guard = refresh_lock.lock_owned().await;

            // 第二次检查：获取锁后重新读取账号及身份版本号，因为其他请求可能已经完成刷新
            let (current_creds, current_ver) = {
                let entries = self.entries.lock();
                entries
                    .iter()
                    .find(|e| e.id == id)
                    .map(|e| (e.credentials.clone(), e.identity_version))
                    .ok_or_else(|| anyhow::anyhow!("账号 #{} 不存在", id))?
            };

            if is_token_expired(&current_creds) || is_token_expiring_soon(&current_creds) {
                // 冷却期检查：仅对"即将过期"生效，已过期必须立即刷新
                let skip_for_cooldown = !is_token_expired(&current_creds) && {
                    let entries = self.entries.lock();
                    entries
                        .iter()
                        .find(|e| e.id == id)
                        .and_then(|e| e.last_refreshed_at)
                        .map(|t| t.elapsed() < TOKEN_REFRESH_COOLDOWN)
                        .unwrap_or(false)
                };
                if skip_for_cooldown {
                    tracing::debug!("Token 即将过期但在冷却期内（30s），跳过刷新");
                    (current_creds, current_ver)
                } else {
                    // 确实需要刷新
                    let refresh_started = Instant::now();
                    let refresh_result = self.rotate_account(id, current_creds, guard).await;
                    let refreshed_creds = match refresh_result {
                        Ok(creds) => {
                            tracing::info!(
                                "[TOKEN-REFRESH] credential={} ok elapsed_ms={} auth_method={} expires_at={}",
                                id,
                                refresh_started.elapsed().as_millis(),
                                creds.auth_method.as_deref().unwrap_or("social"),
                                creds.expires_at.as_deref().unwrap_or("-")
                            );
                            creds
                        }
                        Err(e) => {
                            tracing::warn!(
                                "[TOKEN-REFRESH] credential={} failed elapsed_ms={}",
                                id,
                                refresh_started.elapsed().as_millis()
                            );
                            return Err(e);
                        }
                    };

                    if is_token_expired(&refreshed_creds) {
                        anyhow::bail!("刷新后的 Token 仍然无效或已过期");
                    }

                    (refreshed_creds, current_ver)
                }
            } else {
                // 其他请求已经完成刷新，直接使用新账号
                tracing::debug!("Token 已被其他请求刷新，跳过刷新");
                (current_creds, current_ver)
            }
        } else {
            // 直接沿用选号同一次加锁时捕获的 captured_identity_version，
            // 绝不再二次加锁读取新版本，避免旧 token 被绑定到已更换的新身份
            (credentials.clone(), captured_identity_version)
        };

        let token = creds
            .access_token
            .clone()
            .ok_or_else(|| anyhow::anyhow!("没有可用的 accessToken"))?;

        Ok(CallContext {
            id,
            identity_version,
            credentials: creds,
            token,
        })
    }
}
