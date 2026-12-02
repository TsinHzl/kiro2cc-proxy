//! 账号级保留额度保护（Reserve Floor）：
//! - 支持按当前套餐总额百分比保留（`reserve_percent`）与按固定 credits 保留（`reserve_credits`）
//! - 两者同时配置时取较大者作为生效保留底线：`floor = max(pct_floor, abs_floor)`
//! - 通过「上游 getUsageLimits 快照 + 本地 meteringEvent 增量扣减」双层追踪实时余额：
//!   - Admin 查询与调度校准共用按账号粒度的 singleflight 串行锁
//!   - 快照与每轮扣减绑定 `identity_version`（由 `CallContext` 透传）及单调 `snapshot_seq`
//!   - 同周期刷新按上游已确认增量保守对账：`preserved = (existing_delta - (new_usage - prev_usage).max(0)).max(0)`，
//!     不丢掉查询前已收到但上游尚未入账的扣减；跨周期单独切换基准
//!   - 持久化 `QuotaLimitReached` 绑定 `quota_reserve_fingerprint`，重启时规则调低或清空均可自动清理重校
//!   - 原子临界区内统一读取规则、余额与状态并提交，消除读写分离竞态

use super::super::entry::{CredentialEntry, DisabledReason};
use super::super::types::{AccountBalanceSnapshot, BalanceSnapshotState, MultiTokenManager};
use crate::kiro::model::credentials::KiroCredentials;
use crate::kiro::model::usage_limits::UsageLimitsResponse;
use chrono::{DateTime, Datelike, Duration as ChronoDuration, Utc};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tokio::sync::Mutex as TokioMutex;

/// 常规快照同步有效期（5 分钟）
const BALANCE_SNAPSHOT_TTL: Duration = Duration::from_secs(300);
/// 临近保留底线时的加密校准冷却期（60 秒）
const NEAR_FLOOR_REFRESH_COOLDOWN: Duration = Duration::from_secs(60);
/// 触发一次上游校准的本地累计消耗增量阈值（credits）
const LOCAL_DELTA_REFRESH_THRESHOLD: f64 = 20.0;
/// 判定“临近保留底线”的缓冲比例（总限额的 5%）
const NEAR_FLOOR_RATIO: f64 = 0.05;
/// 判定“临近保留底线”的绝对缓冲（50 credits）
const NEAR_FLOOR_CREDITS: f64 = 50.0;
/// 触线前做同步复核的最小间隔（避免并发请求重复打上游）
const TRIGGER_RECHECK_COOLDOWN: Duration = Duration::from_secs(30);
/// 上游余额查询瞬态失败后的退避间隔（避免持续故障时每个请求都重试打上游）
const REFRESH_FAILURE_BACKOFF: Duration = Duration::from_secs(30);
/// 上游返回已过期 `nextDateReset` 时的防抖冷却时间（避免每次请求反复解封→再封）
const EXPIRED_RESET_COOLDOWN_SECS: i64 = 10 * 60;

/// 保留底线评估决策（将临界区内的状态变更与锁外日志/落盘分离）
enum ReserveEvalOutcome {
    NoChange,
    Disabled {
        remaining: f64,
        floor: f64,
        next_info: Option<(u64, u32)>,
    },
    Recovered(String),
}

/// 计算账号的生效保留底线（credits）。
///
/// - `reserve_percent`：按当前套餐总额百分比保留，范围 `(0, 100)`，仅在 `usage_limit > 0` 时生效
/// - `reserve_credits`：按固定 credits 保留，范围 `> 0`
/// - 两者同时有效时取较大值，保证两条保留约束同时满足。
pub(crate) fn effective_reserve_floor(
    usage_limit: f64,
    reserve_percent: Option<f64>,
    reserve_credits: Option<f64>,
) -> Option<f64> {
    let pct_floor = reserve_percent
        .filter(|p| p.is_finite() && *p > 0.0 && *p < 100.0 && usage_limit > 0.0)
        .map(|p| usage_limit * p / 100.0);
    let abs_floor = reserve_credits.filter(|c| c.is_finite() && *c > 0.0);

    match (pct_floor, abs_floor) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

/// 将上游 Unix 秒时间戳转为 UTC DateTime（无效或非有限值返回 None）
fn parse_reset_timestamp(ts: Option<f64>) -> Option<DateTime<Utc>> {
    let secs = ts.filter(|v| v.is_finite() && *v > 0.0)?;
    DateTime::from_timestamp(secs as i64, 0)
}

/// 若上游返回的 `next_reset_at` 已经过去（翻周期延迟），改用冷却期避免每次请求反复解封抖动
fn effective_quota_reset_at(
    next_reset_at: Option<f64>,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    let parsed = parse_reset_timestamp(next_reset_at)?;
    if parsed <= now {
        Some(now + ChronoDuration::seconds(EXPIRED_RESET_COOLDOWN_SECS))
    } else {
        Some(parsed)
    }
}

/// 严格判定是否发生跨周期重置（同周期内上游已用量小幅回退不得误判为跨周期）：
/// 1. 明确跨重置点：新旧 `next_reset_at` 均有效且新值严格大于旧值；
/// 2. 已过旧重置点且用量回落：`prev_reset` 有效、`now_utc >= prev_reset` 且 `current_usage < prev_usage`；
/// 3. 缺失重置时间时跨 UTC 自然月：`prev_reset` 为 `None` 且上次同步的 UTC `(year, month)` 与当前不同。
fn is_cycle_rolled_over(
    prev_reset: Option<f64>,
    next_reset_at: Option<f64>,
    prev_synced_utc: Option<DateTime<Utc>>,
    now_utc: DateTime<Utc>,
    prev_usage: f64,
    current_usage: f64,
) -> bool {
    if let (Some(p), Some(n)) = (prev_reset, next_reset_at)
        && p.is_finite()
        && n.is_finite()
        && n > p
    {
        return true;
    }
    if let Some(prev_reset_dt) = parse_reset_timestamp(prev_reset) {
        return now_utc >= prev_reset_dt && current_usage < prev_usage;
    }
    if let Some(prev_dt) = prev_synced_utc {
        return (prev_dt.year(), prev_dt.month()) != (now_utc.year(), now_utc.month());
    }
    false
}

/// 计算刷新上游基准后应保留的本地未入账扣减量
fn reconcile_preserved_delta(
    existing: &AccountBalanceSnapshot,
    started_delta: f64,
    current_usage: f64,
    next_reset_at: Option<f64>,
    now_utc: DateTime<Utc>,
) -> f64 {
    match existing.state {
        BalanceSnapshotState::Known {
            current_usage: prev_usage,
            next_reset_at: prev_reset,
            ..
        } => {
            if is_cycle_rolled_over(
                prev_reset,
                next_reset_at,
                existing.synced_utc,
                now_utc,
                prev_usage,
                current_usage,
            ) {
                // 跨周期：丢弃上一周期的 started_delta，仅保留查询在途期间新产生的扣减
                (existing.local_delta_credits - started_delta).max(0.0)
            } else {
                // 同周期（含上游小幅回退）：仅抵消上游已确认入账的正增量，保留未入账及在途扣减
                let upstream_advance = (current_usage - prev_usage).max(0.0);
                (existing.local_delta_credits - upstream_advance).max(0.0)
            }
        }
        // 冷启动首次建立基准：保守保留此前已收到的本地扣减，防上游入账延迟放穿底线
        BalanceSnapshotState::Unknown => existing.local_delta_credits.max(0.0),
        BalanceSnapshotState::Unsupported => 0.0,
    }
}

/// 判断快照是否需要向上游刷新（含周期翻转、TTL、本地扣减量、临近底线与失败退避）
fn snapshot_needs_refresh(
    snap: Option<&AccountBalanceSnapshot>,
    identity_version: u64,
    credentials: &KiroCredentials,
    now_utc: DateTime<Utc>,
) -> (bool, bool) {
    let Some(s) = snap else {
        return (true, false);
    };
    if s.identity_version != identity_version {
        return (true, false);
    }

    let in_failure_backoff = s
        .last_failed_at
        .is_some_and(|t| t.elapsed() < REFRESH_FAILURE_BACKOFF);

    match s.state {
        BalanceSnapshotState::Unsupported => (false, false),
        BalanceSnapshotState::Unknown => (!in_failure_backoff, false),
        BalanceSnapshotState::Known {
            usage_limit,
            current_usage,
            next_reset_at,
        } => {
            let cycle_rolled = match parse_reset_timestamp(next_reset_at) {
                Some(r) => now_utc >= r,
                None => s
                    .synced_utc
                    .is_some_and(|dt| (dt.year(), dt.month()) != (now_utc.year(), now_utc.month())),
            };
            let remaining = (usage_limit - (current_usage + s.local_delta_credits)).max(0.0);
            let floor = effective_reserve_floor(
                usage_limit,
                credentials.reserve_percent,
                credentials.reserve_credits,
            );
            let reached = floor.is_some_and(|f| remaining <= f);

            if in_failure_backoff {
                return (false, reached);
            }
            if cycle_rolled {
                return (true, reached);
            }

            let elapsed = s
                .synced_at
                .map(|t| t.elapsed())
                .unwrap_or(BALANCE_SNAPSHOT_TTL);
            let near_floor = floor.is_some_and(|f| {
                let buffer = (usage_limit * NEAR_FLOOR_RATIO).max(NEAR_FLOOR_CREDITS);
                remaining <= f + buffer
            });

            let stale = if reached {
                elapsed >= TRIGGER_RECHECK_COOLDOWN
            } else if near_floor {
                elapsed >= NEAR_FLOOR_REFRESH_COOLDOWN
                    || s.local_delta_credits >= LOCAL_DELTA_REFRESH_THRESHOLD
            } else {
                elapsed >= BALANCE_SNAPSHOT_TTL
                    || s.local_delta_credits >= LOCAL_DELTA_REFRESH_THRESHOLD
            };
            (stale, reached)
        }
    }
}

impl MultiTokenManager {
    /// 获取（或惰性创建）指定账号的余额刷新串行锁（Admin API 与调度共享 singleflight）
    pub(crate) fn balance_refresh_lock_for(&self, id: u64) -> Arc<TokioMutex<()>> {
        let mut locks = self.balance_refresh_locks.lock();
        Arc::clone(
            locks
                .entry(id)
                .or_insert_with(|| Arc::new(TokioMutex::new(()))),
        )
    }

    /// 在已持有 `entries` 锁的临界区内原子递增凭据身份版本、移除旧快照并解除旧身份的 `QuotaLimitReached`
    /// （保留人工 `Manual` 禁用）。返回是否修改了持久化统计状态（调用方释放锁后落盘 `save_stats`）。
    pub(crate) fn bump_identity_version_in_lock(
        entry: &mut CredentialEntry,
        snapshots: &mut HashMap<u64, AccountBalanceSnapshot>,
    ) -> bool {
        entry.identity_version = entry.identity_version.saturating_add(1);
        snapshots.remove(&entry.id);
        if entry.disabled && entry.disabled_reason == Some(DisabledReason::QuotaLimitReached) {
            entry.clear_quota_disable();
            true
        } else {
            false
        }
    }

    /// 启动时校验持久化的 `QuotaLimitReached` 状态：
    /// 若 `credentials.json` 中的保留规则已清空、调低、修改（与持久化指纹不匹配，含旧版无指纹），
    /// 自动清除陈旧的保护禁用态，让下一次调度用最新规则与余额重新校准。
    pub(crate) fn cleanup_stale_reserve_disables(&self) {
        let cleared: Vec<u64> = {
            let mut entries = self.entries.lock();
            let mut snapshots = self.balance_snapshots.lock();
            let mut ids = Vec::new();
            for e in entries.iter_mut() {
                if e.disabled && e.disabled_reason == Some(DisabledReason::QuotaLimitReached) {
                    let current_fp = e.credentials.reserve_rule_fingerprint();
                    let rule_changed = current_fp.is_none()
                        || e.quota_reserve_fingerprint.as_ref() != current_fp.as_ref();
                    if rule_changed {
                        e.clear_quota_disable();
                        snapshots.remove(&e.id);
                        ids.push(e.id);
                    }
                }
            }
            ids
        };
        if !cleared.is_empty() {
            tracing::info!(
                "启动校验：清除 {} 个保留规则已变更/移除但残留 QuotaLimitReached 状态的账号: {:?}",
                cleared.len(),
                cleared
            );
            self.save_stats();
        }
    }

    /// 检查账号在当前已知快照下是否仍触达保留底线（用于手动启用前校验）。
    /// 返回 `Some((remaining, floor))` 表示仍触线。
    pub(crate) fn reserve_block_info(&self, id: u64) -> Option<(f64, f64)> {
        let entries = self.entries.lock();
        let entry = entries.iter().find(|e| e.id == id)?;
        if !entry.credentials.has_reserve_limit() {
            return None;
        }
        let snapshots = self.balance_snapshots.lock();
        let snap = snapshots.get(&id)?;
        if snap.identity_version != entry.identity_version {
            return None;
        }
        if let BalanceSnapshotState::Known {
            usage_limit,
            current_usage,
            ..
        } = snap.state
        {
            let floor = effective_reserve_floor(
                usage_limit,
                entry.credentials.reserve_percent,
                entry.credentials.reserve_credits,
            )?;
            let remaining = (usage_limit - (current_usage + snap.local_delta_credits)).max(0.0);
            if remaining <= floor {
                return Some((remaining, floor));
            }
        }
        None
    }

    /// 用上游 `getUsageLimits` 响应更新账号余额快照（带身份版本、序号与保守增量对账）。
    pub(crate) fn update_balance_snapshot_for_identity(
        &self,
        id: u64,
        expected_identity_version: u64,
        started_delta: f64,
        started_seq: u64,
        usage: &UsageLimitsResponse,
    ) {
        if usage.usage_breakdown_list.is_empty() {
            tracing::warn!(
                "账号 #{} getUsageLimits 返回空 usageBreakdownList，保留既有余额快照",
                id
            );
            return;
        }

        let usage_limit = usage.usage_limit();
        let current_usage = usage.current_usage();
        let next_reset_at = usage.resolved_next_date_reset();

        let installed = {
            let entries = self.entries.lock();
            let Some(entry) = entries.iter().find(|e| e.id == id) else {
                return;
            };
            if entry.identity_version != expected_identity_version {
                tracing::debug!(
                    "账号 #{} 身份版本已变更 ({} != {})，忽略过期余额响应",
                    id,
                    entry.identity_version,
                    expected_identity_version
                );
                return;
            }

            let now_utc = Utc::now();
            let mut snapshots = self.balance_snapshots.lock();
            let mut preserved_delta = 0.0;
            if let Some(existing) = snapshots.get(&id)
                && existing.identity_version == expected_identity_version
            {
                if existing.snapshot_seq > started_seq {
                    tracing::debug!(
                        "账号 #{} 已有更新的余额快照 (seq {} > {})，忽略乱序旧响应",
                        id,
                        existing.snapshot_seq,
                        started_seq
                    );
                    return;
                }
                preserved_delta = reconcile_preserved_delta(
                    existing,
                    started_delta,
                    current_usage,
                    next_reset_at,
                    now_utc,
                );
            }

            let new_seq = self
                .balance_snapshot_seq
                .fetch_add(1, Ordering::Relaxed)
                .wrapping_add(1);
            snapshots.insert(
                id,
                AccountBalanceSnapshot {
                    identity_version: expected_identity_version,
                    state: BalanceSnapshotState::Known {
                        usage_limit,
                        current_usage,
                        next_reset_at,
                    },
                    synced_at: Some(Instant::now()),
                    synced_utc: Some(now_utc),
                    last_failed_at: None,
                    local_delta_credits: preserved_delta,
                    snapshot_seq: new_seq,
                },
            );
            true
        };

        if installed {
            self.evaluate_reserve_for(id);
        }
    }

    /// 标记指定账号不支持上游 `getUsageLimits` 查询（带身份版本与快照序号校验，防止旧响应覆盖新 `Known` 快照）。
    pub(crate) fn mark_balance_unsupported_for_identity(
        &self,
        id: u64,
        expected_identity_version: u64,
        started_seq: u64,
    ) {
        let entries = self.entries.lock();
        let Some(entry) = entries.iter().find(|e| e.id == id) else {
            return;
        };
        if entry.identity_version != expected_identity_version {
            return;
        }
        let mut snapshots = self.balance_snapshots.lock();
        if let Some(existing) = snapshots.get(&id)
            && existing.identity_version == expected_identity_version
            && existing.snapshot_seq > started_seq
        {
            tracing::debug!(
                "账号 #{} 已有更新的余额快照 (seq {} > {})，忽略过期 Unsupported 响应",
                id,
                existing.snapshot_seq,
                started_seq
            );
            return;
        }
        let new_seq = self
            .balance_snapshot_seq
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        snapshots.insert(
            id,
            AccountBalanceSnapshot {
                identity_version: expected_identity_version,
                state: BalanceSnapshotState::Unsupported,
                synced_at: Some(Instant::now()),
                synced_utc: Some(Utc::now()),
                last_failed_at: None,
                local_delta_credits: 0.0,
                snapshot_seq: new_seq,
            },
        );
    }

    /// 记录一次瞬态余额查询失败（带身份版本与序号校验，仅写入退避时间戳，保留已有快照与待对账扣减）
    pub(crate) fn mark_balance_refresh_failed(
        &self,
        id: u64,
        expected_identity_version: u64,
        started_seq: u64,
    ) {
        let entries = self.entries.lock();
        let Some(entry) = entries.iter().find(|e| e.id == id) else {
            return;
        };
        if entry.identity_version != expected_identity_version {
            return;
        }
        let mut snapshots = self.balance_snapshots.lock();
        let now = Instant::now();
        match snapshots.get_mut(&id) {
            Some(existing) if existing.identity_version == expected_identity_version => {
                if existing.snapshot_seq > started_seq {
                    return;
                }
                existing.last_failed_at = Some(now);
            }
            _ => {
                let new_seq = self
                    .balance_snapshot_seq
                    .fetch_add(1, Ordering::Relaxed)
                    .wrapping_add(1);
                snapshots.insert(
                    id,
                    AccountBalanceSnapshot {
                        identity_version: expected_identity_version,
                        state: BalanceSnapshotState::Unknown,
                        synced_at: None,
                        synced_utc: None,
                        last_failed_at: Some(now),
                        local_delta_credits: 0.0,
                        snapshot_seq: new_seq,
                    },
                );
            }
        }
    }

    /// 记录指定账号本次请求消耗的真实 credits（带身份版本校验）。
    pub fn record_credits_used_for_identity(
        &self,
        id: u64,
        expected_identity_version: Option<u64>,
        credits: f64,
    ) {
        if !credits.is_finite() || credits <= 0.0 {
            return;
        }

        let should_evaluate = {
            let entries = self.entries.lock();
            let Some(entry) = entries.iter().find(|e| e.id == id) else {
                return;
            };
            if let Some(expected) = expected_identity_version
                && entry.identity_version != expected
            {
                tracing::debug!(
                    "账号 #{} 身份版本已变更 ({} != {})，忽略旧身份 metering 扣减 ({:.4})",
                    id,
                    entry.identity_version,
                    expected,
                    credits
                );
                return;
            }
            let cur_ver = entry.identity_version;
            let mut snapshots = self.balance_snapshots.lock();
            match snapshots.get_mut(&id) {
                Some(snap) if snap.identity_version == cur_ver => match snap.state {
                    BalanceSnapshotState::Unsupported => false,
                    BalanceSnapshotState::Known { .. } => {
                        snap.local_delta_credits += credits;
                        true
                    }
                    BalanceSnapshotState::Unknown => {
                        snap.local_delta_credits += credits;
                        false
                    }
                },
                _ => {
                    let new_seq = self
                        .balance_snapshot_seq
                        .fetch_add(1, Ordering::Relaxed)
                        .wrapping_add(1);
                    snapshots.insert(
                        id,
                        AccountBalanceSnapshot {
                            identity_version: cur_ver,
                            state: BalanceSnapshotState::Unknown,
                            synced_at: None,
                            synced_utc: None,
                            last_failed_at: None,
                            local_delta_credits: credits,
                            snapshot_seq: new_seq,
                        },
                    );
                    false
                }
            }
        };

        if should_evaluate {
            self.evaluate_reserve_for(id);
        }
    }

    /// 在同一原子临界区内评估并提交账号的保留底线状态，释放锁后再记录日志与落盘。
    /// 锁序严格遵守 `entries` -> `current_id` -> `balance_snapshots`（叶子锁）。
    pub(crate) fn evaluate_reserve_for(&self, id: u64) {
        let outcome = self.apply_reserve_evaluation_in_lock(id);
        match outcome {
            ReserveEvalOutcome::NoChange => {}
            ReserveEvalOutcome::Disabled {
                remaining,
                floor,
                next_info,
            } => {
                tracing::warn!(
                    "账号 #{} 剩余额度 ({:.2}) 已触达自定义保留底线 ({:.2})，已自动暂停使用（下个重置周期将自动恢复）",
                    id,
                    remaining,
                    floor
                );
                if let Some((next_id, next_prio)) = next_info {
                    tracing::info!("已切换到账号 #{}（优先级 {}）", next_id, next_prio);
                } else {
                    tracing::warn!("所有账号均已不可用（或已达保留底线）！");
                }
                self.save_stats();
            }
            ReserveEvalOutcome::Recovered(reason_msg) => {
                tracing::info!("账号 #{} 已自动恢复可用（{}）", id, reason_msg);
                self.save_stats();
            }
        }
    }

    fn apply_reserve_evaluation_in_lock(&self, id: u64) -> ReserveEvalOutcome {
        let mut entries = self.entries.lock();
        let mut current_id = self.current_id.lock();
        let snapshots = self.balance_snapshots.lock();

        let Some(pos) = entries.iter().position(|e| e.id == id) else {
            return ReserveEvalOutcome::NoChange;
        };

        if !entries[pos].credentials.has_reserve_limit() {
            if entries[pos].disabled
                && entries[pos].disabled_reason == Some(DisabledReason::QuotaLimitReached)
            {
                entries[pos].clear_quota_disable();
                entries[pos].failure_count = 0;
                return ReserveEvalOutcome::Recovered("已取消保留额度限制".to_string());
            }
            return ReserveEvalOutcome::NoChange;
        }

        let Some(snap) = snapshots.get(&id) else {
            return ReserveEvalOutcome::NoChange;
        };
        if snap.identity_version != entries[pos].identity_version {
            return ReserveEvalOutcome::NoChange;
        }
        let BalanceSnapshotState::Known {
            usage_limit,
            current_usage,
            next_reset_at,
        } = snap.state
        else {
            return ReserveEvalOutcome::NoChange;
        };
        let Some(floor) = effective_reserve_floor(
            usage_limit,
            entries[pos].credentials.reserve_percent,
            entries[pos].credentials.reserve_credits,
        ) else {
            return ReserveEvalOutcome::NoChange;
        };

        let remaining = (usage_limit - (current_usage + snap.local_delta_credits)).max(0.0);
        if remaining <= floor {
            if entries[pos].disabled {
                return ReserveEvalOutcome::NoChange;
            }
            let now = Utc::now();
            entries[pos].disabled = true;
            entries[pos].disabled_reason = Some(DisabledReason::QuotaLimitReached);
            entries[pos].quota_exhausted_at = Some(now);
            entries[pos].quota_reset_at = effective_quota_reset_at(next_reset_at, now);
            entries[pos].quota_reserve_fingerprint =
                entries[pos].credentials.reserve_rule_fingerprint();

            let next_info = entries
                .iter()
                .filter(|e| !e.disabled)
                .min_by_key(|e| e.credentials.priority)
                .map(|next| {
                    *current_id = next.id;
                    (next.id, next.credentials.priority)
                });
            return ReserveEvalOutcome::Disabled {
                remaining,
                floor,
                next_info,
            };
        }

        if entries[pos].disabled
            && entries[pos].disabled_reason == Some(DisabledReason::QuotaLimitReached)
        {
            entries[pos].clear_quota_disable();
            entries[pos].failure_count = 0;
            return ReserveEvalOutcome::Recovered(format!(
                "剩余额度 {:.2} 高于保留底线 {:.2}",
                remaining, floor
            ));
        }

        ReserveEvalOutcome::NoChange
    }

    /// 请求调度前检查账号是否仍可用且在保留底线之上（与 Admin API 共用按账号 singleflight）。
    ///
    /// 返回 `true` 表示允许本次调度；返回 `false` 表示已触达保留底线（已自动禁用并切号），
    /// 或在检查/等待刷新锁期间账号被禁用、删除或替换了凭据身份，
    /// 调用方应跳过该账号尝试池中下一个可用账号。
    pub(crate) async fn ensure_within_reserve(
        &self,
        id: u64,
        expected_identity_version: u64,
    ) -> bool {
        let current_credentials = {
            let entries = self.entries.lock();
            let Some(entry) = entries.iter().find(|e| e.id == id) else {
                return false;
            };
            if entry.disabled || entry.identity_version != expected_identity_version {
                return false;
            }
            if !entry.credentials.has_reserve_limit() {
                return true;
            }
            entry.credentials.clone()
        };

        let (need_refresh, currently_reached) = {
            let snapshots = self.balance_snapshots.lock();
            snapshot_needs_refresh(
                snapshots.get(&id),
                expected_identity_version,
                &current_credentials,
                Utc::now(),
            )
        };

        if need_refresh {
            if !self
                .refresh_balance_for_reserve(id, expected_identity_version)
                .await
            {
                return false;
            }
        } else if currently_reached {
            self.evaluate_reserve_for(id);
        }

        let entries = self.entries.lock();
        entries
            .iter()
            .find(|e| e.id == id)
            .is_some_and(|e| !e.disabled && e.identity_version == expected_identity_version)
    }

    /// 当前身份是否已有可用的上游基准快照（Known）
    fn has_known_baseline(&self, id: u64, identity_version: u64) -> bool {
        self.balance_snapshots.lock().get(&id).is_some_and(|s| {
            s.identity_version == identity_version
                && matches!(s.state, BalanceSnapshotState::Known { .. })
        })
    }

    async fn refresh_balance_for_reserve(&self, id: u64, expected_identity_version: u64) -> bool {
        let lock = self.balance_refresh_lock_for(id);
        let _refresh_guard = match lock.try_lock() {
            Ok(guard) => guard,
            // 已有刷新在途且本地基准可用：不排队等上游，按本地快照（含 metering 扣减）直接评估
            Err(_) if self.has_known_baseline(id, expected_identity_version) => {
                self.evaluate_reserve_for(id);
                return true;
            }
            // 无基准（冷启动 / 身份刚变更）时必须等到首次校准结果，仍同步排队
            Err(_) => {
                #[cfg(test)]
                let _ = test_hooks::BEFORE_REFRESH_LOCK_WAIT.try_with(|notify| notify.notify_one());
                lock.lock().await
            }
        };

        let (still_need, reached_after_wait, latest_seq) = {
            let entries = self.entries.lock();
            let Some(entry) = entries.iter().find(|e| e.id == id) else {
                return false;
            };
            if entry.disabled || entry.identity_version != expected_identity_version {
                return false;
            }
            if !entry.credentials.has_reserve_limit() {
                return true;
            }
            let snapshots = self.balance_snapshots.lock();
            let snap = snapshots.get(&id);
            let (stale, reached) = snapshot_needs_refresh(
                snap,
                expected_identity_version,
                &entry.credentials,
                Utc::now(),
            );
            let seq = snap
                .filter(|s| s.identity_version == expected_identity_version)
                .map(|s| s.snapshot_seq)
                .unwrap_or(0);
            (stale, reached, seq)
        };

        if still_need {
            if let Err(e) = self.get_usage_limits_for_locked(id).await
                && e.downcast_ref::<super::super::refresh::UsageLimitsUnsupportedError>()
                    .is_none()
            {
                self.mark_balance_refresh_failed(id, expected_identity_version, latest_seq);
                tracing::warn!(
                    "账号 #{} 保留额度校准查询失败，进入短暂退避并暂沿用本地状态: {}",
                    id,
                    e
                );
            }
        } else if reached_after_wait {
            self.evaluate_reserve_for(id);
        }

        true
    }
}

#[cfg(test)]
pub(crate) mod test_hooks {
    use std::sync::Arc;
    use tokio::sync::Notify;

    tokio::task_local! {
        pub(crate) static BEFORE_REFRESH_LOCK_WAIT: Arc<Notify>;
    }
}
