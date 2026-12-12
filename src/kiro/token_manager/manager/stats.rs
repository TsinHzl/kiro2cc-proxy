//! 凭据统计持久化：stats.json 防抖写入、缓存目录与统计文件路径管理。
use super::super::entry::{CredentialEntry, DisabledReason, HealthStatus, StatsEntry};
use super::super::types::{ManagerState, MultiTokenManager, STATS_SAVE_DEBOUNCE};
use crate::common::fs::atomic_write;
use crate::kiro::model::credentials::KiroCredentials;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration as StdDuration, Instant};

impl MultiTokenManager {
    /// 按源文件的单对象或数组格式保存账号；没有配置路径时返回 Ok(false)。
    pub(crate) fn persist_credentials(&self) -> anyhow::Result<bool> {
        use anyhow::Context;

        let path = match &self.credentials_path {
            Some(p) => p.clone(),
            None => return Ok(false),
        };

        // 严格锁序：persist_lock -> entries，保证采集快照与落盘原子串行，
        // 避免并发写时旧快照覆盖新轮换出来的 refreshToken。
        crate::common::fs::run_blocking_io(|| {
            let _guard = self.persist_lock.lock();
            let do_write = || -> anyhow::Result<()> {
                let credentials: Vec<KiroCredentials> = {
                    let entries = self.entries.lock();
                    entries
                        .iter()
                        .map(|e| {
                            let mut cred = e.credentials.clone();
                            cred.canonicalize_auth_method();
                            // 仅把「手动禁用」同步到配置文件——它是用户的显式意图，必须长期生效。
                            // 额度耗尽/连续失败属于运行时自动判定，写入这里会在重启后（若 stats
                            // 缓存缺失）被当成手动禁用，从而绕过所有自愈逻辑把账号永久钉死。
                            cred.disabled =
                                e.disabled && e.disabled_reason == Some(DisabledReason::Manual);
                            cred
                        })
                        .collect()
                };

                // 单账号格式（credentials.json 原为单对象）时保持单对象形状回写，避免把用户
                // 原本的单对象文件强行转成数组；账号被删光清空后没有形状可保持，回退为数组
                // （加载时仍可正确解析为空多账号格式）。
                let json =
                    if !self.is_multiple_format.load(Ordering::Relaxed) && credentials.len() == 1 {
                        serde_json::to_string_pretty(&credentials[0]).context("序列化账号失败")?
                    } else {
                        serde_json::to_string_pretty(&credentials).context("序列化账号失败")?
                    };

                if let Err(e) = atomic_write(&path, json.as_bytes()) {
                    let detail = format!(
                        "回写账号文件失败: path={:?}, credentials_count={}, json_bytes={}, os_error={:?}",
                        path,
                        credentials.len(),
                        json.len(),
                        e
                    );
                    tracing::error!("{}", detail);
                    anyhow::bail!(detail);
                }
                Ok(())
            };

            let result = do_write();
            self.credentials_save_pending
                .store(result.is_err(), Ordering::Release);
            result
        })?;

        tracing::debug!("已回写账号到文件（已 fsync）: {:?}", path);
        Ok(true)
    }

    /// Retry the local snapshot without repeating an upstream token rotation.
    pub fn flush_pending_credentials(&self) -> anyhow::Result<bool> {
        if self.credentials_save_pending.load(Ordering::Acquire) {
            self.persist_credentials()
        } else {
            Ok(false)
        }
    }
}

impl ManagerState {
    /// 获取缓存目录（账号文件所在目录）
    pub fn cache_dir(&self) -> Option<PathBuf> {
        self.credentials_path
            .as_ref()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
    }

    /// 统计数据文件路径
    pub(crate) fn stats_path(&self) -> Option<PathBuf> {
        self.cache_dir().map(|d| d.join("kiro_stats.json"))
    }
}

impl MultiTokenManager {
    /// 历史最大账号 ID 计数器文件路径
    ///
    /// 与 credentials.json 同目录持久化，独立于账号列表本身，确保账号被删除后
    /// 该文件仍保留曾经分配过的最大 ID，防止下次新增账号时复用已删除账号的 ID
    /// （复用会导致新账号在 usage/failure/throttle 日志中"继承"旧账号的历史记录）。
    fn id_counter_path(&self) -> Option<PathBuf> {
        self.cache_dir().map(|d| d.join("kiro_id_counter.json"))
    }

    /// 从指定 credentials 文件路径推算出的缓存目录中加载历史最大 ID 计数器（静态版本，
    /// 供 `new()` 在实例构造前调用）
    pub(crate) fn load_id_counter_from_path(credentials_path: Option<&Path>) -> u64 {
        let Some(dir) = credentials_path.and_then(|p| p.parent()) else {
            return 0;
        };
        let path = dir.join("kiro_id_counter.json");
        let Ok(content) = std::fs::read_to_string(&path) else {
            return 0;
        };
        #[derive(Deserialize)]
        struct IdCounterFile {
            #[serde(rename = "maxId")]
            max_id: u64,
        }
        serde_json::from_str::<IdCounterFile>(&content)
            .map(|c| c.max_id)
            .unwrap_or(0)
    }

    /// 将当前历史最大 ID 计数器持久化到磁盘（写入不小于 `min_value` 的值）
    ///
    /// 锁内重新读取磁盘现有值并与 `min_value`、内存计数器三者取最大值再写入，避免并发
    /// 调用时较大值先落盘、较小值后落盘将其覆盖——否则进程在该窗口内崩溃重启，会从磁盘
    /// 读到被覆盖的较小值，削弱计数器的单调性保证（进而可能复用已分配过的 ID）。
    ///
    /// 磁盘 IO（`atomic_write` 含 `fsync`）是同步阻塞调用；若当前处于 tokio 运行时上下文中
    /// （如从 `add_credential` 等 async 方法调用），需通过 `block_in_place` 转交给阻塞线程池
    /// 执行，避免阻塞 tokio worker 线程影响其他请求的调度。
    pub(crate) fn save_id_counter_at_least(&self, min_value: u64) {
        let Some(path) = self.id_counter_path() else {
            return;
        };
        let credentials_path = self.credentials_path.clone();
        let do_write = || {
            let _guard = self.persist_lock.lock();
            let in_memory = self.next_id_counter.load(Ordering::Relaxed);
            let on_disk = Self::load_id_counter_from_path(credentials_path.as_deref());
            let target = on_disk.max(min_value).max(in_memory);
            let json = serde_json::json!({ "maxId": target }).to_string();
            atomic_write(&path, json.as_bytes())
        };

        let result = crate::common::fs::run_blocking_io(do_write);
        if let Err(e) = result {
            tracing::warn!("保存账号 ID 计数器失败: {}", e);
        }
    }

    /// 分配一个新的、从未被使用过的账号 ID（线程安全，单调递增，持久化）
    pub(crate) fn allocate_new_id(&self) -> u64 {
        let new_id = self.next_id_counter.fetch_add(1, Ordering::SeqCst) + 1;
        self.save_id_counter_at_least(new_id);
        new_id
    }

    /// 从磁盘加载统计数据并应用到当前条目
    pub(crate) fn load_stats(&self) {
        let path = match self.stats_path() {
            Some(p) => p,
            None => return,
        };

        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => return, // 首次运行时文件不存在
        };

        let stats: HashMap<String, StatsEntry> = match serde_json::from_str(&content) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("解析统计缓存失败，将忽略: {}", e);
                return;
            }
        };

        let mut entries = self.entries.lock();
        for entry in entries.iter_mut() {
            if let Some(s) = stats.get(&entry.id.to_string()) {
                entry.success_count = s.success_count;
                entry.last_used_at = s.last_used_at.clone();
                entry.throttle_count = s.throttle_count;
                if let Some(ref ts) = s.last_throttled_wall {
                    entry.last_throttled_wall = ts.parse::<DateTime<Utc>>().ok();
                }
                // 恢复自动判定的禁用态。credentials.json 只承载手动禁用，因此
                // 额度耗尽/连续失败的状态由此处接管；手动禁用优先，不被覆盖。
                // quota_exhausted_at 随 disabled_reason 一起恢复，避免 Manual 账号
                // 残留一个语义不符的历史耗尽时间戳。
                if entry.disabled_reason != Some(DisabledReason::Manual)
                    && let Some(reason) = s.disabled_reason
                {
                    entry.disabled = true;
                    entry.disabled_reason = Some(reason);
                    entry.quota_exhausted_at = s
                        .quota_exhausted_at
                        .as_ref()
                        .and_then(|ts| ts.parse::<DateTime<Utc>>().ok());
                    entry.quota_reset_at = s
                        .quota_reset_at
                        .as_ref()
                        .and_then(|ts| ts.parse::<DateTime<Utc>>().ok());
                    entry.quota_reserve_fingerprint = s.quota_reserve_fingerprint.clone();
                }
            }
        }
        *self.last_stats_save_at.lock() = Some(Instant::now());
        tracing::info!("已从缓存加载 {} 条统计数据", stats.len());
    }

    pub(super) fn mark_stats_changed(&self) {
        self.stats_generation.fetch_add(1, Ordering::AcqRel);
    }

    /// Critical state transitions save immediately. Keep the generation pending on I/O errors.
    pub(super) fn save_changed_stats(&self) {
        self.mark_stats_changed();
        self.try_save_stats();
    }
}

impl ManagerState {
    pub(super) fn stats_pending(&self) -> bool {
        self.stats_flushed_generation.load(Ordering::Acquire)
            < self.stats_generation.load(Ordering::Acquire)
    }

    pub(super) fn try_save_stats(&self) {
        if let Err(e) = self.save_stats() {
            tracing::warn!("保存统计缓存失败: {e:#}");
        }
    }

    /// Serialize snapshot and write under the same lock. Only acknowledge the sampled generation.
    pub fn save_stats(&self) -> anyhow::Result<bool> {
        let Some(path) = self.stats_path() else {
            return Ok(false);
        };
        crate::common::fs::run_blocking_io(|| {
            let _guard = self.persist_lock.lock();
            let (sampled_gen, stats) = {
                let entries = self.entries.lock();
                let generation = self.stats_generation.load(Ordering::Acquire);
                let stats: HashMap<String, StatsEntry> = entries
                    .iter()
                    .map(|e| {
                        (
                            e.id.to_string(),
                            StatsEntry {
                                success_count: e.success_count,
                                last_used_at: e.last_used_at.clone(),
                                throttle_count: e.throttle_count,
                                last_throttled_wall: e.last_throttled_wall.map(|t| t.to_rfc3339()),
                                // 仅持久化自动判定的原因；Manual 由 credentials.json 承载，
                                // 写入 stats 会让手动/自动禁用无法区分
                                disabled_reason: e.disabled_reason.filter(|r| {
                                    matches!(
                                        r,
                                        DisabledReason::QuotaExceeded
                                            | DisabledReason::QuotaLimitReached
                                            | DisabledReason::TooManyFailures
                                            | DisabledReason::InvalidRefreshToken
                                            | DisabledReason::TooManyRefreshFailures
                                            | DisabledReason::ProfileArnMissing
                                    )
                                }),
                                quota_exhausted_at: e.quota_exhausted_at.map(|t| t.to_rfc3339()),
                                quota_reset_at: e.quota_reset_at.map(|t| t.to_rfc3339()),
                                quota_reserve_fingerprint: e.quota_reserve_fingerprint.clone(),
                            },
                        )
                    })
                    .collect();
                (generation, stats)
            };

            #[cfg(test)]
            AFTER_STATS_SNAPSHOT.with(|hook| {
                if let Some(hook) = hook.take() {
                    hook();
                }
            });

            let written = serde_json::to_vec_pretty(&stats)
                .map_err(anyhow::Error::from)
                .and_then(|json| atomic_write(&path, &json).map_err(anyhow::Error::from));
            let mut last = self.last_stats_save_at.lock();
            if let Err(e) = written {
                *last = None;
                return Err(e);
            }
            self.stats_flushed_generation
                .store(sampled_gen, Ordering::Release);
            // 成功落盘后无条件重置防抖起点。写盘期间并发到达的更新已被预占的槽位拦下，
            // 其代次仍处于 pending，由 `run_stats_timer` 在防抖期满后补写（停机时由
            // `save_stats` 兜底）。若此处清空 `last`，持续并发下每次落盘期间都会有新更新到达，
            // 下一个请求将立即再次全量 fsync，30 秒防抖形同虚设。
            *last = Some(Instant::now());
            Ok(true)
        })
    }
}

impl MultiTokenManager {
    /// 标记统计数据已更新，并按 debounce 策略决定是否立即落盘。
    ///
    /// 在 `last_stats_save_at` 锁内原子预占本次落盘槽位，消除每 30 秒高并发下
    /// 多请求同时判定超时而触发的 `fsync` 惊群效应。
    pub(crate) fn save_stats_debounced(&self) {
        self.mark_stats_changed();
        self.save_stats_if_due();
    }

    fn save_stats_if_due(&self) {
        if self.credentials_path.is_none() {
            return;
        }

        let should_flush = {
            let mut last = self.last_stats_save_at.lock();
            let due = match *last {
                Some(last_saved_at) => last_saved_at.elapsed() >= STATS_SAVE_DEBOUNCE,
                None => true,
            };
            if due {
                *last = Some(Instant::now());
                true
            } else {
                false
            }
        };

        if should_flush {
            self.try_save_stats();
        }
    }

    /// Service-lifetime tail flush: a quiet account can have a final debounced update
    /// or a failed write without another request to trigger the next attempt.
    pub(super) async fn run_stats_timer(
        &self,
        mut shutdown: tokio::sync::watch::Receiver<bool>,
        period: StdDuration,
    ) {
        loop {
            tokio::select! {
                biased;
                _ = shutdown.wait_for(|stop| *stop) => return,
                _ = tokio::time::sleep(period) => {
                    if let Err(e) = self.flush_pending_credentials() {
                        tracing::warn!("补写账号文件失败: {e}");
                    }
                    if self.stats_pending() {
                        self.save_stats_if_due();
                    }
                }
            }
        }
    }

    /// 根据账号条目计算健康状态
    pub(crate) fn compute_health(entry: &CredentialEntry) -> HealthStatus {
        if entry.disabled {
            return HealthStatus::Disabled;
        }

        // 认证失败（401/403）是严重问题，直接根据次数判断
        if entry.failure_count >= 3 {
            return HealthStatus::Unhealthy;
        }
        if entry.failure_count >= 2 {
            return HealthStatus::Degraded;
        }
        if entry.failure_count >= 1 {
            return HealthStatus::Warning;
        }

        // 限流判断：样本不足时默认健康，避免少量请求时误判
        let total_calls = entry.success_count + entry.throttle_count;
        if total_calls < 5 {
            return HealthStatus::Healthy;
        }

        let throttle_rate = entry.throttle_count as f64 / total_calls as f64;
        let very_recently_throttled = entry
            .last_throttled_at
            .map(|t| t.elapsed() < StdDuration::from_secs(120))
            .unwrap_or(false);
        let recently_throttled = entry
            .last_throttled_at
            .map(|t| t.elapsed() < StdDuration::from_secs(600))
            .unwrap_or(false);

        if very_recently_throttled && throttle_rate > 0.5 {
            HealthStatus::Unhealthy
        } else if recently_throttled && throttle_rate > 0.3 {
            HealthStatus::Degraded
        } else if recently_throttled && throttle_rate > 0.15 {
            HealthStatus::Warning
        } else {
            HealthStatus::Healthy
        }
    }
}

#[cfg(test)]
thread_local! {
    static AFTER_STATS_SNAPSHOT: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::config::Config;
    use std::sync::Arc;

    fn manager_on_disk() -> (PathBuf, Arc<MultiTokenManager>) {
        let dir = std::env::temp_dir().join(format!("kiro-stats-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let config_path = dir.join("config.json");
        std::fs::write(&config_path, "{}").unwrap();
        let manager = MultiTokenManager::new(
            Config::load(&config_path).unwrap(),
            vec![KiroCredentials::default()],
            None,
            Some(dir.join("credentials.json")),
            true,
        )
        .unwrap();
        (dir, Arc::new(manager))
    }

    fn saved_count(dir: &Path) -> u64 {
        let stats: HashMap<String, StatsEntry> =
            serde_json::from_slice(&std::fs::read(dir.join("kiro_stats.json")).unwrap()).unwrap();
        stats["1"].success_count
    }

    #[tokio::test]
    async fn debounced_save_retains_change_after_snapshot() {
        let (dir, manager) = manager_on_disk();
        let concurrent = manager.clone();
        AFTER_STATS_SNAPSHOT.with(|hook| {
            hook.set(Some(Box::new(move || {
                std::thread::spawn(move || concurrent.report_success(1))
                    .join()
                    .unwrap();
            })))
        });
        manager.report_success(1);
        assert_eq!(saved_count(&dir), 1);
        assert!(manager.stats_pending());
        // 防抖起点保留：期间的后续请求不会再次立即落盘
        manager.report_success(1);
        assert_eq!(saved_count(&dir), 1, "防抖期内不应重复写盘");
        // 模拟防抖期满，由定时器补写未落盘的更新
        *manager.last_stats_save_at.lock() = Instant::now().checked_sub(STATS_SAVE_DEBOUNCE);
        let (stop, shutdown) = tokio::sync::watch::channel(false);
        let timer = tokio::spawn({
            let manager = manager.clone();
            async move {
                manager
                    .run_stats_timer(shutdown, StdDuration::from_millis(5))
                    .await
            }
        });
        tokio::time::timeout(StdDuration::from_secs(2), async {
            while manager.stats_pending() {
                tokio::time::sleep(StdDuration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        stop.send(true).unwrap();
        timer.await.unwrap();
        assert_eq!(saved_count(&dir), 3);
        drop(manager);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn stats_failure_retries_next_report_on_current_thread() {
        let (dir, manager) = manager_on_disk();
        let stats = manager.stats_path().unwrap();
        std::fs::create_dir(&stats).unwrap();
        manager.report_success(1);
        assert!(manager.save_stats().is_err());
        assert!(manager.stats_pending());
        std::fs::remove_dir(&stats).unwrap();
        manager.report_success(1);
        assert!(!manager.stats_pending());
        assert_eq!(saved_count(&dir), 2);

        manager.set_load_balancing_mode("balanced".into()).unwrap();
        assert_eq!(
            Config::load(dir.join("config.json"))
                .unwrap()
                .load_balancing_mode,
            "balanced"
        );
        drop(manager);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
