// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 登录会话存储：进程内存 + TTL + 一次性消费。
//!
//! 多实例部署时，`auth-url` / `exchange`（或 `device/start` / `device/poll`）
//! 必须落在同一实例；单实例部署无此约束。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use super::KiroLoginError;

/// 进行中的登录会话
#[derive(Clone)]
pub(crate) enum PendingLogin {
    /// Social PKCE 会话（key 即 state，不重复存字段）
    Social {
        /// PKCE verifier
        code_verifier: String,
        /// 授权请求使用的 redirect_uri
        redirect_uri: String,
        /// 过期时刻
        expires_at: Instant,
    },
    /// 设备码会话
    Device {
        /// OIDC 端点 region（注册、落库、刷新三处必须一致）
        region: String,
        /// `client/register` 返回的 public client id
        client_id: String,
        /// `client/register` 返回的 client secret
        client_secret: String,
        /// 上游设备码
        device_code: String,
        /// 上游建议的轮询间隔（秒）
        interval: u64,
        /// 是否为 Enterprise（非 Builder ID）登录
        enterprise: bool,
        /// 过期时刻
        expires_at: Instant,
        /// 是否有一次上游 token 请求在途（并发 poll 保护）
        in_flight: bool,
    },
}

/// 登录会话容量上限，防止被恶意发起大量未完成登录耗尽内存
pub(super) const MAX_LOGIN_SESSIONS: usize = 1000;

impl PendingLogin {
    /// 会话是否已过期
    fn is_expired(&self, now: Instant) -> bool {
        now >= self.expires_at()
    }

    fn expires_at(&self) -> Instant {
        match self {
            Self::Social { expires_at, .. } | Self::Device { expires_at, .. } => *expires_at,
        }
    }
}

impl std::fmt::Debug for PendingLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Social { expires_at, .. } => f
                .debug_struct("Social")
                .field("code_verifier", &"[REDACTED]")
                .field("expires_at", expires_at)
                .finish(),
            Self::Device {
                region,
                interval,
                enterprise,
                expires_at,
                in_flight,
                ..
            } => f
                .debug_struct("Device")
                .field("region", region)
                .field("client_id", &"[REDACTED]")
                .field("client_secret", &"[REDACTED]")
                .field("device_code", &"[REDACTED]")
                .field("interval", interval)
                .field("enterprise", enterprise)
                .field("expires_at", expires_at)
                .field("in_flight", in_flight)
                .finish(),
        }
    }
}

/// 登录会话表
#[derive(Default)]
pub(crate) struct KiroLoginSessions {
    inner: Mutex<HashMap<String, PendingLogin>>,
}

impl KiroLoginSessions {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 写入会话，顺带清理已过期项并强制容量上限
    pub(crate) fn put(&self, key: String, pending: PendingLogin) -> Result<(), KiroLoginError> {
        let now = Instant::now();
        let mut map = self.inner.lock();
        map.retain(|_, v| !v.is_expired(now));
        if map.len() >= MAX_LOGIN_SESSIONS && !map.contains_key(&key) {
            let oldest_key = map
                .iter()
                .filter(|(_, v)| {
                    !matches!(
                        v,
                        PendingLogin::Device {
                            in_flight: true,
                            ..
                        }
                    )
                })
                .min_by_key(|(_, v)| v.expires_at())
                .map(|(k, _)| k.clone())
                .ok_or(KiroLoginError::CapacityReached)?;
            map.remove(&oldest_key);
        }
        map.insert(key, pending);
        Ok(())
    }

    /// 取出并删除会话（一次性消费）；过期视为不存在
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn take(&self, key: &str) -> Option<PendingLogin> {
        let now = Instant::now();
        let mut map = self.inner.lock();
        match map.get(key) {
            Some(pending) if !pending.is_expired(now) => map.remove(key),
            Some(_) => {
                map.remove(key);
                None
            }
            None => None,
        }
    }

    /// 原子校验并一次性取出 Social 会话：若命中 Device 会话则**不删除**并报错，
    /// 防止误传设备码 session id 到 Social 接口破坏进行中的设备码会话。
    pub(crate) fn take_social(&self, key: &str) -> Result<PendingLogin, KiroLoginError> {
        let now = Instant::now();
        let mut map = self.inner.lock();
        match map.get(key) {
            Some(pending) if pending.is_expired(now) => {
                map.remove(key);
                Err(KiroLoginError::SessionExpired)
            }
            Some(PendingLogin::Social { .. }) => Ok(map.remove(key).expect("key checked present")),
            Some(PendingLogin::Device { .. }) => Err(KiroLoginError::Invalid(
                "该会话不是 Social 登录会话".to_string(),
            )),
            None => Err(KiroLoginError::SessionExpired),
        }
    }

    /// 读取会话但不消费；过期时删除并返回 None
    pub(crate) fn peek(&self, key: &str) -> Option<PendingLogin> {
        let now = Instant::now();
        let mut map = self.inner.lock();
        match map.get(key) {
            Some(pending) if !pending.is_expired(now) => Some(pending.clone()),
            Some(_) => {
                map.remove(key);
                None
            }
            None => None,
        }
    }

    /// 抢占一次上游轮询，返回带 RAII 语义的租约。
    ///
    /// - 会话不存在 / 已过期 → `Err(SessionExpired)`
    /// - 已有一次上游请求在途 → `Ok(None)`（调用方直接返回 pending，不打上游）
    ///
    /// 租约 Drop 时自动复位 `in_flight`（handler future 被客户端断连 drop 时同样生效），
    /// 因此调用方无需在每个错误分支手工成对调用释放。
    pub(crate) fn claim_device_poll(
        self: &Arc<Self>,
        key: &str,
    ) -> Result<Option<DevicePollLease>, KiroLoginError> {
        let now = Instant::now();
        let pending = {
            let mut map = self.inner.lock();
            match map.get_mut(key) {
                Some(PendingLogin::Device {
                    in_flight,
                    expires_at,
                    ..
                }) => {
                    if now >= *expires_at {
                        map.remove(key);
                        return Err(KiroLoginError::SessionExpired);
                    }
                    if *in_flight {
                        return Ok(None);
                    }
                    *in_flight = true;
                    map.get(key).cloned()
                }
                Some(PendingLogin::Social { .. }) => {
                    return Err(KiroLoginError::Invalid(
                        "该会话不是设备码登录会话".to_string(),
                    ));
                }
                None => return Err(KiroLoginError::SessionExpired),
            }
        };

        Ok(pending.map(|pending| DevicePollLease {
            sessions: Arc::clone(self),
            key: key.to_string(),
            pending: Some(pending),
            released: false,
        }))
    }

    /// 复位 `in_flight`（仅供租约内部使用）
    fn release_in_flight(&self, key: &str) {
        let mut map = self.inner.lock();
        if let Some(PendingLogin::Device { in_flight, .. }) = map.get_mut(key) {
            *in_flight = false;
        }
    }

    /// 更新设备码会话的轮询间隔（`slow_down` 时递增，RFC 8628 §3.5）
    pub(crate) fn set_device_interval(&self, key: &str, interval: u64) {
        let mut map = self.inner.lock();
        if let Some(PendingLogin::Device {
            interval: stored, ..
        }) = map.get_mut(key)
        {
            *stored = interval;
        }
    }

    /// 删除设备码会话
    pub(crate) fn remove(&self, key: &str) {
        self.inner.lock().remove(key);
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.inner.lock().len()
    }
}

/// 一次上游轮询的租约：Drop 时自动释放 `in_flight`。
///
/// 成功建号或遇到终态错误时调用 [`Self::terminate`] 显式删除会话；
/// 未调用时仅释放占用标记，会话仍可继续轮询。
pub(crate) struct DevicePollLease {
    sessions: Arc<KiroLoginSessions>,
    key: String,
    pending: Option<PendingLogin>,
    released: bool,
}

impl DevicePollLease {
    /// 取出会话内容（只能取一次）
    pub(crate) fn take_pending(&mut self) -> Option<PendingLogin> {
        self.pending.take()
    }

    /// 显式删除会话（终态：建号成功 / 过期 / 拒绝授权）
    pub(crate) fn terminate(mut self) {
        self.sessions.as_ref().remove(&self.key);
        self.released = true;
    }
}

impl Drop for DevicePollLease {
    fn drop(&mut self) {
        if !self.released {
            self.sessions.as_ref().release_in_flight(&self.key);
        }
    }
}

/// 构造一个指定 TTL 的过期时刻（带溢出防御，避免异常超大 TTL 触发 Instant 加法 panic）
pub(crate) fn expires_after(ttl: Duration) -> Instant {
    let now = Instant::now();
    now.checked_add(ttl)
        .unwrap_or_else(|| now + Duration::from_secs(3600))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_social_does_not_delete_device_session() {
        let sessions = KiroLoginSessions::new();
        sessions
            .put(
                "dev-1".to_string(),
                PendingLogin::Device {
                    region: "us-east-1".to_string(),
                    client_id: "cid".to_string(),
                    client_secret: "csec".to_string(),
                    device_code: "dcode".to_string(),
                    interval: 5,
                    enterprise: false,
                    expires_at: expires_after(Duration::from_secs(300)),
                    in_flight: false,
                },
            )
            .unwrap();
        let err = sessions
            .take_social("dev-1")
            .expect_err("设备码会话不应被 Social 端点消费");
        assert!(matches!(err, KiroLoginError::Invalid(_)));
        assert!(
            sessions.peek("dev-1").is_some(),
            "误传设备码 session id 到 Social 接口不得删除设备码会话"
        );
    }
}
