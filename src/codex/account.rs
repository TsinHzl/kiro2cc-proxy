// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Codex 账号数据与存储：账号字段、用量窗口、请求统计，以及落盘到 `codex_accounts.json` 的账号池。

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use chrono::{DateTime, Local, Utc};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};

use crate::common::fs::atomic_write;

/// 账号可用性（不含冷却与禁用，二者另有字段）
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountState {
    #[default]
    Active,
    /// refresh_token 已失效或上游持续返回 401，需要重新授权
    Unauthorized,
    /// 令牌刷新遇到非永久性错误
    Error,
}

/// 5h / 7d 额度窗口快照
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexUsage {
    pub percent_5h: Option<f64>,
    pub reset_5h_at: Option<DateTime<Utc>>,
    pub percent_7d: Option<f64>,
    pub reset_7d_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
    /// 账号剩余「主动重置次数」（wham/usage 的 rate_limit_reset_credits.available_count）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_reset_credits: Option<u32>,
    /// 当下「可应用」的重置次数（未触限时上游返回 0）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applicable_reset_credits: Option<u32>,
    /// 每个本地自然日（YYYY-MM-DD）最后观测到的 7d 已用百分比
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub daily_percent_7d: BTreeMap<String, f64>,
    /// 最近一次观测到 7d 窗口重置的本地日期（YYYY-MM-DD）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_day_7d: Option<String>,
    /// reset_day_7d 当天，最近一次重置前已累计的周额度用量
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pre_reset_used_7d: Option<f64>,
}

impl CodexUsage {
    /// 记录当日最新的 7d 已用百分比，并只保留最近 8 天采样
    pub fn record_daily_percent_7d(&mut self, percent: f64, now: DateTime<Utc>) {
        if !percent.is_finite() {
            return;
        }
        let today = local_date(now);
        self.daily_percent_7d.insert(today.clone(), percent);
        let cutoff = local_date(now - chrono::Duration::days(7));
        self.daily_percent_7d
            .retain(|day, _| day.as_str() >= cutoff.as_str());
        if self
            .reset_day_7d
            .as_deref()
            .is_some_and(|day| day < cutoff.as_str())
        {
            self.reset_day_7d = None;
            self.pre_reset_used_7d = None;
        }
    }

    /// 写入周窗口新快照前调用：百分比回落或已达重置时刻时，记录当日发生过重置
    pub fn note_weekly_snapshot(&mut self, percent: f64, now: DateTime<Utc>) {
        if !percent.is_finite() {
            return;
        }
        let reset_seen = self.percent_7d.is_some_and(|previous| percent < previous)
            || self.reset_7d_at.is_some_and(|reset| reset <= now);
        if reset_seen {
            let today = local_date(now);
            self.pre_reset_used_7d = self.today_used_percent_7d(&today);
            self.reset_day_7d = Some(today);
        }
        self.record_daily_percent_7d(percent, now);
    }

    /// 当日重置前的累计量加当前窗口用量；未重置时取相对最近历史快照的增量
    pub fn today_used_percent_7d(&self, today: &str) -> Option<f64> {
        let latest = *self.daily_percent_7d.get(today)?;
        if self.reset_day_7d.as_deref() == Some(today) {
            return Some(self.pre_reset_used_7d.unwrap_or_default() + latest);
        }
        let (_, previous) = self
            .daily_percent_7d
            .range(..today.to_string())
            .next_back()?;
        Some(if latest >= *previous {
            latest - *previous
        } else {
            latest
        })
    }

    /// 任一窗口已用满且重置时间在未来：账号暂时不可调度
    fn exhausted_until(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        [
            (self.percent_5h, self.reset_5h_at),
            (self.percent_7d, self.reset_7d_at),
        ]
        .into_iter()
        .filter_map(|(percent, reset)| match (percent, reset) {
            (Some(p), Some(r)) if p >= 100.0 && r > now => Some(r),
            _ => None,
        })
        .max()
    }
}

/// 请求统计（当日计数按本地日期滚动）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexStats {
    pub success_requests: u64,
    pub error_requests: u64,
    pub rate_limit_hits: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub today: String,
    pub today_requests: u64,
    pub today_tokens: u64,
}

impl CodexStats {
    fn roll_today(&mut self) {
        let today = Local::now().format("%Y-%m-%d").to_string();
        if self.today != today {
            self.today = today;
            self.today_requests = 0;
            self.today_tokens = 0;
        }
    }
}

fn local_date(now: DateTime<Utc>) -> String {
    now.with_timezone(&Local).format("%Y-%m-%d").to_string()
}

/// 持久化的 Codex 账号
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexAccount {
    pub id: u64,
    pub email: String,
    pub chatgpt_account_id: String,
    pub plan_type: String,
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
    /// 订阅到期/续费时间（wham usage 或 JWT 的 chatgpt_subscription_active_until）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_expires_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub state: AccountState,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub cooldown_until: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub last_used_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_refresh_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub usage: CodexUsage,
    #[serde(default)]
    pub stats: CodexStats,
}

impl CodexAccount {
    pub(crate) fn usage_identity(&self) -> crate::model::usage::CodexIdentity {
        crate::model::usage::CodexIdentity {
            id: self.id,
            created_at: self.created_at,
        }
    }

    pub(super) fn usage_label(&self) -> String {
        match self.email.trim() {
            "" => format!("Codex #{}", self.id),
            email => format!("Codex #{} · {email}", self.id),
        }
    }

    /// 仅有 access_token、无法续期的账号
    pub fn at_only(&self) -> bool {
        self.refresh_token.is_none()
    }

    /// 令牌是否在 `within_secs` 秒内过期（无过期时间视为不过期）
    pub fn expires_within(&self, within_secs: i64) -> bool {
        self.expires_at
            .is_some_and(|t| t <= Utc::now() + chrono::Duration::seconds(within_secs))
    }

    /// 当前不可调度到何时（冷却或额度用满）；None 表示可调度
    fn blocked_until(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let cooldown = self.cooldown_until.filter(|t| *t > now);
        [cooldown, self.usage.exhausted_until(now)]
            .into_iter()
            .flatten()
            .max()
    }

    fn schedulable(&self, now: DateTime<Utc>) -> bool {
        !self.disabled && self.state == AccountState::Active && self.blocked_until(now).is_none()
    }

    /// 对外展示的状态字符串
    pub fn status(&self) -> &'static str {
        if self.disabled {
            return "disabled";
        }
        match self.state {
            AccountState::Unauthorized => "unauthorized",
            AccountState::Error => "error",
            AccountState::Active if self.blocked_until(Utc::now()).is_some() => "rate_limited",
            AccountState::Active => "active",
        }
    }
}

/// 账号池：内存快照 + 脏标记，由后台任务与关停流程落盘
pub struct AccountStore {
    path: PathBuf,
    /// 历史最大已分配编号：删除账号不回退，避免旧 Key 绑定被新账号继承
    counter_path: PathBuf,
    accounts: RwLock<Vec<CodexAccount>>,
    next_id: AtomicU64,
    dirty: AtomicBool,
}

impl AccountStore {
    pub fn load(path: PathBuf) -> anyhow::Result<Self> {
        let accounts: Vec<CodexAccount> = match std::fs::read_to_string(&path) {
            Ok(content) if !content.trim().is_empty() => serde_json::from_str(&content)?,
            Ok(_) => Vec::new(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        let counter_path = path.with_file_name("codex_account_id_counter.json");
        let counter = std::fs::read_to_string(&counter_path)
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0);
        let live_max = accounts.iter().map(|a| a.id).max().unwrap_or(0);
        let next_id = live_max.max(counter) + 1;
        Ok(Self {
            path,
            counter_path,
            accounts: RwLock::new(accounts),
            next_id: AtomicU64::new(next_id),
            dirty: AtomicBool::new(false),
        })
    }

    pub fn list(&self) -> Vec<CodexAccount> {
        self.accounts.read().clone()
    }

    pub fn get(&self, id: u64) -> Option<CodexAccount> {
        self.accounts.read().iter().find(|a| a.id == id).cloned()
    }

    pub fn has_enabled(&self, allowed: &[u64]) -> bool {
        self.accounts
            .read()
            .iter()
            .any(|a| !a.disabled && allowed.contains(&a.id))
    }

    /// 新增账号；同一 ChatGPT 账号（account id + 邮箱）已存在时更新其令牌并返回原 ID
    pub fn upsert(&self, mut account: CodexAccount) -> CodexAccount {
        let mut accounts = self.accounts.write();
        let saved = if let Some(existing) = accounts.iter_mut().find(|a| {
            a.chatgpt_account_id == account.chatgpt_account_id && a.email == account.email
        }) {
            existing.access_token = account.access_token;
            existing.expires_at = account.expires_at;
            existing.plan_type = account.plan_type;
            if account.subscription_expires_at.is_some() {
                existing.subscription_expires_at = account.subscription_expires_at;
            }
            if account.refresh_token.is_some() {
                existing.refresh_token = account.refresh_token;
            }
            existing.state = AccountState::Active;
            existing.last_error = None;
            existing.cooldown_until = None;
            existing.last_refresh_at = Some(Utc::now());
            existing.clone()
        } else {
            account.id = self.next_id.fetch_add(1, Ordering::Relaxed);
            self.persist_counter(account.id);
            accounts.push(account.clone());
            account
        };
        self.dirty.store(true, Ordering::Release);
        saved
    }

    /// 持久化历史最大编号（先落盘再发放，删除不回退）
    fn persist_counter(&self, id: u64) {
        if let Err(e) = atomic_write(&self.counter_path, id.to_string().as_bytes()) {
            tracing::warn!(error = %e, "写入 Codex 账号编号计数器失败");
        }
    }

    /// 用存量 API Key 绑定里出现过的最大编号补齐计数器。
    /// 计数器文件首次不存在时（所有存量部署），仅凭当前账号推算会漏掉已删除账号的高位编号。
    pub fn seed_id_counter_at_least(&self, max_id: u64) {
        let _guard = self.accounts.write();
        if max_id >= self.next_id.load(Ordering::Relaxed) {
            self.next_id.store(max_id + 1, Ordering::Relaxed);
            self.persist_counter(max_id);
        }
    }

    pub fn remove(&self, id: u64) -> bool {
        let mut accounts = self.accounts.write();
        let before = accounts.len();
        accounts.retain(|a| a.id != id);
        let removed = accounts.len() != before;
        if removed {
            self.dirty.store(true, Ordering::Release);
        }
        removed
    }

    /// 在写锁内修改账号；账号不存在返回 None
    pub fn update<R>(&self, id: u64, f: impl FnOnce(&mut CodexAccount) -> R) -> Option<R> {
        let mut accounts = self.accounts.write();
        let result = accounts.iter_mut().find(|a| a.id == id).map(f);
        if result.is_some() {
            self.dirty.store(true, Ordering::Release);
        }
        result
    }

    /// 挑选下一个可调度账号：跳过 `exclude`，在其余账号里取最久未使用者（轮询）。
    /// `allowed` 非空时只在这些账号里挑（API Key 绑定），空表示不限制。
    /// 选中即刷新 `last_used_at`，并发请求因此会分散到不同账号。
    pub fn pick(&self, exclude: &HashSet<u64>, allowed: &[u64]) -> Option<CodexAccount> {
        self.pick_prefer_paid(exclude, allowed, false)
    }

    /// 生图等场景的两层选号：`preferred_only=true` 时只在非 `free` 套餐的可调度账号里挑，
    /// `false` 时放宽到全部可调度账号；`allowed` 非空时限制在指定账号 ID 集合内。
    pub(crate) fn pick_prefer_paid(
        &self,
        exclude: &HashSet<u64>,
        allowed: &[u64],
        preferred_only: bool,
    ) -> Option<CodexAccount> {
        let now = Utc::now();
        let mut accounts = self.accounts.write();
        let chosen = accounts
            .iter_mut()
            .filter(|a| {
                !exclude.contains(&a.id)
                    && (allowed.is_empty() || allowed.contains(&a.id))
                    && a.schedulable(now)
                    && (!preferred_only || !a.plan_type.eq_ignore_ascii_case("free"))
            })
            .min_by_key(|a| a.last_used_at)?;
        chosen.last_used_at = Some(now);
        self.dirty.store(true, Ordering::Release);
        Some(chosen.clone())
    }

    pub fn record_success(&self, id: u64, input_tokens: u64, output_tokens: u64) {
        self.update(id, |a| {
            a.stats.roll_today();
            a.stats.success_requests += 1;
            a.stats.input_tokens += input_tokens;
            a.stats.output_tokens += output_tokens;
            a.stats.today_requests += 1;
            a.stats.today_tokens += input_tokens + output_tokens;
        });
    }

    pub fn record_error(&self, id: u64, message: &str) {
        self.update(id, |a| {
            a.stats.roll_today();
            a.stats.error_requests += 1;
            a.stats.today_requests += 1;
            a.last_error = Some(message.to_string());
        });
    }

    pub fn flush(&self) -> anyhow::Result<()> {
        if !self.dirty.swap(false, Ordering::AcqRel) {
            return Ok(());
        }
        let content = serde_json::to_vec_pretty(&*self.accounts.read())?;
        atomic_write(&self.path, &content).inspect_err(|_| {
            self.dirty.store(true, Ordering::Release);
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(email: &str) -> CodexAccount {
        CodexAccount {
            id: 0,
            email: email.into(),
            chatgpt_account_id: format!("acct-{email}"),
            plan_type: "plus".into(),
            access_token: "at".into(),
            refresh_token: Some("rt".into()),
            expires_at: None,
            subscription_expires_at: None,
            disabled: false,
            state: AccountState::Active,
            last_error: None,
            cooldown_until: None,
            created_at: Utc::now(),
            last_used_at: None,
            last_refresh_at: None,
            usage: CodexUsage::default(),
            stats: CodexStats::default(),
        }
    }

    fn store() -> AccountStore {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        AccountStore::load(dir.join("codex_accounts.json")).unwrap()
    }

    #[test]
    fn upsert_updates_existing_identity_and_keeps_id() {
        let store = store();
        let first = store.upsert(account("a@x.com"));
        let mut again = account("a@x.com");
        again.access_token = "new".into();
        let second = store.upsert(again);
        assert_eq!(first.id, second.id);
        assert_eq!(store.list().len(), 1);
        assert_eq!(second.access_token, "new");
        assert_ne!(store.upsert(account("b@x.com")).id, first.id);
    }

    #[test]
    fn pick_rotates_through_accounts_and_honors_exclude() {
        let store = store();
        let a = store.upsert(account("a@x.com"));
        let b = store.upsert(account("b@x.com"));
        let first = store.pick(&HashSet::new(), &[]).unwrap().id;
        let second = store.pick(&HashSet::new(), &[]).unwrap().id;
        assert_ne!(first, second);
        let only = store.pick(&HashSet::from([a.id]), &[]).unwrap();
        assert_eq!(only.id, b.id);
        assert!(store.pick(&HashSet::from([a.id, b.id]), &[]).is_none());
    }

    #[test]
    fn pick_restricts_to_allowed_accounts() {
        let store = store();
        store.upsert(account("a@x.com"));
        let b = store.upsert(account("b@x.com"));
        for _ in 0..3 {
            assert_eq!(store.pick(&HashSet::new(), &[b.id]).unwrap().id, b.id);
        }
        assert!(store.pick(&HashSet::from([b.id]), &[b.id]).is_none());
    }

    #[test]
    fn pick_skips_disabled_cooling_and_exhausted_accounts() {
        let store = store();
        let disabled = store.upsert(account("d@x.com"));
        let cooling = store.upsert(account("c@x.com"));
        let exhausted = store.upsert(account("e@x.com"));
        let ok = store.upsert(account("ok@x.com"));
        store.update(disabled.id, |a| a.disabled = true);
        store.update(cooling.id, |a| {
            a.cooldown_until = Some(Utc::now() + chrono::Duration::minutes(5))
        });
        store.update(exhausted.id, |a| {
            a.usage.percent_5h = Some(100.0);
            a.usage.reset_5h_at = Some(Utc::now() + chrono::Duration::hours(1));
        });
        for _ in 0..3 {
            assert_eq!(store.pick(&HashSet::new(), &[]).unwrap().id, ok.id);
        }
        assert_eq!(store.get(exhausted.id).unwrap().status(), "rate_limited");
        // 重置时间已过的用满窗口不再阻塞
        store.update(exhausted.id, |a| {
            a.usage.reset_5h_at = Some(Utc::now() - chrono::Duration::minutes(1))
        });
        assert_eq!(store.get(exhausted.id).unwrap().status(), "active");
    }

    #[test]
    fn flush_roundtrips_and_today_counters_roll() {
        let store = store();
        let a = store.upsert(account("a@x.com"));
        store.record_success(a.id, 10, 5);
        store.record_error(a.id, "boom");
        store.flush().unwrap();
        let reloaded = AccountStore::load(store.path.clone()).unwrap();
        let saved = reloaded.get(a.id).unwrap();
        assert_eq!(saved.stats.success_requests, 1);
        assert_eq!(saved.stats.today_requests, 2);
        assert_eq!(saved.stats.today_tokens, 15);
        assert_eq!(saved.last_error.as_deref(), Some("boom"));
        assert_eq!(reloaded.upsert(account("n@x.com")).id, a.id + 1);
    }

    #[test]
    fn daily_percent_7d_tracks_latest_per_day_and_handles_reset() {
        let mut usage = CodexUsage::default();
        let day1 = DateTime::parse_from_rfc3339("2026-12-21T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let day2 = DateTime::parse_from_rfc3339("2026-12-22T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        usage.record_daily_percent_7d(40.0, day1);
        usage.record_daily_percent_7d(46.0, day1);
        assert_eq!(usage.daily_percent_7d.len(), 1);
        // 首次采样没有昨日基线，不把整窗累计当作今日使用量
        assert_eq!(usage.today_used_percent_7d(&local_date(day1)), None);

        usage.record_daily_percent_7d(52.0, day2);
        assert_eq!(usage.today_used_percent_7d(&local_date(day2)), Some(6.0));

        // 重置后继续增长，不丢失重置前的 6%，也不重复累计新窗口的 5%
        usage.percent_7d = Some(52.0);
        usage.note_weekly_snapshot(5.0, day2);
        assert_eq!(
            usage.reset_day_7d.as_deref(),
            Some(local_date(day2).as_str())
        );
        assert_eq!(usage.today_used_percent_7d(&local_date(day2)), Some(11.0));
        usage.percent_7d = Some(5.0);
        usage.note_weekly_snapshot(52.0, day2);
        assert_eq!(usage.today_used_percent_7d(&local_date(day2)), Some(58.0));
        assert_eq!(usage.today_used_percent_7d("2099-01-01"), None);
    }

    #[test]
    fn daily_percent_7d_accumulates_across_resets_and_reload() {
        let store = store();
        let id = store.upsert(account("a@x.com")).id;
        let now = Utc::now();
        let today = local_date(now);
        store.update(id, |a| {
            let usage = &mut a.usage;
            usage.record_daily_percent_7d(10.0, now - chrono::Duration::days(1));
            usage.record_daily_percent_7d(16.0, now);
            usage.percent_7d = Some(16.0);
            usage.note_weekly_snapshot(2.0, now);
            usage.percent_7d = Some(2.0);
        });
        store.flush().unwrap();
        let reloaded = AccountStore::load(store.path.clone()).unwrap();
        let mut usage = reloaded.get(id).unwrap().usage;
        assert_eq!(usage.today_used_percent_7d(&today), Some(8.0));

        usage.reset_7d_at = Some(now);
        usage.note_weekly_snapshot(3.0, now);
        assert_eq!(usage.today_used_percent_7d(&today), Some(11.0));
        let tomorrow = now + chrono::Duration::days(1);
        usage.record_daily_percent_7d(4.0, tomorrow);
        assert_eq!(
            usage.today_used_percent_7d(&local_date(tomorrow)),
            Some(1.0)
        );
    }

    #[test]
    fn daily_percent_7d_uses_latest_prior_observation_as_baseline() {
        let mut usage = CodexUsage::default();
        let day1 = DateTime::parse_from_rfc3339("2026-12-21T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let day3 = DateTime::parse_from_rfc3339("2026-12-23T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        usage.record_daily_percent_7d(46.0, day1);
        usage.record_daily_percent_7d(52.0, day3);
        // 中间缺一天时以最近一次观测为基线，而非把整窗累计当今日增量
        assert_eq!(usage.today_used_percent_7d(&local_date(day3)), Some(6.0));

        // 无任何历史基线时返回 None
        let first = DateTime::parse_from_rfc3339("2026-12-24T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let mut fresh = CodexUsage::default();
        fresh.record_daily_percent_7d(30.0, first);
        assert_eq!(fresh.today_used_percent_7d(&local_date(first)), None);
    }

    #[test]
    fn daily_percent_7d_prunes_old_samples_and_survives_reload() {
        let store = store();
        let a = store.upsert(account("a@x.com"));
        let now = Utc::now();
        let old = now - chrono::Duration::days(10);
        let today = local_date(now);
        store.update(a.id, |a| {
            a.usage.record_daily_percent_7d(10.0, old);
            a.usage.record_daily_percent_7d(33.0, now);
        });
        let pruned = store.get(a.id).unwrap();
        assert!(!pruned.usage.daily_percent_7d.contains_key(&local_date(old)));
        assert_eq!(pruned.usage.daily_percent_7d.get(&today), Some(&33.0));
        store.flush().unwrap();
        let reloaded = AccountStore::load(store.path.clone()).unwrap();
        let saved = reloaded.get(a.id).unwrap();
        assert_eq!(saved.usage.daily_percent_7d.get(&today), Some(&33.0));
        assert_eq!(saved.usage.today_used_percent_7d(&today), None);
    }

    #[test]
    fn ids_are_not_reused_after_removing_the_highest_account() {
        let store = store();
        store.upsert(account("a@x.com"));
        let b = store.upsert(account("b@x.com"));
        assert!(store.remove(b.id));
        // 同进程内不回退
        let c = store.upsert(account("c@x.com"));
        assert!(c.id > b.id);
        // 重启后也不回退
        assert!(store.remove(c.id));
        let reloaded = AccountStore::load(store.path.clone()).unwrap();
        assert!(reloaded.upsert(account("d@x.com")).id > c.id);
    }

    #[test]
    fn counter_can_be_seeded_from_existing_key_bindings() {
        let store = store();
        store.seed_id_counter_at_least(7);
        assert_eq!(store.upsert(account("a@x.com")).id, 8);
        // 种子低于当前计数器时不回退
        store.seed_id_counter_at_least(3);
        assert_eq!(store.upsert(account("b@x.com")).id, 9);
    }
}
