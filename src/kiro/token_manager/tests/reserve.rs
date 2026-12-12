// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 账号级保留额度保护（Reserve Floor）单元测试与隔离验收测试。

use super::super::entry::DisabledReason;
use super::super::manager::effective_reserve_floor;
use super::super::types::{BalanceSnapshotState, MultiTokenManager, QUOTA_EXHAUSTED_ALL_MARKER};
use crate::admin::AdminService;
use crate::admin::types::UpdateCredentialRequest;
use crate::kiro::model::credentials::KiroCredentials;
use crate::kiro::model::usage_limits::{UsageBreakdown, UsageLimitsResponse};
use crate::model::config::Config;
use chrono::{Duration as ChronoDuration, Utc};
use std::sync::Arc;

fn mock_usage(limit: f64, used: f64, next_reset: Option<f64>) -> UsageLimitsResponse {
    UsageLimitsResponse {
        next_date_reset: next_reset,
        subscription_info: None,
        user_info: None,
        overage_configuration: None,
        usage_breakdown_list: vec![UsageBreakdown {
            resource_type: Some("CREDIT".to_string()),
            display_name: None,
            currency: None,
            unit: None,
            overage_rate: None,
            overage_cap: None,
            current_usage: used as i64,
            current_usage_with_precision: Some(used),
            bonuses: Vec::new(),
            free_trial_info: None,
            next_date_reset: next_reset,
            usage_limit: limit as i64,
            usage_limit_with_precision: Some(limit),
        }],
    }
}

#[test]
fn effective_reserve_floor_takes_stricter_rule() {
    assert_eq!(
        effective_reserve_floor(10_000.0, Some(20.0), None),
        Some(2_000.0)
    );
    assert_eq!(
        effective_reserve_floor(10_000.0, None, Some(1_000.0)),
        Some(1_000.0)
    );
    assert_eq!(
        effective_reserve_floor(10_000.0, Some(20.0), Some(1_000.0)),
        Some(2_000.0)
    );
    assert_eq!(
        effective_reserve_floor(10_000.0, Some(5.0), Some(1_000.0)),
        Some(1_000.0)
    );
    assert_eq!(effective_reserve_floor(10_000.0, None, None), None);
    assert_eq!(effective_reserve_floor(0.0, Some(20.0), None), None);
    assert_eq!(
        effective_reserve_floor(0.0, Some(20.0), Some(500.0)),
        Some(500.0)
    );
}

#[test]
fn record_credits_used_triggers_reserve_disable_and_switches() {
    let c1 = KiroCredentials {
        id: Some(1),
        priority: 0,
        reserve_credits: Some(1_000.0),
        ..Default::default()
    };

    let c2 = KiroCredentials {
        id: Some(2),
        priority: 1,
        ..Default::default()
    };

    let manager =
        MultiTokenManager::new(Config::default(), vec![c1, c2], None, None, true).unwrap();

    manager.update_balance_snapshot_for_identity(1, 0, 0.0, 0, &mock_usage(5_000.0, 3_950.0, None));
    assert_eq!(manager.available_count(), 2);

    // 本次消耗 60 credits -> 剩余 990 <= 1000 -> 自动触发 QuotaLimitReached 并切到 #2
    manager.record_credits_used_for_identity(1, Some(0), 60.0);
    let snap = manager.snapshot();
    assert_eq!(snap.available, 1);
    assert_eq!(snap.current_id, 2);
    let e1 = snap.entries.iter().find(|e| e.id == 1).unwrap();
    assert!(e1.disabled);
    assert_eq!(e1.disabled_reason, Some(DisabledReason::QuotaLimitReached));
}

#[test]
fn refresh_before_upstream_billing_preserves_unbilled_delta_and_reconciles_when_billed() {
    // 总额 1000、上游已用 850、底线 100，本地扣 60 触线（剩余 90）
    let c1 = KiroCredentials {
        id: Some(1),
        reserve_credits: Some(100.0),
        ..Default::default()
    };
    let manager = MultiTokenManager::new(Config::default(), vec![c1], None, None, true).unwrap();

    let reset_ts = (Utc::now() + ChronoDuration::days(10)).timestamp() as f64;
    manager.update_balance_snapshot_for_identity(
        1,
        0,
        0.0,
        0,
        &mock_usage(1_000.0, 850.0, Some(reset_ts)),
    );
    manager.record_credits_used_for_identity(1, Some(0), 60.0);
    assert_eq!(manager.available_count(), 0);

    // 刷新时上游仍报 850（尚未入账）：不得把 60 抹零而误解除保护
    let seq1 = manager
        .balance_snapshots
        .lock()
        .get(&1)
        .unwrap()
        .snapshot_seq;
    manager.update_balance_snapshot_for_identity(
        1,
        0,
        60.0,
        seq1,
        &mock_usage(1_000.0, 850.0, Some(reset_ts)),
    );
    assert_eq!(manager.available_count(), 0);
    assert_eq!(
        manager
            .balance_snapshots
            .lock()
            .get(&1)
            .unwrap()
            .local_delta_credits,
        60.0
    );

    // 随后上游入账了其中 40（报 890）：仅抵消 40，仍保留未入账的 20（890 + 20 = 910）
    let seq2 = manager
        .balance_snapshots
        .lock()
        .get(&1)
        .unwrap()
        .snapshot_seq;
    manager.update_balance_snapshot_for_identity(
        1,
        0,
        60.0,
        seq2,
        &mock_usage(1_000.0, 890.0, Some(reset_ts)),
    );
    assert_eq!(manager.available_count(), 0);
    assert_eq!(
        manager
            .balance_snapshots
            .lock()
            .get(&1)
            .unwrap()
            .local_delta_credits,
        20.0
    );

    // 跨周期重置（上游报已用 0，新重置点在 40 天后）：旧周期扣减清零，自动恢复可用
    let next_reset_ts = (Utc::now() + ChronoDuration::days(40)).timestamp() as f64;
    let seq3 = manager
        .balance_snapshots
        .lock()
        .get(&1)
        .unwrap()
        .snapshot_seq;
    manager.update_balance_snapshot_for_identity(
        1,
        0,
        20.0,
        seq3,
        &mock_usage(1_000.0, 0.0, Some(next_reset_ts)),
    );
    assert_eq!(manager.available_count(), 1);
    assert_eq!(
        manager
            .balance_snapshots
            .lock()
            .get(&1)
            .unwrap()
            .local_delta_credits,
        0.0
    );
}

#[test]
fn cold_start_unknown_delta_preserved_on_first_sync() {
    let c1 = KiroCredentials {
        id: Some(1),
        reserve_credits: Some(100.0),
        ..Default::default()
    };
    let manager = MultiTokenManager::new(Config::default(), vec![c1], None, None, true).unwrap();

    manager.record_credits_used_for_identity(1, Some(0), 80.0);
    let seq0 = manager
        .balance_snapshots
        .lock()
        .get(&1)
        .unwrap()
        .snapshot_seq;

    // 首次成功同步：总额 1000，上游报 850（尚未入账 80）-> 估算 930（剩余 70 <= 100）立即触线
    manager.update_balance_snapshot_for_identity(
        1,
        0,
        80.0,
        seq0,
        &mock_usage(1_000.0, 850.0, None),
    );
    assert_eq!(manager.available_count(), 0);
    assert_eq!(
        manager
            .balance_snapshots
            .lock()
            .get(&1)
            .unwrap()
            .local_delta_credits,
        80.0
    );
}

#[test]
fn stale_unsupported_cannot_overwrite_newer_known_snapshot() {
    let c1 = KiroCredentials {
        id: Some(1),
        reserve_credits: Some(100.0),
        ..Default::default()
    };
    let manager = MultiTokenManager::new(Config::default(), vec![c1], None, None, true).unwrap();

    manager.update_balance_snapshot_for_identity(1, 0, 0.0, 0, &mock_usage(1_000.0, 500.0, None));
    let known_seq = manager
        .balance_snapshots
        .lock()
        .get(&1)
        .unwrap()
        .snapshot_seq;
    assert!(known_seq > 0);

    // 携带过期 seq=0 的 Unsupported 到达：必须被忽略
    manager.mark_balance_unsupported_for_identity(1, 0, 0);
    let snap = manager.balance_snapshots.lock().get(&1).unwrap().clone();
    assert!(matches!(snap.state, BalanceSnapshotState::Known { .. }));
    assert_eq!(snap.snapshot_seq, known_seq);
}

#[test]
fn atomic_identity_bump_rejects_inflight_old_version_metering() {
    let c1 = KiroCredentials {
        id: Some(1),
        reserve_credits: Some(1_000.0),
        ..Default::default()
    };
    let manager = MultiTokenManager::new(Config::default(), vec![c1], None, None, true).unwrap();

    manager.update_balance_snapshot_for_identity(1, 0, 0.0, 0, &mock_usage(5_000.0, 4_500.0, None));
    assert_eq!(manager.available_count(), 0);

    // 原子切换身份（v0 -> v1）
    {
        let mut entries = manager.entries.lock();
        let mut snaps = manager.balance_snapshots.lock();
        let changed = MultiTokenManager::bump_identity_version_in_lock(&mut entries[0], &mut snaps);
        assert!(changed);
        assert_eq!(entries[0].identity_version, 1);
    }
    assert_eq!(manager.available_count(), 1);

    // 新身份（v1）建立基准（总额 5000，已用 1000）
    manager.update_balance_snapshot_for_identity(1, 1, 0.0, 0, &mock_usage(5_000.0, 1_000.0, None));

    // 旧身份（v0）在途响应携带 3500 credits 晚到：不得记到新身份 v1 上
    manager.record_credits_used_for_identity(1, Some(0), 3_500.0);
    assert_eq!(manager.available_count(), 1);
    assert_eq!(
        manager
            .balance_snapshots
            .lock()
            .get(&1)
            .unwrap()
            .local_delta_credits,
        0.0
    );
}

#[test]
fn startup_cleanup_clears_quota_limit_when_rule_lowered_or_cleared() {
    let c1 = KiroCredentials {
        id: Some(1),
        reserve_credits: Some(1_000.0),
        ..Default::default()
    };
    let manager = MultiTokenManager::new(Config::default(), vec![c1], None, None, true).unwrap();

    manager.update_balance_snapshot_for_identity(1, 0, 0.0, 0, &mock_usage(5_000.0, 4_200.0, None));
    assert_eq!(manager.available_count(), 0);
    assert!(
        manager.entries.lock()[0]
            .quota_reserve_fingerprint
            .is_some()
    );

    // 模拟重启加载：credentials.json 已调低至 500，但 stats 仍残留 1000 时的 QuotaLimitReached
    manager.entries.lock()[0].credentials.reserve_credits = Some(500.0);
    manager.cleanup_stale_reserve_disables();
    assert_eq!(manager.available_count(), 1);
    assert_eq!(manager.entries.lock()[0].disabled_reason, None);
    assert_eq!(manager.entries.lock()[0].quota_reserve_fingerprint, None);
}

#[test]
fn expired_next_reset_gets_cooldown_and_empty_breakdown_ignored() {
    let c1 = KiroCredentials {
        id: Some(1),
        reserve_credits: Some(1_000.0),
        ..Default::default()
    };
    let manager = MultiTokenManager::new(Config::default(), vec![c1], None, None, true).unwrap();

    let past_ts = (Utc::now() - ChronoDuration::hours(1)).timestamp() as f64;
    manager.update_balance_snapshot_for_identity(
        1,
        0,
        0.0,
        0,
        &mock_usage(5_000.0, 4_500.0, Some(past_ts)),
    );
    assert_eq!(manager.available_count(), 0);
    let reset_at = manager.entries.lock()[0].quota_reset_at.unwrap();
    assert!(reset_at > Utc::now());
    assert_eq!(manager.recover_expired_quota_disables(), 0);

    let empty_usage = UsageLimitsResponse {
        next_date_reset: None,
        subscription_info: None,
        user_info: None,
        overage_configuration: None,
        usage_breakdown_list: Vec::new(),
    };
    let prev_seq = manager
        .balance_snapshots
        .lock()
        .get(&1)
        .unwrap()
        .snapshot_seq;
    manager.update_balance_snapshot_for_identity(1, 0, 0.0, prev_seq, &empty_usage);
    assert_eq!(
        manager
            .balance_snapshots
            .lock()
            .get(&1)
            .unwrap()
            .snapshot_seq,
        prev_seq
    );
}

#[test]
fn lowering_or_clearing_reserve_recovers_disabled_account() {
    let c1 = KiroCredentials {
        id: Some(1),
        reserve_percent: Some(20.0),
        ..Default::default()
    };

    let manager = MultiTokenManager::new(Config::default(), vec![c1], None, None, true).unwrap();
    manager.update_balance_snapshot_for_identity(
        1,
        0,
        0.0,
        0,
        &mock_usage(10_000.0, 8_500.0, None),
    );
    assert_eq!(manager.available_count(), 0);

    manager.entries.lock()[0].credentials.reserve_percent = Some(10.0);
    manager.evaluate_reserve_for(1);
    assert_eq!(manager.available_count(), 1);

    manager.entries.lock()[0].credentials.reserve_percent = Some(20.0);
    manager.evaluate_reserve_for(1);
    assert_eq!(manager.available_count(), 0);

    manager.entries.lock()[0].credentials.reserve_percent = None;
    manager.evaluate_reserve_for(1);
    assert_eq!(manager.available_count(), 1);
}

#[tokio::test]
async fn stale_token_captured_before_identity_swap_cannot_charge_new_identity() {
    let future_exp = (Utc::now() + ChronoDuration::hours(2)).to_rfc3339();
    let c1 = KiroCredentials {
        id: Some(1),
        access_token: Some("old-token".to_string()),
        expires_at: Some(future_exp),
        reserve_credits: Some(1_000.0),
        ..Default::default()
    };

    let manager = MultiTokenManager::new(Config::default(), vec![c1], None, None, true).unwrap();

    // 1. 选号同一次加锁拿到 (id=1, old_creds, ver=0)
    let (picked_id, picked_creds, captured_ver) = {
        let entries = manager.entries.lock();
        (
            entries[0].id,
            entries[0].credentials.clone(),
            entries[0].identity_version,
        )
    };
    assert_eq!(captured_ver, 0);

    // 2. 在 try_ensure_token / 发请求之前，原子更换同 ID 凭据身份（v0 -> v1）
    {
        let mut entries = manager.entries.lock();
        entries[0].credentials.access_token = Some("new-token".to_string());
        let mut snaps = manager.balance_snapshots.lock();
        MultiTokenManager::bump_identity_version_in_lock(&mut entries[0], &mut snaps);
    }
    assert_eq!(manager.entries.lock()[0].identity_version, 1);

    // 新身份 v1 建立基准（总额 5000，已用 1000）
    manager.update_balance_snapshot_for_identity(1, 1, 0.0, 0, &mock_usage(5_000.0, 1_000.0, None));

    // 3. 旧选号继续走 try_ensure_token：产出的 CallContext 必须绑定旧版本 0 而非新版本 1
    let ctx = manager
        .try_ensure_token(picked_id, &picked_creds, captured_ver)
        .await
        .unwrap();
    assert_eq!(ctx.token, "old-token");
    assert_eq!(ctx.identity_version, 0);

    // 4. 旧 token 响应返回 3500 credits：按 ctx.identity_version=0 提交，必须被新身份 v1 拒绝
    manager.record_credits_used_for_identity(ctx.id, Some(ctx.identity_version), 3_500.0);
    assert_eq!(manager.available_count(), 1);
    assert_eq!(
        manager
            .balance_snapshots
            .lock()
            .get(&1)
            .unwrap()
            .local_delta_credits,
        0.0
    );
}

#[test]
fn same_cycle_usage_drop_preserves_delta_while_reset_and_utc_month_clear_it() {
    let c1 = KiroCredentials {
        id: Some(1),
        reserve_credits: Some(100.0),
        ..Default::default()
    };
    let manager = MultiTokenManager::new(Config::default(), vec![c1], None, None, true).unwrap();

    let reset_ts = (Utc::now() + ChronoDuration::days(10)).timestamp() as f64;
    manager.update_balance_snapshot_for_identity(
        1,
        0,
        0.0,
        0,
        &mock_usage(1_000.0, 850.0, Some(reset_ts)),
    );
    manager.record_credits_used_for_identity(1, Some(0), 60.0);
    assert_eq!(manager.available_count(), 0);

    let seq1 = manager
        .balance_snapshots
        .lock()
        .get(&1)
        .unwrap()
        .snapshot_seq;
    // 同周期内上游报 845（小幅回退，next_reset_at 未变）：必须保留 60（845 + 60 = 905，剩余 95 <= 100）
    manager.update_balance_snapshot_for_identity(
        1,
        0,
        60.0,
        seq1,
        &mock_usage(1_000.0, 845.0, Some(reset_ts)),
    );
    assert_eq!(manager.available_count(), 0);
    assert_eq!(
        manager
            .balance_snapshots
            .lock()
            .get(&1)
            .unwrap()
            .local_delta_credits,
        60.0
    );

    // 明确跨重置点（新 next_reset_at 更晚）：清掉旧周期 60，恢复可用
    let next_reset_ts = (Utc::now() + ChronoDuration::days(40)).timestamp() as f64;
    let seq2 = manager
        .balance_snapshots
        .lock()
        .get(&1)
        .unwrap()
        .snapshot_seq;
    manager.update_balance_snapshot_for_identity(
        1,
        0,
        60.0,
        seq2,
        &mock_usage(1_000.0, 10.0, Some(next_reset_ts)),
    );
    assert_eq!(manager.available_count(), 1);
    assert_eq!(
        manager
            .balance_snapshots
            .lock()
            .get(&1)
            .unwrap()
            .local_delta_credits,
        0.0
    );

    // 缺失 next_reset_at 时跨 UTC 自然月：将 synced_utc 回拨到上个月，再刷新应清旧周期扣减
    let seq3 = manager
        .balance_snapshots
        .lock()
        .get(&1)
        .unwrap()
        .snapshot_seq;
    manager.update_balance_snapshot_for_identity(
        1,
        0,
        0.0,
        seq3,
        &mock_usage(1_000.0, 860.0, None),
    );
    manager.record_credits_used_for_identity(1, Some(0), 50.0);
    assert_eq!(manager.available_count(), 0);
    {
        let mut snaps = manager.balance_snapshots.lock();
        let s = snaps.get_mut(&1).unwrap();
        s.synced_utc = Some(Utc::now() - ChronoDuration::days(35));
    }
    let seq4 = manager
        .balance_snapshots
        .lock()
        .get(&1)
        .unwrap()
        .snapshot_seq;
    manager.update_balance_snapshot_for_identity(1, 0, 50.0, seq4, &mock_usage(1_000.0, 0.0, None));
    assert_eq!(manager.available_count(), 1);
    assert_eq!(
        manager
            .balance_snapshots
            .lock()
            .get(&1)
            .unwrap()
            .local_delta_credits,
        0.0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn isolated_e2e_switchover_402_patch_null_recovery_and_restart() {
    let dir_path =
        std::env::temp_dir().join(format!("kiro2cc-reserve-e2e-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir_path).unwrap();
    let creds_path = dir_path.join("credentials.json");
    let future_exp = (Utc::now() + ChronoDuration::hours(2)).to_rfc3339();

    let c1 = KiroCredentials {
        id: Some(1),
        priority: 0,
        access_token: Some("tok-1".to_string()),
        refresh_token: Some("rt-1".to_string()),
        expires_at: Some(future_exp.clone()),
        reserve_credits: Some(100.0),
        ..Default::default()
    };

    let c2 = KiroCredentials {
        id: Some(2),
        priority: 1,
        access_token: Some("tok-2".to_string()),
        refresh_token: Some("rt-2".to_string()),
        expires_at: Some(future_exp),
        reserve_credits: Some(100.0),
        ..Default::default()
    };

    let manager = Arc::new(
        MultiTokenManager::new(
            Config::default(),
            vec![c1, c2],
            None,
            Some(creds_path.clone()),
            true,
        )
        .unwrap(),
    );
    let admin = AdminService::new(Arc::clone(&manager));

    // 1. 注入两账号初始快照（#1 剩余 120，#2 剩余 120）
    manager.update_balance_snapshot_for_identity(1, 0, 0.0, 0, &mock_usage(1_000.0, 880.0, None));
    manager.update_balance_snapshot_for_identity(2, 0, 0.0, 0, &mock_usage(1_000.0, 880.0, None));

    // #1 消耗 30 -> 剩余 90 <= 100 -> 触线停用并切到 #2
    manager.record_credits_used_for_identity(1, Some(0), 30.0);
    let ctx_next = manager.acquire_context(None).await.unwrap();
    assert_eq!(ctx_next.id, 2, "触线后应自动切换到账号 #2");

    // 2. #2 也消耗 30 -> 全候选触线 -> acquire_context 返回带 QUOTA_EXHAUSTED_ALL_MARKER 的错误
    manager.record_credits_used_for_identity(2, Some(0), 30.0);
    let err = manager
        .acquire_context(None)
        .await
        .err()
        .expect("全触线应报错");
    let msg = err.to_string();
    assert!(
        msg.contains(QUOTA_EXHAUSTED_ALL_MARKER),
        "全候选触线必须携带 402 标记，实际: {}",
        msg
    );

    // 3. 通过 AdminService PATCH null 清除 #1 的保留底线 -> 立即恢复可用
    admin
        .update_credential(
            1,
            UpdateCredentialRequest {
                reserve_credits: Some(None),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let ctx_recovered = manager.acquire_context(None).await.unwrap();
    assert_eq!(
        ctx_recovered.id, 1,
        "PATCH null 清除保留线后 #1 应立即恢复可用"
    );

    // 4. 重启校验：#2 仍处于 QuotaLimitReached 且规则未变 -> 重启后保持禁用；
    //    若在 credentials.json 中把 #2 保留线调低到 50 再重启 -> 启动校验自动清除并恢复可用
    let reloaded_creds: Vec<KiroCredentials> =
        serde_json::from_str(&std::fs::read_to_string(&creds_path).unwrap()).unwrap();
    let restarted_same = MultiTokenManager::new(
        Config::default(),
        reloaded_creds.clone(),
        None,
        Some(creds_path.clone()),
        true,
    )
    .unwrap();
    let s2_same = restarted_same
        .snapshot()
        .entries
        .into_iter()
        .find(|e| e.id == 2)
        .unwrap();
    assert!(s2_same.disabled);
    assert_eq!(
        s2_same.disabled_reason,
        Some(DisabledReason::QuotaLimitReached)
    );

    let mut lowered_creds = reloaded_creds;
    lowered_creds
        .iter_mut()
        .find(|c| c.id == Some(2))
        .unwrap()
        .reserve_credits = Some(50.0);
    let restarted_lowered = MultiTokenManager::new(
        Config::default(),
        lowered_creds,
        None,
        Some(creds_path),
        true,
    )
    .unwrap();
    let s2_lowered = restarted_lowered
        .snapshot()
        .entries
        .into_iter()
        .find(|e| e.id == 2)
        .unwrap();
    assert!(!s2_lowered.disabled, "调低保留规则后重启应自动清理旧保护态");
    assert_eq!(s2_lowered.disabled_reason, None);
    let _ = std::fs::remove_dir_all(&dir_path);
}

#[tokio::test]
async fn waiting_on_refresh_lock_respects_manual_disable_and_switches() {
    use super::super::manager::reserve_test_hooks::BEFORE_REFRESH_LOCK_WAIT;
    use tokio::sync::Notify;

    let future_exp = (Utc::now() + ChronoDuration::hours(2)).to_rfc3339();
    let c1 = KiroCredentials {
        id: Some(1),
        priority: 0,
        access_token: Some("tok-1".to_string()),
        expires_at: Some(future_exp.clone()),
        reserve_credits: Some(100.0),
        ..Default::default()
    };
    let c2 = KiroCredentials {
        id: Some(2),
        priority: 1,
        access_token: Some("tok-2".to_string()),
        expires_at: Some(future_exp),
        ..Default::default()
    };

    let manager = Arc::new(
        MultiTokenManager::new(Config::default(), vec![c1, c2], None, None, true).unwrap(),
    );

    // 模拟 Admin 余额查询占用 #1 的 singleflight 刷新锁
    let refresh_lock = manager.balance_refresh_lock_for(1);
    let refresh_guard = refresh_lock.lock().await;
    let waiting_notify = Arc::new(Notify::new());

    let mgr_clone = Arc::clone(&manager);
    let notify_clone = Arc::clone(&waiting_notify);
    let acquire_task = tokio::spawn(BEFORE_REFRESH_LOCK_WAIT.scope(notify_clone, async move {
        mgr_clone.acquire_context(None).await
    }));

    // 显式等待 acquire_context 已完成选号 #1 并进入等待刷新锁的路径
    waiting_notify.notified().await;
    tokio::task::yield_now().await;

    // 等待刷新锁期间，管理员手动禁用 #1
    {
        let mut entries = manager.entries.lock();
        entries[0].disabled = true;
        entries[0].disabled_reason = Some(DisabledReason::Manual);
    }

    // 释放刷新锁：调度不得放行已被手动禁用的 #1，必须自动改选 #2
    drop(refresh_guard);
    let ctx = acquire_task.await.unwrap().unwrap();
    assert_eq!(
        ctx.id, 2,
        "等待刷新锁期间被手动禁用的 #1 不得放行，应改选 #2"
    );
}

#[tokio::test]
async fn ensure_within_reserve_without_rule_rejects_disabled_or_replaced_account() {
    let future_exp = (Utc::now() + ChronoDuration::hours(2)).to_rfc3339();
    let c1 = KiroCredentials {
        id: Some(1),
        priority: 0,
        access_token: Some("tok-1".to_string()),
        expires_at: Some(future_exp),
        ..Default::default()
    };

    let manager = MultiTokenManager::new(Config::default(), vec![c1], None, None, true).unwrap();
    let initial_ver = manager.entries.lock()[0].identity_version;

    // 选号后、校验前被手动禁用：即使无保留规则也不得放行
    {
        let mut entries = manager.entries.lock();
        entries[0].disabled = true;
        entries[0].disabled_reason = Some(DisabledReason::Manual);
    }
    assert!(
        !manager.ensure_within_reserve(1, initial_ver).await,
        "无保留规则账号被手动禁用后不得放行"
    );

    // 恢复启用但同 ID 凭据身份已替换：旧身份版本不得放行，新身份版本可放行
    {
        let mut entries = manager.entries.lock();
        entries[0].disabled = false;
        entries[0].disabled_reason = None;
        entries[0].identity_version = initial_ver + 1;
    }
    assert!(
        !manager.ensure_within_reserve(1, initial_ver).await,
        "无保留规则账号身份版本变更后，旧 CallContext 不得放行"
    );
    assert!(
        manager.ensure_within_reserve(1, initial_ver + 1).await,
        "启用且身份版本匹配的无保留规则账号应正常放行"
    );
}

#[tokio::test]
async fn ensure_within_reserve_without_rule_picks_up_newly_added_rule() {
    let future_exp = (Utc::now() + ChronoDuration::hours(2)).to_rfc3339();
    let c1 = KiroCredentials {
        id: Some(1),
        priority: 0,
        access_token: Some("tok-1".to_string()),
        expires_at: Some(future_exp),
        ..Default::default()
    };

    let manager = MultiTokenManager::new(Config::default(), vec![c1], None, None, true).unwrap();
    let initial_ver = manager.entries.lock()[0].identity_version;

    // 已有新鲜余额快照：总额 1000，已用 920（剩余 80）
    let usage = mock_usage(1000.0, 920.0, None);
    manager.update_balance_snapshot_for_identity(1, initial_ver, 0.0, 0, &usage);

    // 选号时无规则，但在进入 ensure_within_reserve 前管理员新增了 100 保留底线
    {
        let mut entries = manager.entries.lock();
        entries[0].credentials.reserve_credits = Some(100.0);
    }

    assert!(
        !manager.ensure_within_reserve(1, initial_ver).await,
        "校验前新增保留规则且余额已触线时，应立即拦截"
    );
    let entry = &manager.entries.lock()[0];
    assert!(entry.disabled);
    assert_eq!(
        entry.disabled_reason,
        Some(DisabledReason::QuotaLimitReached)
    );
}

#[tokio::test]
async fn ensure_within_reserve_does_not_queue_behind_inflight_refresh_when_baseline_known() {
    let future_exp = (Utc::now() + ChronoDuration::hours(2)).to_rfc3339();
    let c1 = KiroCredentials {
        id: Some(1),
        priority: 0,
        access_token: Some("tok-1".to_string()),
        expires_at: Some(future_exp),
        reserve_credits: Some(100.0),
        ..Default::default()
    };
    let manager = MultiTokenManager::new(Config::default(), vec![c1], None, None, true).unwrap();
    let ver = manager.entries.lock()[0].identity_version;

    // Known 基准剩余 900（远高于底线 100），本地扣减 25 超过 20 的校准阈值，快照判为需刷新
    manager.update_balance_snapshot_for_identity(1, ver, 0.0, 0, &mock_usage(1_000.0, 100.0, None));
    manager.record_credits_used_for_identity(1, Some(ver), 25.0);

    // 模拟另一个刷新（如 Admin 查询）正占用该账号的刷新锁
    let lock = manager.balance_refresh_lock_for(1);
    let _inflight = lock.lock().await;

    let allowed = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        manager.ensure_within_reserve(1, ver),
    )
    .await
    .expect("已有 Known 基准时不应排队等待在途刷新");
    assert!(allowed, "未触线账号应按本地快照直接放行");
}

#[test]
fn cold_start_metering_does_not_drop_inflight_first_usage_snapshot() {
    let c1 = KiroCredentials {
        id: Some(1),
        reserve_credits: Some(100.0),
        ..Default::default()
    };
    let manager = MultiTokenManager::new(Config::default(), vec![c1], None, None, true).unwrap();

    // 模拟首个 getUsageLimits 查询发起时快照尚不存在（started_seq = 0）
    let started_seq = 0u64;
    // 查询在途期间，另一并发请求完成了 metering 扣减，插入 Unknown 占位快照
    manager.record_credits_used_for_identity(1, Some(0), 25.0);

    // 首个上游余额响应返回并携带 started_seq = 0，不应被误判为乱序旧响应丢弃
    manager.update_balance_snapshot_for_identity(
        1,
        0,
        0.0,
        started_seq,
        &mock_usage(1_000.0, 400.0, None),
    );

    let snap = manager.balance_snapshots.lock().get(&1).unwrap().clone();
    assert!(
        matches!(snap.state, BalanceSnapshotState::Known { usage_limit, current_usage, .. } if usage_limit == 1_000.0 && current_usage == 400.0),
        "冷启动并发 metering 不得阻断首次上游 Known 快照落地"
    );
    assert_eq!(snap.local_delta_credits, 25.0);
}
