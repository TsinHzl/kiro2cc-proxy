// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Admin 鉴权失败限流：按来源 IP 记录管理密码错误次数，连续 5 次失败后锁定 10 分钟。
//!
//! 仅在「携带了凭据且比较失败」时计数；未携带凭据的请求不计入（例如登录页加载期间的
//! 探测请求），避免刷新页面就把来源 IP 锁死。锁定期间在密码比较前直接拒绝
//! （正确密码也不放行），防止持续试错。
//!
//! 单次认证（锁定检查 → 密码比较 → 失败计数 / 成功清零）在同一把互斥锁的临界区内完成，
//! 并发请求无法越过阈值，成功也不会清除并发请求刚建立的锁。
//!
//! 条目表满时淘汰最早到期的条目以接纳新来源（不把容量压力当作锁定），保证防护不因表满而失效。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

/// 连续失败次数上限
pub(crate) const MAX_FAILURES: u32 = 5;
/// 失败计数窗口：窗口内累计达到上限即锁定
pub(crate) const FAILURE_WINDOW: Duration = Duration::from_secs(10 * 60);
/// 达到上限后的锁定时长
pub(crate) const LOCKOUT_DURATION: Duration = Duration::from_secs(10 * 60);
/// 条目上限：达到后淘汰最早到期的条目以接纳新来源
const MAX_ENTRIES: usize = 4096;

/// 单次认证的结果
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuthVerify {
    Ok,
    Invalid,
    /// 已锁定，附带剩余等待时长
    Locked(Duration),
}

#[derive(Debug)]
struct ThrottleEntry {
    failures: u32,
    window_start: Instant,
    blocked_until: Option<Instant>,
}

impl ThrottleEntry {
    #[cfg(test)]
    fn is_expired(&self, now: Instant) -> bool {
        self.blocked_until.is_none_or(|until| until <= now)
            && self.window_start + FAILURE_WINDOW <= now
    }

    /// 条目最早可以被清理的时刻：计数窗口结束与锁定结束中较晚者
    fn expires_at(&self) -> Instant {
        let window_end = self.window_start + FAILURE_WINDOW;
        self.blocked_until
            .map_or(window_end, |until| until.max(window_end))
    }
}

/// Admin 鉴权失败限流器（进程内存，按来源 IP 隔离）
#[derive(Debug, Default)]
pub(crate) struct AdminAuthThrottle {
    entries: Mutex<HashMap<String, ThrottleEntry>>,
}

impl AdminAuthThrottle {
    pub fn new() -> Self {
        Self::default()
    }

    /// 返回该 IP 剩余锁定时间；未锁定时返回 None。
    pub fn retry_after(&self, ip: &str, now: Instant) -> Option<Duration> {
        let mut entries = self.entries.lock();
        if let Some(entry) = entries.get(ip)
            && let Some(until) = entry.blocked_until
        {
            if until > now {
                return Some(until - now);
            }
            entries.remove(ip);
            return None;
        }
        None
    }

    /// 单次加锁内完成「锁定检查 → 密码比较 → 记录 / 清零」。
    ///
    /// `is_correct` 在持锁期间调用（仅做常量时间字符串比较，不阻塞）；并发请求被串行化，
    /// 因此同时到达的请求不会各自通过锁定预检而越过 5 次阈值，成功也不会清除并发请求刚建立的锁。
    pub fn verify(&self, ip: &str, now: Instant, is_correct: impl FnOnce() -> bool) -> AuthVerify {
        let mut entries = self.entries.lock();
        if let Some(entry) = entries.get_mut(ip)
            && let Some(until) = entry.blocked_until
        {
            if until > now {
                return AuthVerify::Locked(until - now);
            }
            entries.remove(ip);
        }
        if is_correct() {
            entries.remove(ip);
            return AuthVerify::Ok;
        }
        match self.record_failure_locked(&mut entries, ip, now) {
            Some(remaining) => AuthVerify::Locked(remaining),
            None => AuthVerify::Invalid,
        }
    }

    /// 记录一次失败（调用方须已持有 `entries` 锁）：
    /// 达到上限时开始锁定并返回锁定期间；处于锁定期间只返回剩余锁定时间。
    fn record_failure_locked(
        &self,
        entries: &mut HashMap<String, ThrottleEntry>,
        ip: &str,
        now: Instant,
    ) -> Option<Duration> {
        if let Some(entry) = entries.get_mut(ip)
            && let Some(until) = entry.blocked_until
        {
            if until > now {
                return Some(until - now);
            }
            entries.remove(ip);
        }
        if !entries.contains_key(ip)
            && entries.len() >= MAX_ENTRIES
            && let Some(oldest) = entries
                .iter()
                .min_by_key(|(_, entry)| entry.expires_at())
                .map(|(ip, _)| ip.clone())
        {
            entries.remove(&oldest);
        }
        let entry = entries
            .entry(ip.to_string())
            .or_insert_with(|| ThrottleEntry {
                failures: 0,
                window_start: now,
                blocked_until: None,
            });
        if entry.window_start + FAILURE_WINDOW <= now {
            entry.failures = 0;
            entry.window_start = now;
        }
        entry.failures += 1;
        if entry.failures >= MAX_FAILURES {
            entry.failures = 0;
            entry.window_start = now;
            entry.blocked_until = Some(now + LOCKOUT_DURATION);
            return Some(LOCKOUT_DURATION);
        }
        None
    }

    /// 记录一次失败（供测试直接驱动；生产认证路径走 `verify`）
    #[cfg(test)]
    pub fn record_failure(&self, ip: &str, now: Instant) -> Option<Duration> {
        let mut entries = self.entries.lock();
        self.record_failure_locked(&mut entries, ip, now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IP: &str = "203.0.113.9";

    fn ip_at(index: usize) -> String {
        format!("10.0.{}.{}", index / 256, index % 256)
    }

    #[test]
    fn no_lock_before_max_failures() {
        let throttle = AdminAuthThrottle::new();
        let now = Instant::now();
        for _ in 0..MAX_FAILURES - 1 {
            assert_eq!(throttle.record_failure(IP, now), None);
        }
        assert_eq!(throttle.retry_after(IP, now), None);
    }

    #[test]
    fn locks_on_max_failures_and_blocks_even_correct_password() {
        let throttle = AdminAuthThrottle::new();
        let now = Instant::now();
        for _ in 0..MAX_FAILURES - 1 {
            throttle.record_failure(IP, now);
        }
        let blocked = throttle
            .record_failure(IP, now)
            .expect("第 5 次失败应触发锁定");
        assert_eq!(blocked, LOCKOUT_DURATION);
        assert_eq!(throttle.retry_after(IP, now), Some(LOCKOUT_DURATION));
        // 锁定期间再失败返回剩余时长，且不延长锁定
        let later = now + Duration::from_secs(10);
        assert_eq!(
            throttle.record_failure(IP, later),
            Some(LOCKOUT_DURATION - Duration::from_secs(10))
        );
        assert_eq!(
            throttle.retry_after(IP, later),
            Some(LOCKOUT_DURATION - Duration::from_secs(10))
        );
    }

    #[test]
    fn lock_expires_after_duration_and_resets() {
        let throttle = AdminAuthThrottle::new();
        let now = Instant::now();
        for _ in 0..MAX_FAILURES {
            throttle.record_failure(IP, now);
        }
        let later = now + LOCKOUT_DURATION + Duration::from_secs(1);
        assert_eq!(throttle.retry_after(IP, later), None);
        // 锁定过期后重新计数
        assert_eq!(throttle.record_failure(IP, later), None);
    }

    #[test]
    fn success_resets_counter() {
        let throttle = AdminAuthThrottle::new();
        let now = Instant::now();
        for _ in 0..MAX_FAILURES - 1 {
            throttle.record_failure(IP, now);
        }
        assert_eq!(throttle.verify(IP, now, || true), AuthVerify::Ok);
        for _ in 0..MAX_FAILURES - 1 {
            assert_eq!(throttle.verify(IP, now, || false), AuthVerify::Invalid);
        }
    }

    #[test]
    fn failures_outside_window_do_not_accumulate() {
        let throttle = AdminAuthThrottle::new();
        let now = Instant::now();
        for _ in 0..MAX_FAILURES - 1 {
            throttle.record_failure(IP, now);
        }
        let later = now + FAILURE_WINDOW + Duration::from_secs(1);
        // 窗口过期后重新计数，第 1 次不触发锁定
        assert_eq!(throttle.record_failure(IP, later), None);
        assert_eq!(throttle.retry_after(IP, later), None);
    }

    #[test]
    fn ip_isolation() {
        let throttle = AdminAuthThrottle::new();
        let now = Instant::now();
        for _ in 0..MAX_FAILURES {
            throttle.record_failure(IP, now);
        }
        assert!(throttle.retry_after("198.51.100.1", now).is_none());
    }

    #[test]
    fn verify_blocks_correct_password_during_lock() {
        let throttle = AdminAuthThrottle::new();
        let now = Instant::now();
        for _ in 0..MAX_FAILURES {
            assert!(matches!(
                throttle.verify(IP, now, || false),
                AuthVerify::Invalid | AuthVerify::Locked(_)
            ));
        }
        assert_eq!(
            throttle.verify(IP, now, || true),
            AuthVerify::Locked(LOCKOUT_DURATION)
        );
    }

    #[test]
    fn verify_serializes_concurrent_burst_without_overshoot() {
        // 模拟并发突发：所有请求都在同一时刻进入 verify；持锁比较保证只有前 5 次失败
        // 被接受，之后全部立即锁定，不会超过阈值。
        let throttle = std::sync::Arc::new(AdminAuthThrottle::new());
        let now = Instant::now();
        let mut handles = Vec::new();
        for _ in 0..20 {
            let t = throttle.clone();
            handles.push(std::thread::spawn(move || t.verify(IP, now, || false)));
        }
        let results: Vec<AuthVerify> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        // 第 1–4 次失败返回 Invalid；第 5 次失败触发锁定并返回 Locked；其后 15 次全部 Locked
        assert_eq!(
            results
                .iter()
                .filter(|r| **r == AuthVerify::Invalid)
                .count(),
            MAX_FAILURES as usize - 1
        );
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, AuthVerify::Locked(_)))
                .count(),
            20 - (MAX_FAILURES as usize - 1)
        );
    }

    #[test]
    fn verify_success_does_not_clear_lock_created_concurrently() {
        // 串行化语义下「先锁定则成功也被拒」：锁已建立后正确密码不会清除它
        let throttle = AdminAuthThrottle::new();
        let now = Instant::now();
        for _ in 0..MAX_FAILURES {
            throttle.verify(IP, now, || false);
        }
        assert!(matches!(
            throttle.verify(IP, now, || true),
            AuthVerify::Locked(_)
        ));
        assert!(throttle.retry_after(IP, now).is_some());
    }

    #[test]
    fn full_table_evicts_oldest_instead_of_locking_new_source() {
        let throttle = AdminAuthThrottle::new();
        let now = Instant::now();
        for i in 0..MAX_ENTRIES {
            throttle.record_failure(&ip_at(i), now);
        }
        // 表满时新来源不被锁定，仍能正常通过验证
        let newcomer = "203.0.113.77";
        assert_eq!(throttle.retry_after(newcomer, now), None);
        assert_eq!(throttle.verify(newcomer, now, || true), AuthVerify::Ok);
        // 新来源的失败也能被记录（淘汰了最早条目）
        assert_eq!(
            throttle.verify(newcomer, now, || false),
            AuthVerify::Invalid
        );
    }

    #[test]
    fn expired_entries_are_evicted_under_capacity_pressure() {
        let throttle = AdminAuthThrottle::new();
        let now = Instant::now();
        for i in 0..MAX_ENTRIES {
            throttle.record_failure(&ip_at(i), now);
        }
        let later = now + FAILURE_WINDOW + Duration::from_secs(1);
        // 过期后旧条目被淘汰，新来源可正常计数直到第 5 次才锁定
        let newcomer = "203.0.113.78";
        for _ in 0..MAX_FAILURES - 1 {
            assert_eq!(throttle.record_failure(newcomer, later), None);
        }
        assert_eq!(
            throttle.record_failure(newcomer, later),
            Some(LOCKOUT_DURATION)
        );
    }

    #[test]
    fn expires_at_includes_blocked_until() {
        let now = Instant::now();
        let entry = ThrottleEntry {
            failures: 0,
            window_start: now,
            blocked_until: Some(now + LOCKOUT_DURATION),
        };
        assert!(entry.expires_at() >= now + LOCKOUT_DURATION);
        assert!(!entry.is_expired(now + FAILURE_WINDOW - Duration::from_secs(1)));
    }
}
