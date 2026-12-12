// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 登录会话存储单测：一次性消费、peek 语义、过期清理、并发抢占。

use std::time::Duration;

use super::super::KiroLoginError;
use super::super::session::{KiroLoginSessions, PendingLogin, expires_after};

fn social_session(_key: &str) -> PendingLogin {
    PendingLogin::Social {
        code_verifier: "verifier".to_string(),
        redirect_uri: "http://127.0.0.1:3128".to_string(),
        expires_at: expires_after(Duration::from_secs(60)),
    }
}

fn device_session(expired: bool) -> PendingLogin {
    PendingLogin::Device {
        region: "us-east-1".to_string(),
        client_id: "cid".to_string(),
        client_secret: "cs".to_string(),
        device_code: "dc".to_string(),
        interval: 5,
        enterprise: false,
        expires_at: if expired {
            expires_after(Duration::ZERO)
        } else {
            expires_after(Duration::from_secs(60))
        },
        in_flight: false,
    }
}

#[test]
fn take_consumes_once() {
    let sessions = KiroLoginSessions::new();
    sessions
        .put("s1".to_string(), social_session("s1"))
        .unwrap();
    assert!(sessions.take("s1").is_some());
    assert!(sessions.take("s1").is_none());
}

#[test]
fn peek_does_not_consume() {
    let sessions = KiroLoginSessions::new();
    sessions
        .put("s1".to_string(), social_session("s1"))
        .unwrap();
    assert!(sessions.peek("s1").is_some());
    assert!(sessions.peek("s1").is_some());
    assert_eq!(sessions.len(), 1);
}

#[test]
fn expired_session_is_invisible() {
    let sessions = KiroLoginSessions::new();
    sessions
        .put("d1".to_string(), device_session(true))
        .unwrap();
    assert!(sessions.peek("d1").is_none());
    assert_eq!(sessions.len(), 0);
}

#[test]
fn put_purges_expired_entries() {
    let sessions = KiroLoginSessions::new();
    sessions
        .put("old".to_string(), device_session(true))
        .unwrap();
    sessions
        .put("new".to_string(), social_session("new"))
        .unwrap();
    assert_eq!(sessions.len(), 1);
}

#[test]
fn claim_device_poll_is_exclusive() {
    let sessions = std::sync::Arc::new(KiroLoginSessions::new());
    sessions
        .put("d1".to_string(), device_session(false))
        .unwrap();

    let first = sessions.claim_device_poll("d1").unwrap();
    assert!(first.is_some(), "首次抢占应成功");

    let second = sessions.claim_device_poll("d1").unwrap();
    assert!(second.is_none(), "已有请求在途时应返回 None");

    // 租约释放后可再次抢占
    drop(first);
    let third = sessions.claim_device_poll("d1").unwrap();
    assert!(third.is_some(), "释放后可再次抢占");
}

#[test]
fn claim_device_poll_rejects_unknown_and_social() {
    let sessions = std::sync::Arc::new(KiroLoginSessions::new());
    assert!(matches!(
        sessions.claim_device_poll("missing"),
        Err(KiroLoginError::SessionExpired)
    ));

    sessions
        .put("s1".to_string(), social_session("s1"))
        .unwrap();
    assert!(matches!(
        sessions.claim_device_poll("s1"),
        Err(KiroLoginError::Invalid(_))
    ));
}

#[test]
fn lease_drop_releases_in_flight() {
    let sessions = std::sync::Arc::new(KiroLoginSessions::new());
    sessions
        .put("d1".to_string(), device_session(false))
        .unwrap();

    // 模拟 handler future 被 drop：租约不经 terminate 直接丢弃
    {
        let _lease = sessions.claim_device_poll("d1").unwrap();
    }
    assert!(
        sessions.claim_device_poll("d1").unwrap().is_some(),
        "Drop 后 in_flight 应已复位"
    );
}

#[test]
fn lease_terminate_removes_session() {
    let sessions = std::sync::Arc::new(KiroLoginSessions::new());
    sessions
        .put("d1".to_string(), device_session(false))
        .unwrap();

    let lease = sessions.claim_device_poll("d1").unwrap().unwrap();
    lease.terminate();
    assert!(sessions.peek("d1").is_none());
}

#[test]
fn release_does_not_remove_session() {
    let sessions = std::sync::Arc::new(KiroLoginSessions::new());
    sessions
        .put("d1".to_string(), device_session(false))
        .unwrap();

    {
        let _lease = sessions.claim_device_poll("d1").unwrap();
    }
    assert!(sessions.peek("d1").is_some(), "普通释放不应删除会话");
}

#[test]
fn debug_redacts_sensitive_fields() {
    let text = format!("{:?}", device_session(false));
    assert!(
        !text.contains("cs\""),
        "client_secret 不应出现在 Debug: {text}"
    );
    assert!(
        !text.contains("dc\""),
        "device_code 不应出现在 Debug: {text}"
    );
    let social = format!("{:?}", social_session("S"));
    assert!(
        !social.contains("verifier\""),
        "verifier 不应出现在 Debug: {social}"
    );
}

#[test]
fn capacity_eviction_skips_polling_sessions() {
    use super::super::session::MAX_LOGIN_SESSIONS;
    let sessions = std::sync::Arc::new(KiroLoginSessions::new());
    // The leased session expires first. Among eligible sessions, "1" expires first.
    let deadline = expires_after(Duration::from_secs(60));
    let mut leased = device_session(false);
    if let PendingLogin::Device { expires_at, .. } = &mut leased {
        *expires_at = deadline;
    }
    sessions.put("leased".into(), leased).unwrap();
    let lease = sessions.claim_device_poll("leased").unwrap().unwrap();
    for i in 1..MAX_LOGIN_SESSIONS {
        let mut pending = social_session("");
        if let PendingLogin::Social { expires_at, .. } = &mut pending {
            *expires_at = deadline + Duration::from_secs(i as u64);
        }
        sessions.put(i.to_string(), pending).unwrap();
    }
    sessions.put("new".into(), social_session("")).unwrap();
    assert!(sessions.peek("1").is_none());
    assert!(sessions.peek("new").is_some());
    assert_eq!(sessions.len(), MAX_LOGIN_SESSIONS);
    drop(lease);
    assert!(sessions.claim_device_poll("leased").unwrap().is_some());
}

#[test]
fn capacity_rejects_new_session_while_all_polls_are_leased() {
    use super::super::session::MAX_LOGIN_SESSIONS;
    let sessions = std::sync::Arc::new(KiroLoginSessions::new());
    let mut leases = Vec::new();
    for i in 0..MAX_LOGIN_SESSIONS {
        let key = i.to_string();
        sessions.put(key.clone(), device_session(false)).unwrap();
        leases.push(sessions.claim_device_poll(&key).unwrap().unwrap());
    }
    let error = sessions.put("new".into(), social_session("")).unwrap_err();
    assert!(matches!(error, KiroLoginError::CapacityReached));
    assert_eq!(
        error.status_code(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(sessions.len(), MAX_LOGIN_SESSIONS);
    assert!(sessions.peek("new").is_none());
    drop(leases);
    for i in 0..MAX_LOGIN_SESSIONS {
        assert!(
            sessions
                .claim_device_poll(&i.to_string())
                .unwrap()
                .is_some()
        );
    }
}
