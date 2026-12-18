// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Admin 鉴权失败限流：按来源 IP 记录管理密码错误次数，连续 5 次失败后锁定 10 分钟。
//!
//! 仅在「携带了凭据且比较失败」时计数；未携带凭据的请求不计入（例如登录页加载期间的
//! 探测请求），避免刷新页面就把来源 IP 锁死。锁定期间在密码比较前直接拒绝
//! （正确密码也不放行），防止持续试错。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

/// 连续失败次数上限
pub(crate) const MAX_FAILURES: u32 = 5;
/// 失败计数窗口：窗口内累计达到上限即锁定
pub(crate) const FAILURE_WINDOW: Duration = Duration::from_secs(10 * 60);
/// 达到上限后的锁定时长
pub(crate) const LOCKOUT_DURATION: Duration = Duration::from_secs(10 * 60);
/// 条目上限：达到后先清理已过期条目，仍满则拒绝新来源（按最早过期时间等待）
const MAX_ENTRIES: usize = 4096;

#[derive(Debug)]
struct ThrottleEntry {
    failures: u32,
    window_start: Instant,
    blocked_until: Option<Instant>,
}

impl ThrottleEntry {
    fn is_expired(&self, now: Instant) -> bool {
        self.blocked_until.is_none_or(|until| until <= now)
            && self.window_start + FAILURE_WINDOW <= now
    }

    fn expires_at(&self) -> Instant {
        self.window_start + FAILURE_WINDOW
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
    /// 条目表已满且无过期条目时返回一个正值（表示暂时无法接受新来源）。
    pub fn retry_after(&self, ip: &str, now: Instant) -> Option<Duration> {
        let mut entries = self.entries.lock();
        if let Some(entry) = entries.get(ip) {
            if let Some(until) = entry.blocked_until {
                if until > now {
                    return Some(until - now);
                }
                entries.remove(ip);
                return None;
            }
            return None;
        }
        self.evict_expired(&mut entries, now);
        if entries.len() >= MAX_ENTRIES {
            let earliest = entries.values().map(ThrottleEntry::expires_at).min()?;
            return Some(earliest.saturating_duration_since(now));
        }
        None
    }

    /// 记录一次失败；达到上限时开始锁定并返回锁定期间（首次达到上限的那次返回 Some）。
    /// 处于锁定期间再次调用只返回剩余锁定时间。
    pub fn record_failure(&self, ip: &str, now: Instant) -> Option<Duration> {
        let mut entries = self.entries.lock();
        if let Some(entry) = entries.get_mut(ip)
            && let Some(until) = entry.blocked_until
        {
            if until > now {
                return Some(until - now);
            }
            entries.remove(ip);
        }
        if !entries.contains_key(ip) {
            self.evict_expired(&mut entries, now);
            if entries.len() >= MAX_ENTRIES {
                let earliest = entries.values().map(ThrottleEntry::expires_at).min()?;
                return Some(earliest.saturating_duration_since(now));
            }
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

    /// 认证成功清零该 IP 的失败记录
    pub fn reset(&self, ip: &str) {
        self.entries.lock().remove(ip);
    }

    fn evict_expired(&self, entries: &mut HashMap<String, ThrottleEntry>, now: Instant) {
        if entries.len() < MAX_ENTRIES {
            return;
        }
        entries.retain(|_, entry| !entry.is_expired(now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IP: &str = "203.0.113.9";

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
        // 锁定期间再失败返回剩余时长
        assert_eq!(throttle.record_failure(IP, now), Some(LOCKOUT_DURATION));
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
        throttle.reset(IP);
        for _ in 0..MAX_FAILURES - 1 {
            assert_eq!(throttle.record_failure(IP, now), None);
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
}
