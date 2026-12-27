//! 用量追踪模块测试（原 usage.rs 内联测试搬移）

use crate::model::usage::outcome::{OUTCOME_CLIENT_ABORTED, OUTCOME_FAILED, OutcomeOptions};
use crate::model::usage::{
    RecordOptions, RequestGuard, UsageTracker, calculate_cost, credits_for_cache_read,
    get_claude_credit_rates, get_k_ref, infer_cache_read_from_credits, refine_prefix_cache_read,
};
use std::collections::HashMap;
use std::sync::Arc;

/// 每个测试使用独立目录隔离明细文件与累计基数文件（api_key_lifetime.json
/// 固定落在明细同目录，仅隔离文件名会让所有测试共享/互踩同一累计文件）
fn temp_usage_path(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "kiro2cc_usage_test_{}_{}",
        name,
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("api_key_usage.json")
}

/// 清理测试独立目录（明细与累计基数同目录）
fn cleanup_usage_path(path: &std::path::Path) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[tokio::test]
async fn test_get_total_credits_uses_real_credits_when_present() {
    let path = temp_usage_path("credits_present");
    let tracker = UsageTracker::load(&path).unwrap();
    // credits_used 显式提供时，应直接累加该值而非回退估算
    tracker.record(
        1,
        "claude-opus-4.6".to_string(),
        1000,
        100,
        RecordOptions {
            credits_used: Some(3.43),
            ..Default::default()
        },
    );
    tracker.record(
        1,
        "claude-opus-4.6".to_string(),
        1000,
        100,
        RecordOptions {
            credits_used: Some(1.0),
            ..Default::default()
        },
    );
    assert!((tracker.get_total_credits(1) - 4.43).abs() < 1e-9);
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_get_total_credits_falls_back_to_estimated_cost_times_k_ref() {
    let path = temp_usage_path("credits_fallback");
    let tracker = UsageTracker::load(&path).unwrap();
    // 旧记录无 credits_used 时按 estimated_cost * k_ref 回退估算
    tracker.record(
        1,
        "claude-sonnet-4.5".to_string(),
        1_000_000,
        0,
        RecordOptions::default(),
    );
    let expected_cost = calculate_cost("claude-sonnet-4.5", 1_000_000, 0);
    let expected_credits = expected_cost * get_k_ref("claude-sonnet-4.5");
    assert!((tracker.get_total_credits(1) - expected_credits).abs() < 1e-9);
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_get_total_credits_only_counts_matching_api_key() {
    let path = temp_usage_path("credits_scoped");
    let tracker = UsageTracker::load(&path).unwrap();
    tracker.record(
        1,
        "claude-opus-4.6".to_string(),
        100,
        10,
        RecordOptions {
            credits_used: Some(5.0),
            ..Default::default()
        },
    );
    tracker.record(
        2,
        "claude-opus-4.6".to_string(),
        100,
        10,
        RecordOptions {
            credits_used: Some(99.0),
            ..Default::default()
        },
    );
    assert!((tracker.get_total_credits(1) - 5.0).abs() < 1e-9);
    assert!((tracker.get_total_credits(2) - 99.0).abs() < 1e-9);
    assert_eq!(tracker.get_total_credits(3), 0.0);
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_get_summary_total_credits_matches_get_total_credits() {
    let path = temp_usage_path("summary_credits");
    let tracker = UsageTracker::load(&path).unwrap();
    tracker.record(
        1,
        "claude-opus-4.8".to_string(),
        500,
        50,
        RecordOptions {
            credits_used: Some(2.5),
            ..Default::default()
        },
    );
    let summary = tracker.get_summary(1);
    assert!((summary.total_credits - tracker.get_total_credits(1)).abs() < 1e-9);
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_record_effort_persisted_and_none_fallback() {
    let path = temp_usage_path("effort_field");
    let tracker = UsageTracker::load(&path).unwrap();
    tracker.record(
        1,
        "claude-opus-4.8".to_string(),
        100,
        10,
        RecordOptions {
            effort: Some("xhigh".to_string()),
            ..Default::default()
        },
    );
    tracker.record(
        1,
        "claude-sonnet-4.5".to_string(),
        100,
        10,
        RecordOptions::default(),
    );
    tracker.record(
        1,
        "claude-opus-4.6".to_string(),
        100,
        10,
        RecordOptions {
            credential_id: Some(7),
            first_token_ms: Some(1234),
            duration_ms: Some(5678),
            ..Default::default()
        },
    );
    let page = tracker.get_records_paged(1, 1, 10, &HashMap::new());
    assert_eq!(page.records.len(), 3);
    // 有 effort 的记录映射到 UsageRecordItem
    assert!(
        page.records
            .iter()
            .any(|r| r.effort.as_deref() == Some("xhigh"))
    );
    // None 兜底：未传 output_config 的旧请求 effort 保持 None
    assert!(page.records.iter().any(|r| r.effort.is_none()));
    // 带耗时的记录：record() 入参 → 分页 DTO 的 Some 值透传（按值 find 定位，
    // 不依赖 newest-first 排序在纳秒同刻并列时的稳定性）
    let timed = page
        .records
        .iter()
        .find(|r| r.first_token_ms == Some(1234))
        .expect("带耗时的记录应在分页结果中");
    assert_eq!(timed.duration_ms, Some(5678));
    // 未传耗时的旧记录兜底为 None（前两条 effort 测试记录均无耗时）
    assert!(
        page.records[1..3]
            .iter()
            .all(|r| r.first_token_ms.is_none() && r.duration_ms.is_none())
    );
    cleanup_usage_path(&path);
}

#[test]
fn test_usage_record_duration_serde_compat() {
    // 新字段序列化：camelCase + None 时省略
    let record = crate::model::usage::UsageRecord {
        api_key_id: 1,
        credential_id: None,
        codex_account_label: None,
        codex: None,
        model: "claude-opus-4.6".to_string(),
        input_tokens: 100,
        output_tokens: 10,
        estimated_cost: 0.0,
        credits_used: None,
        cache_read_input_tokens: None,
        cache_creation_input_tokens: None,
        cache_creation_5m_input_tokens: 0,
        cache_creation_1h_input_tokens: 0,
        created_at: chrono::Utc::now(),
        client_ip: None,
        effort: None,
        first_token_ms: Some(1234),
        duration_ms: Some(5678),
        thinking_token_count: None,
        is_stream: None,
        user_agent: None,
        outcome: None,
        error_message: None,
        protocol: None,
    };
    let json = serde_json::to_value(&record).unwrap();
    assert_eq!(json["firstTokenMs"], 1234);
    assert_eq!(json["durationMs"], 5678);
    // None 时省略（与既有 Option 字段同构）
    assert!(json.get("thinkingTokenCount").is_none());
    assert!(json.get("isStream").is_none());

    // 旧数据（无新字段）反序列化兼容
    let old_json = serde_json::json!({
        "apiKeyId": 1,
        "model": "claude-opus-4.6",
        "inputTokens": 100,
        "outputTokens": 10,
        "estimatedCost": 0.0,
        "cacheCreation5mInputTokens": 0,
        "cacheCreation1hInputTokens": 0,
        "createdAt": "2026-01-01T00:00:00Z"
    });
    let parsed: crate::model::usage::UsageRecord = serde_json::from_value(old_json).unwrap();
    assert_eq!(parsed.first_token_ms, None);
    assert_eq!(parsed.duration_ms, None);
    assert_eq!(parsed.thinking_token_count, None);
    assert_eq!(parsed.is_stream, None);
}

#[test]
fn test_usage_record_thinking_token_serde_compat() {
    // Some 值序列化为 camelCase thinkingTokenCount
    let record = crate::model::usage::UsageRecord {
        api_key_id: 1,
        credential_id: None,
        codex_account_label: None,
        codex: None,
        model: "claude-opus-4.6".to_string(),
        input_tokens: 100,
        output_tokens: 10,
        estimated_cost: 0.0,
        credits_used: None,
        cache_read_input_tokens: None,
        cache_creation_input_tokens: None,
        cache_creation_5m_input_tokens: 0,
        cache_creation_1h_input_tokens: 0,
        created_at: chrono::Utc::now(),
        client_ip: None,
        effort: None,
        first_token_ms: None,
        duration_ms: None,
        thinking_token_count: Some(1034),
        is_stream: Some(true),
        user_agent: Some("claude-cli/2.1.5 (external, cli)".to_string()),
        outcome: None,
        error_message: None,
        protocol: None,
    };
    let json = serde_json::to_value(&record).unwrap();
    assert_eq!(json["thinkingTokenCount"], 1034);
    assert_eq!(json["userAgent"], "claude-cli/2.1.5 (external, cli)");
    assert_eq!(json["isStream"], true);

    // 旧数据（无该字段）反序列化为 None
    let old_json = serde_json::json!({
        "apiKeyId": 1,
        "model": "claude-opus-4.6",
        "inputTokens": 100,
        "outputTokens": 10,
        "estimatedCost": 0.0,
        "cacheCreation5mInputTokens": 0,
        "cacheCreation1hInputTokens": 0,
        "createdAt": "2026-01-01T00:00:00Z"
    });
    let parsed: crate::model::usage::UsageRecord = serde_json::from_value(old_json).unwrap();
    assert_eq!(parsed.thinking_token_count, None);
    assert_eq!(parsed.is_stream, None);
    assert_eq!(parsed.user_agent, None);
}

/// user_agent 落库与分页透传：UA 值应完整传递到分页 DTO
#[tokio::test]
async fn test_record_user_agent_persisted_and_paged() {
    let path = temp_usage_path("user_agent_field");
    let tracker = UsageTracker::load(&path).unwrap();
    tracker.record(
        1,
        "claude-opus-4.6".to_string(),
        100,
        10,
        RecordOptions {
            user_agent: Some("claude-cli/2.1.5 (external, cli)".to_string()),
            ..Default::default()
        },
    );
    let page = tracker.get_records_paged(1, 1, 10, &HashMap::new());
    assert_eq!(page.records.len(), 1);
    assert_eq!(
        page.records[0].user_agent.as_deref(),
        Some("claude-cli/2.1.5 (external, cli)")
    );
    // daily 路径透传：同一条记录经 get_records_paged_by_date 查询 UA 同样在
    let cst_today = {
        let cst = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
        chrono::Utc::now()
            .with_timezone(&cst)
            .format("%Y-%m-%d")
            .to_string()
    };
    let daily = tracker.get_records_paged_by_date(&cst_today, 1, 10, &HashMap::new());
    assert_eq!(daily.records.len(), 1);
    assert_eq!(
        daily.records[0].user_agent.as_deref(),
        Some("claude-cli/2.1.5 (external, cli)")
    );
    cleanup_usage_path(&path);
}

/// 构造指定 UTC 时间戳的记录并直接注入（绕过 record() 的 Utc::now()，
/// 供 date_range 系列测试控制记录的 CST 归属日）
fn inject_record_at(tracker: &UsageTracker, created_at: chrono::DateTime<chrono::Utc>) {
    inject_record_at_with_protocol(tracker, created_at, None);
}

/// 同 [`inject_record_at`]，额外指定入口协议（协议透传测试用）
fn inject_record_at_with_protocol(
    tracker: &UsageTracker,
    created_at: chrono::DateTime<chrono::Utc>,
    protocol: Option<&str>,
) {
    let record = crate::model::usage::UsageRecord {
        api_key_id: 1,
        credential_id: None,
        codex_account_label: None,
        codex: None,
        model: "claude-opus-4.6".to_string(),
        input_tokens: 100,
        output_tokens: 10,
        estimated_cost: 0.0,
        credits_used: None,
        cache_read_input_tokens: None,
        cache_creation_input_tokens: None,
        cache_creation_5m_input_tokens: 0,
        cache_creation_1h_input_tokens: 0,
        created_at,
        client_ip: None,
        effort: None,
        first_token_ms: None,
        duration_ms: None,
        thinking_token_count: None,
        is_stream: None,
        user_agent: None,
        outcome: None,
        error_message: None,
        protocol: protocol.map(str::to_string),
    };
    tracker.daily.write().add(&record);
    tracker.records.write().push(record);
}

/// 注入一条指定 API Key / 账号的日汇总记录（key 维度区间聚合测试用）
fn inject_key_record_at(
    tracker: &UsageTracker,
    api_key_id: u32,
    credential_id: Option<u64>,
    created_at: chrono::DateTime<chrono::Utc>,
    estimated_cost: f64,
    credits_used: Option<f64>,
) {
    let record = crate::model::usage::UsageRecord {
        api_key_id,
        credential_id,
        codex_account_label: None,
        codex: None,
        model: "claude-opus-4.6".to_string(),
        input_tokens: 100,
        output_tokens: 10,
        estimated_cost,
        credits_used,
        cache_read_input_tokens: None,
        cache_creation_input_tokens: None,
        cache_creation_5m_input_tokens: 0,
        cache_creation_1h_input_tokens: 0,
        created_at,
        client_ip: None,
        effort: None,
        first_token_ms: None,
        duration_ms: None,
        thinking_token_count: None,
        is_stream: None,
        user_agent: None,
        outcome: None,
        error_message: None,
        protocol: None,
    };
    tracker.daily.write().add(&record);
    tracker.writer.mark_dirty();
}

/// 解析 RFC3339 UTC 时间戳（比手拼 NaiveDateTime+TimeZone 可读）
fn utc_at(s: &str) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::parse_from_rfc3339(s)
        .unwrap()
        .with_timezone(&chrono::Utc)
}

/// 注入归属指定账号、指定时间戳的记录（用于验证「不限日期」聚合确实跨日累加，
/// 以及账号隔离）。固定 100 输入 / 10 输出 token，便于断言行数。
fn inject_credential_record_at(
    tracker: &UsageTracker,
    credential_id: u64,
    created_at: chrono::DateTime<chrono::Utc>,
    estimated_cost: f64,
    credits_used: Option<f64>,
) {
    let record = crate::model::usage::UsageRecord {
        api_key_id: 1,
        credential_id: Some(credential_id),
        codex_account_label: None,
        codex: None,
        model: "claude-opus-4.6".to_string(),
        input_tokens: 100,
        output_tokens: 10,
        estimated_cost,
        credits_used,
        cache_read_input_tokens: None,
        cache_creation_input_tokens: None,
        cache_creation_5m_input_tokens: 0,
        cache_creation_1h_input_tokens: 0,
        created_at,
        client_ip: None,
        effort: None,
        first_token_ms: None,
        duration_ms: None,
        thinking_token_count: None,
        is_stream: None,
        user_agent: None,
        outcome: None,
        error_message: None,
        protocol: None,
    };
    tracker.daily.write().add(&record);
    tracker.records.write().push(record);
}

/// date_range：from == to 时区间版与单日版结果等价（单日版已改为区间版薄包装，
/// 此测试锁住等价性防回归）。
/// 等价性前提：结果未触及截断上限——单日版截断 2000 / 区间版截断 10000，
/// 总条数落在 2001~10000 时两者不等价，不在本测试覆盖范围
#[tokio::test]
async fn test_date_range_from_eq_to_equivalent_to_daily() {
    let path = temp_usage_path("date_range_equiv");
    let tracker = UsageTracker::load(&path).unwrap();
    // 三天（CST）各两条
    inject_record_at(&tracker, utc_at("2026-10-01T02:00:00Z")); // CST 10-01 10:00
    inject_record_at(&tracker, utc_at("2026-10-01T10:00:00Z")); // CST 10-01 18:00
    inject_record_at(&tracker, utc_at("2026-10-02T02:00:00Z"));
    inject_record_at(&tracker, utc_at("2026-10-02T10:00:00Z"));
    inject_record_at(&tracker, utc_at("2026-10-03T02:00:00Z"));
    inject_record_at(&tracker, utc_at("2026-10-03T10:00:00Z"));

    for date in ["2026-10-01", "2026-10-02", "2026-10-03"] {
        let daily = tracker.get_records_paged_by_date(date, 1, 10, &HashMap::new());
        let ranged = tracker.get_records_paged_by_date_range(date, date, 1, 10, &HashMap::new());
        assert_eq!(ranged.total, daily.total);
        assert_eq!(ranged.total_pages, daily.total_pages);
        assert_eq!(ranged.page, daily.page);
        assert_eq!(ranged.page_size, daily.page_size);
        let ranged_times: Vec<_> = ranged.records.iter().map(|r| r.created_at).collect();
        let daily_times: Vec<_> = daily.records.iter().map(|r| r.created_at).collect();
        assert_eq!(ranged_times, daily_times);
    }
    cleanup_usage_path(&path);
}

/// date_range：闭区间含两端日，边界日各含记录时全部返回且按时间降序
#[tokio::test]
async fn test_date_range_inclusive_boundary_days() {
    let path = temp_usage_path("date_range_boundary");
    let tracker = UsageTracker::load(&path).unwrap();
    inject_record_at(&tracker, utc_at("2026-10-01T16:00:00Z")); // CST 10-02 00:00（区间首日）
    inject_record_at(&tracker, utc_at("2026-10-01T18:00:00Z")); // CST 10-02 02:00
    inject_record_at(&tracker, utc_at("2026-10-02T18:00:00Z")); // CST 10-03 02:00（中间日）
    inject_record_at(&tracker, utc_at("2026-10-03T16:00:00Z")); // CST 10-04 00:00（区间末日）
    inject_record_at(&tracker, utc_at("2026-10-05T02:00:00Z")); // CST 10-05（区间外）

    let page =
        tracker.get_records_paged_by_date_range("2026-10-02", "2026-10-04", 1, 10, &HashMap::new());
    assert_eq!(page.total, 4);
    assert_eq!(page.total_pages, 1);
    let times: Vec<_> = page.records.iter().map(|r| r.created_at).collect();
    assert!(times.windows(2).all(|w| w[0] >= w[1])); // 降序
    assert!(times.contains(&utc_at("2026-10-01T16:00:00Z"))); // 首日边界含
    assert!(times.contains(&utc_at("2026-10-03T16:00:00Z"))); // 末日边界含
    cleanup_usage_path(&path);
}

/// date_range：跨 CST 午夜记录按 CST 归属日过滤（UTC 15:30/16:30 分归 CST 前后日）
#[tokio::test]
async fn test_date_range_cross_cst_midnight_attribution() {
    let path = temp_usage_path("date_range_midnight");
    let tracker = UsageTracker::load(&path).unwrap();
    inject_record_at(&tracker, utc_at("2026-10-01T15:30:00Z")); // CST 10-01 23:30
    inject_record_at(&tracker, utc_at("2026-10-01T16:30:00Z")); // CST 10-02 00:30

    let day1 =
        tracker.get_records_paged_by_date_range("2026-10-01", "2026-10-01", 1, 10, &HashMap::new());
    assert_eq!(day1.total, 1);
    assert_eq!(day1.records[0].created_at, utc_at("2026-10-01T15:30:00Z"));

    let day2 =
        tracker.get_records_paged_by_date_range("2026-10-02", "2026-10-02", 1, 10, &HashMap::new());
    assert_eq!(day2.total, 1);
    assert_eq!(day2.records[0].created_at, utc_at("2026-10-01T16:30:00Z"));

    let both =
        tracker.get_records_paged_by_date_range("2026-10-01", "2026-10-02", 1, 10, &HashMap::new());
    assert_eq!(both.total, 2);
    assert_eq!(both.records[0].created_at, utc_at("2026-10-01T16:30:00Z")); // 降序：更晚在前
    assert_eq!(both.records[1].created_at, utc_at("2026-10-01T15:30:00Z"));
    cleanup_usage_path(&path);
}

/// date_range：无匹配记录返回空页（total=0、total_pages=0）
#[tokio::test]
async fn test_date_range_empty_result() {
    let path = temp_usage_path("date_range_empty");
    let tracker = UsageTracker::load(&path).unwrap();
    inject_record_at(&tracker, utc_at("2026-10-05T02:00:00Z"));
    let page =
        tracker.get_records_paged_by_date_range("2026-10-01", "2026-10-03", 1, 10, &HashMap::new());
    assert!(page.records.is_empty());
    assert_eq!(page.total, 0);
    assert_eq!(page.total_pages, 0);
    assert_eq!(page.page, 1);
    cleanup_usage_path(&path);
}

/// date_range：page_size 越界钳制到 [1, 500]（与单日端点一致）
#[tokio::test]
async fn test_date_range_page_size_clamp() {
    let path = temp_usage_path("date_range_clamp");
    let tracker = UsageTracker::load(&path).unwrap();
    inject_record_at(&tracker, utc_at("2026-10-02T02:00:00Z"));
    inject_record_at(&tracker, utc_at("2026-10-02T06:00:00Z"));
    inject_record_at(&tracker, utc_at("2026-10-02T10:00:00Z"));

    let zero =
        tracker.get_records_paged_by_date_range("2026-10-02", "2026-10-02", 1, 0, &HashMap::new());
    assert_eq!(zero.page_size, 1);
    assert_eq!(zero.records.len(), 1);
    assert_eq!(zero.total_pages, 3);

    let huge = tracker.get_records_paged_by_date_range(
        "2026-10-02",
        "2026-10-02",
        1,
        9999,
        &HashMap::new(),
    );
    assert_eq!(huge.page_size, 500);
    assert_eq!(huge.records.len(), 3);
    assert_eq!(huge.total_pages, 1);
    cleanup_usage_path(&path);
}

/// date_range：区间匹配超 10000 条时降序保留最新 10000 条再分页
#[tokio::test]
async fn test_date_range_truncate_over_limit() {
    let path = temp_usage_path("date_range_truncate");
    let tracker = UsageTracker::load(&path).unwrap();
    // 注入 10005 条（CST 10-02 全天，毫秒递增）：最早的 5 条应被截掉
    let base = utc_at("2026-10-02T00:00:00Z");
    for i in 0..10005 {
        inject_record_at(&tracker, base + chrono::Duration::milliseconds(i));
    }
    let first = tracker.get_records_paged_by_date_range(
        "2026-10-02",
        "2026-10-02",
        1,
        100,
        &HashMap::new(),
    );
    assert_eq!(first.total, 10_000);
    assert_eq!(first.total_pages, 100);
    assert_eq!(
        first.records[0].created_at,
        base + chrono::Duration::milliseconds(10004)
    ); // 首页首条 = 全局最新
    let last = tracker.get_records_paged_by_date_range(
        "2026-10-02",
        "2026-10-02",
        100,
        100,
        &HashMap::new(),
    );
    assert_eq!(last.records.len(), 100);
    assert_eq!(
        last.records[99].created_at,
        base + chrono::Duration::milliseconds(5)
    ); // 末页末条 = 截断后最旧（i=5，恰被截掉最早 5 条）

    let daily = tracker.get_records_paged_by_date("2026-10-02", 1, 100, &HashMap::new());
    assert_eq!(daily.total, 2000);
    let summaries = tracker.get_daily_summaries();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].total_requests, 10005);
    assert_eq!(summaries[0].total_input_tokens, 1_000_500);
    assert_eq!(summaries[0].total_output_tokens, 100_050);
    cleanup_usage_path(&path);
}

#[test]
fn test_get_k_ref_opus_5() {
    assert_eq!(get_k_ref("claude-opus-5"), 2.36);
    assert_eq!(get_k_ref("claude-opus-5-thinking"), 2.36);
    assert_eq!(get_k_ref("Claude-Opus-5"), 2.36);

    // 回归：其他档位不变
    assert_eq!(get_k_ref("claude-opus-4-7"), 2.36);
    assert_eq!(get_k_ref("claude-opus-4-8"), 2.36);
    assert_eq!(get_k_ref("claude-opus-4-6"), 1.90);
    assert_eq!(get_k_ref("claude-opus-4-5"), 1.90);
    assert_eq!(get_k_ref("claude-sonnet-5"), 1.43);
    assert_eq!(get_k_ref("claude-sonnet-4.6"), 1.43);
    assert_eq!(get_k_ref("claude-haiku-4.5"), 1.43);
}

#[test]
fn test_get_k_ref_haiku_5_5() {
    // haiku 5.5 沿用 haiku 默认档（暂无 credits 实测系数）
    assert_eq!(get_k_ref("claude-haiku-5.5"), 1.43);
    assert_eq!(get_k_ref("claude-haiku-5-5"), 1.43);
    assert_eq!(get_k_ref("claude-haiku-5-5-thinking"), 1.43);
}

#[test]
fn test_pricing_5_6_matches_5_5() {
    for (new, old) in [
        ("claude-opus-5.6", "claude-opus-5.5"),
        ("claude-sonnet-5.6", "claude-sonnet-5.5"),
    ] {
        assert!(
            (calculate_cost(new, 1_000_000, 1_000_000) - calculate_cost(old, 1_000_000, 1_000_000))
                .abs()
                < 1e-9,
            "{new} 估算费用应与 {old} 一致"
        );
        assert_eq!(
            get_claude_credit_rates(new, 10_000),
            get_claude_credit_rates(old, 10_000)
        );
        assert_eq!(get_k_ref(new), get_k_ref(old));
    }
    assert_eq!(
        get_claude_credit_rates("claude-opus-5-6", 10_000),
        get_claude_credit_rates("claude-opus-5.5", 10_000)
    );
    assert_eq!(
        get_claude_credit_rates("claude-sonnet-5-6", 10_000),
        get_claude_credit_rates("claude-sonnet-5.5", 10_000)
    );
}

#[test]
fn test_pricing_haiku_5_5() {
    // 低档（≤100K）：1M output 单独不触发跳档（阈值只判 input）
    assert!((calculate_cost("claude-haiku-5.5", 0, 1_000_000) - 0.50).abs() < 1e-9);

    // 回归：haiku 4.5 定价不变（1 + 5 = 6.0）
    assert!((calculate_cost("claude-haiku-4.5", 1_000_000, 1_000_000) - 6.0).abs() < 1e-9);

    // 回归：连字符别名与映射层口径一致（曾按 4.5 定价高估 10 倍）
    // 取 50K 输入以留在低档，避免与跳档测试混淆
    assert!((calculate_cost("claude-haiku-5-5", 50_000, 0) - 0.005).abs() < 1e-9);
}

#[test]
fn test_pricing_haiku_5_5_long_context_tier() {
    // 整档跳价：超 100K 时**整个请求**按高档，非超出部分累进
    // 200_000 input + 1_000 output = 0.5*0.2 + 2.5*0.001 = 0.1025
    assert!(
        (calculate_cost("claude-haiku-5.5", 200_000, 1_000) - 0.1025).abs() < 1e-9,
        "超阈值应整档跳价至 $0.50/$2.50"
    );

    // 边界：100_000 走低档，100_001 跳高档
    assert!(
        (calculate_cost("claude-haiku-5.5", 100_000, 0) - 0.01).abs() < 1e-9,
        "恰好 100K 仍属低档"
    );
    assert!(
        (calculate_cost("claude-haiku-5.5", 100_001, 0) - 0.0500005).abs() < 1e-9,
        "超过 100K 即整档跳价"
    );

    // 别名口径一致
    assert!(
        (calculate_cost("Claude Haiku 5.5", 200_000, 0) - 0.10).abs() < 1e-9,
        "空格别名同样跳档"
    );
    // 点号变体（回归：谓词改写曾丢失点号写法，会回退 4.5 定价高估 10 倍）
    assert!(
        (calculate_cost("claude-haiku.5.5", 200_000, 0) - 0.10).abs() < 1e-9,
        "点号别名同样跳档"
    );

    // 回归：haiku 4.5 无分档，1M 输入仍按低档单档计价
    assert!((calculate_cost("claude-haiku-4.5", 1_000_000, 0) - 1.0).abs() < 1e-9);
}

/// is_stream 落库与分页透传：流式/非流式两种取值均应完整传递到分页 DTO
#[tokio::test]
async fn test_record_is_stream_persisted_and_paged() {
    let path = temp_usage_path("is_stream_field");
    let tracker = UsageTracker::load(&path).unwrap();
    tracker.record(
        1,
        "claude-opus-4.6".to_string(),
        100,
        10,
        RecordOptions {
            is_stream: Some(true),
            ..Default::default()
        },
    );
    tracker.record(
        1,
        "claude-opus-4.6".to_string(),
        100,
        10,
        RecordOptions {
            is_stream: Some(false),
            ..Default::default()
        },
    );
    let page = tracker.get_records_paged(1, 1, 10, &HashMap::new());
    assert_eq!(page.records.len(), 2);
    // 两种取值均透传到 UsageRecordItem（按值断言，不依赖排序）
    assert!(page.records.iter().any(|r| r.is_stream == Some(true)));
    assert!(page.records.iter().any(|r| r.is_stream == Some(false)));
    cleanup_usage_path(&path);
}

/// 回归：明细超过 MAX_RECORDS_PER_KEY 被裁剪后，total_requests 仍持续增长
/// （历史缺陷：直接数现存记录条数导致请求数封顶 10,000）
#[tokio::test]
async fn test_total_requests_not_capped_by_record_pruning() {
    let path = temp_usage_path("pruning_not_capped");
    let tracker = UsageTracker::load(&path).unwrap();
    // 记录上限 + 5 条：应裁掉最老的 5 条并累计进基数
    let total = crate::model::usage::MAX_RECORDS_PER_KEY_FOR_TEST + 5;
    for _ in 0..total {
        tracker.record(
            9,
            "claude-opus-4.6".to_string(),
            10,
            10,
            RecordOptions::default(),
        );
    }
    let summary = tracker.get_summary(9);
    assert_eq!(summary.total_requests, total as u64);
    // 现存明细恰好为上限条数
    cleanup_usage_path(&path);
}

/// 回归：reset 后请求数从 0 重新计数（基数同步清零）
#[tokio::test]
async fn test_reset_clears_lifetime_base() {
    let path = temp_usage_path("reset_clears_base");
    let tracker = UsageTracker::load(&path).unwrap();
    for _ in 0..(crate::model::usage::MAX_RECORDS_PER_KEY_FOR_TEST + 3) {
        tracker.record(
            8,
            "claude-opus-4.6".to_string(),
            10,
            10,
            RecordOptions::default(),
        );
    }
    assert!(tracker.get_summary(8).total_requests > 0);
    tracker.reset(8).unwrap();
    assert_eq!(tracker.get_summary(8).total_requests, 0);
    cleanup_usage_path(&path);
}

/// 轮询等待条件成立（后台刷盘是异步的，drop tracker 触发 shutdown 刷盘）
async fn wait_until(mut cond: impl FnMut() -> bool) -> bool {
    for _ in 0..100 {
        if cond() {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    false
}

/// 回归（issue #67）：明细被裁剪后，已结束日期的日报不能倒退。
/// 历史缺陷：日报直接聚合明细缓冲，高流量 Key 的历史记录被新请求逐条挤掉
#[tokio::test]
async fn test_daily_history_not_shrunk_by_record_pruning() {
    let path = temp_usage_path("daily_not_shrunk");
    let tracker = UsageTracker::load(&path).unwrap();
    // 一条「很久以前」的记录（Key 1），之后同 Key 写入超过上限的新记录
    inject_credential_record_at(&tracker, 3, utc_at("2026-01-01T02:00:00Z"), 1.0, Some(2.0));
    let extra = 5;
    for _ in 0..(crate::model::usage::MAX_RECORDS_PER_KEY_FOR_TEST + extra) {
        tracker.record(
            1,
            "claude-opus-4.6".to_string(),
            10,
            10,
            RecordOptions {
                credits_used: Some(0.5),
                ..Default::default()
            },
        );
    }
    // 老记录确实已从明细缓冲中被挤掉
    assert!(
        !tracker
            .records
            .read()
            .iter()
            .any(|r| r.created_at == utc_at("2026-01-01T02:00:00Z"))
    );
    // 但日报仍保留它
    let old = tracker
        .get_daily_summaries()
        .into_iter()
        .find(|d| d.date == "2026-01-01")
        .expect("历史日期不应因明细裁剪而消失");
    assert_eq!(old.total_requests, 1);
    assert!((old.total_credits - 2.0).abs() < 1e-9);
    // 账号汇总同理
    assert_eq!(tracker.get_summary_for_credential(3).total_requests, 1);
    // 当天不再卡在上限：全部请求都计入
    let today_total: u64 = tracker
        .get_daily_summaries()
        .iter()
        .filter(|d| d.date != "2026-01-01")
        .map(|d| d.total_requests)
        .sum();
    assert_eq!(
        today_total,
        (crate::model::usage::MAX_RECORDS_PER_KEY_FOR_TEST + extra) as u64
    );
    cleanup_usage_path(&path);
}

/// 回归（issue #67）：Key 累计 credits / 费用（额度判断数据源）不受明细裁剪影响
#[tokio::test]
async fn test_total_cost_and_credits_not_capped_by_record_pruning() {
    let path = temp_usage_path("totals_not_capped");
    let tracker = UsageTracker::load(&path).unwrap();
    let n = crate::model::usage::MAX_RECORDS_PER_KEY_FOR_TEST + 5;
    for _ in 0..n {
        tracker.record(
            4,
            "claude-opus-4.6".to_string(),
            1000,
            100,
            RecordOptions {
                credits_used: Some(1.0),
                ..Default::default()
            },
        );
    }
    assert!((tracker.get_total_credits(4) - n as f64).abs() < 1e-6);
    let one = calculate_cost("claude-opus-4.6", 1000, 100);
    assert!((tracker.get_total_cost(4) - one * n as f64).abs() < 1e-6);
    let summary = tracker.get_summary(4);
    assert!((summary.total_credits - n as f64).abs() < 1e-6);
    assert_eq!(summary.total_requests, n as u64);
    assert_eq!(summary.total_input_tokens, 1000 * n as i64);
    assert_eq!(summary.by_model.len(), 1);
    assert_eq!(summary.by_model[0].requests, n as u64);
    cleanup_usage_path(&path);
}

/// 账号维度裁剪会删除其他 Key 的明细，但不应影响这些 Key 的统计
#[tokio::test]
async fn test_credential_pruning_does_not_affect_other_keys_stats() {
    let path = temp_usage_path("cred_prune_other_key");
    let tracker = UsageTracker::load(&path).unwrap();
    // Key 2 仅 1 条，且是该账号最老的一条
    tracker.record(
        2,
        "claude-opus-4.6".to_string(),
        10,
        10,
        RecordOptions {
            credential_id: Some(9),
            ..Default::default()
        },
    );
    for _ in 0..(crate::model::usage::MAX_RECORDS_PER_KEY_FOR_TEST + 1) {
        tracker.record(
            1,
            "claude-opus-4.6".to_string(),
            10,
            10,
            RecordOptions {
                credential_id: Some(9),
                ..Default::default()
            },
        );
    }
    assert!(!tracker.records.read().iter().any(|r| r.api_key_id == 2));
    assert_eq!(tracker.get_summary(2).total_requests, 1);
    assert_eq!(
        tracker.get_summary_for_credential(9).total_requests,
        (crate::model::usage::MAX_RECORDS_PER_KEY_FOR_TEST + 2) as u64
    );
    cleanup_usage_path(&path);
}

/// 日汇总持久化后重启不丢：裁剪掉的部分仍计入请求数、credits 与日报
#[tokio::test]
async fn test_daily_aggregate_persisted_across_reload() {
    let path = temp_usage_path("daily_persisted");
    let n = crate::model::usage::MAX_RECORDS_PER_KEY_FOR_TEST + 7;
    {
        let tracker = UsageTracker::load(&path).unwrap();
        for _ in 0..n {
            tracker.record(
                7,
                "claude-opus-4.6".to_string(),
                10,
                10,
                RecordOptions {
                    credits_used: Some(1.0),
                    ..Default::default()
                },
            );
        }
        // drop tracker 关闭通道，后台任务走 graceful shutdown 刷盘
    }
    let daily_path = path.parent().unwrap().join("api_key_daily_usage.json");
    let ready = wait_until(|| {
        // 明细与日汇总都落盘后才算完成（两者由同一轮刷盘写出）
        let records_ready = std::fs::read_to_string(&path)
            .map(|c| {
                serde_json::from_str::<Vec<crate::model::usage::UsageRecord>>(&c)
                    .map(|r| r.len() == crate::model::usage::MAX_RECORDS_PER_KEY_FOR_TEST)
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        records_ready && daily_path.exists()
    })
    .await;
    assert!(ready, "日汇总应在 shutdown 时落盘");

    let tracker2 = UsageTracker::load(&path).unwrap();
    assert_eq!(tracker2.get_summary(7).total_requests, n as u64);
    assert!((tracker2.get_total_credits(7) - n as f64).abs() < 1e-6);
    let total_daily: u64 = tracker2
        .get_daily_summaries()
        .iter()
        .map(|d| d.total_requests)
        .sum();
    assert_eq!(total_daily, n as u64);
    cleanup_usage_path(&path);
}

/// 存量部署首次升级：日汇总文件缺失时由现存明细回填，并落盘供下次启动使用
#[tokio::test]
async fn test_daily_aggregate_backfilled_from_records_when_file_missing() {
    let path = temp_usage_path("daily_backfill");
    let daily_path = path.parent().unwrap().join("api_key_daily_usage.json");
    // 构造「旧版本」状态：只有明细文件，没有日汇总文件
    let seed_records = [("2026-10-01T02:00:00Z", 2.0), ("2026-10-02T02:00:00Z", 3.0)];
    let records: Vec<crate::model::usage::UsageRecord> = seed_records
        .iter()
        .map(|(t, c)| crate::model::usage::UsageRecord {
            api_key_id: 1,
            credential_id: Some(5),
            codex_account_label: None,
            codex: None,
            model: "claude-opus-4.6".to_string(),
            input_tokens: 100,
            output_tokens: 10,
            estimated_cost: 1.0,
            credits_used: Some(*c),
            cache_read_input_tokens: None,
            cache_creation_input_tokens: None,
            cache_creation_5m_input_tokens: 0,
            cache_creation_1h_input_tokens: 0,
            created_at: utc_at(t),
            client_ip: None,
            effort: None,
            first_token_ms: None,
            duration_ms: None,
            thinking_token_count: None,
            is_stream: None,
            user_agent: None,
            outcome: None,
            error_message: None,
            protocol: None,
        })
        .collect();
    std::fs::write(&path, serde_json::to_string(&records).unwrap()).unwrap();
    assert!(!daily_path.exists());

    let tracker = UsageTracker::load(&path).unwrap();
    let days = tracker.get_daily_summaries();
    assert_eq!(days.len(), 2);
    assert!((tracker.get_total_credits(1) - 5.0).abs() < 1e-9);
    assert_eq!(tracker.get_summary_for_credential(5).total_requests, 2);

    // 回填结果会落盘（无需等到下一次请求）
    drop(tracker);
    assert!(wait_until(|| daily_path.exists()).await, "回填后应落盘");
    let tracker2 = UsageTracker::load(&path).unwrap();
    assert_eq!(tracker2.get_daily_summaries().len(), 2);
    cleanup_usage_path(&path);
}

/// 升级前由旧版本裁剪留下的遗留基数（api_key_lifetime.json）仍计入请求数/token，
/// 且新请求不会重复计数
#[tokio::test]
async fn test_legacy_lifetime_base_added_once() {
    let path = temp_usage_path("legacy_base");
    let lifetime = path.parent().unwrap().join("api_key_lifetime.json");
    std::fs::write(
        &lifetime,
        r#"{"6":{"prunedRequests":100,"prunedInputTokens":1000,"prunedOutputTokens":500}}"#,
    )
    .unwrap();
    let tracker = UsageTracker::load(&path).unwrap();
    for _ in 0..3 {
        tracker.record(
            6,
            "claude-opus-4.6".to_string(),
            10,
            10,
            RecordOptions::default(),
        );
    }
    let s = tracker.get_summary(6);
    assert_eq!(s.total_requests, 103);
    assert_eq!(s.total_input_tokens, 1030);
    assert_eq!(s.total_output_tokens, 530);
    // 仅剩遗留基数的 Key 也出现在概览里
    assert!(
        tracker
            .get_all_summaries()
            .iter()
            .any(|s| s.api_key_id == 6)
    );
    cleanup_usage_path(&path);
}

/// 日汇总文件损坏时拒绝启动，避免静默归零后覆盖历史汇总
#[tokio::test]
async fn test_corrupt_daily_file_rejected() {
    let path = temp_usage_path("daily_corrupt");
    std::fs::write(
        path.parent().unwrap().join("api_key_daily_usage.json"),
        "{not json",
    )
    .unwrap();
    assert!(UsageTracker::load(&path).is_err());
    cleanup_usage_path(&path);
}

/// reset 同时清除明细、日汇总与遗留基数，其他 Key 不受影响
#[tokio::test]
async fn test_reset_clears_daily_aggregate_only_for_target_key() {
    let path = temp_usage_path("reset_daily");
    let tracker = UsageTracker::load(&path).unwrap();
    for key in [8, 9] {
        tracker.record(
            key,
            "claude-opus-4.6".to_string(),
            10,
            10,
            RecordOptions {
                credits_used: Some(1.0),
                ..Default::default()
            },
        );
    }
    tracker.reset(8).unwrap();
    assert_eq!(tracker.get_total_credits(8), 0.0);
    assert_eq!(tracker.get_summary(8).total_requests, 0);
    assert!((tracker.get_total_credits(9) - 1.0).abs() < 1e-9);
    let total_daily: u64 = tracker
        .get_daily_summaries()
        .iter()
        .map(|d| d.total_requests)
        .sum();
    assert_eq!(total_daily, 1);
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_daily_summaries_cache_fields() {
    let path = temp_usage_path("daily_cache_fields");
    let tracker = UsageTracker::load(&path).unwrap();
    assert!(tracker.get_daily_summaries().is_empty());
    // 两条记录：(input=1000, cacheRead=800) 与 (input=500, cacheRead=None)
    tracker.record(
        1,
        "claude-opus-4.6".to_string(),
        1000,
        100,
        RecordOptions {
            cache_read_input_tokens: Some(800),
            cache_creation_input_tokens: Some(100),
            ..Default::default()
        },
    );
    tracker.record(
        1,
        "claude-opus-4.6".to_string(),
        500,
        50,
        RecordOptions::default(),
    );

    let summaries = tracker.get_daily_summaries();
    assert_eq!(summaries.len(), 1);
    let s = &summaries[0];
    assert_eq!(s.total_requests, 2);
    assert_eq!(s.total_input_tokens, 1500);
    assert_eq!(s.total_output_tokens, 150);
    assert_eq!(s.total_cache_read_tokens, 800);
    let json = serde_json::to_value(s).unwrap();
    assert_eq!(json["totalOutputTokens"], 150);

    // 凭证维度：cacheRead None 按 0 计入
    tracker.record(
        1,
        "claude-opus-4.6".to_string(),
        200,
        20,
        RecordOptions {
            credential_id: Some(42),
            ..Default::default()
        },
    );
    let cred = tracker.get_today_summary_for_credential(42);
    assert_eq!(cred.total_requests, 1);
    assert_eq!(cred.total_input_tokens, 200);
    assert_eq!(cred.total_cache_read_tokens, 0);

    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_daily_summaries_cross_cst_midnight() {
    let path = temp_usage_path("daily_summaries_midnight");
    let tracker = UsageTracker::load(&path).unwrap();
    inject_record_at(&tracker, utc_at("2026-10-01T15:59:59Z"));
    inject_record_at(&tracker, utc_at("2026-10-01T16:00:00Z"));

    let summaries = tracker.get_daily_summaries();
    assert_eq!(summaries.len(), 2);
    assert_eq!(summaries[0].date, "2026-10-02");
    assert_eq!(summaries[1].date, "2026-10-01");
    for summary in &summaries {
        assert_eq!(summary.total_requests, 1);
        assert_eq!(summary.total_input_tokens, 100);
        assert_eq!(summary.total_output_tokens, 10);
    }
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_daily_summaries_clamp_negative_output_tokens() {
    let path = temp_usage_path("daily_summaries_negative_output");
    let tracker = UsageTracker::load(&path).unwrap();
    for output in [-10, 10] {
        tracker.record(
            1,
            "claude-opus-4.6".to_string(),
            100,
            output,
            RecordOptions::default(),
        );
    }

    let summaries = tracker.get_daily_summaries();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].total_output_tokens, 10);
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_summary_for_credential_covers_all_dates_and_isolates_accounts() {
    let path = temp_usage_path("cred_summary_all_dates");
    let tracker = UsageTracker::load(&path).unwrap();
    // 跨两个 CST 自然日：UTC 10-01 15:30 → CST 10-01 23:30；UTC 10-01 16:30 → CST 10-02 00:30
    inject_credential_record_at(&tracker, 7, utc_at("2026-10-01T15:30:00Z"), 1.0, Some(1.5));
    inject_credential_record_at(&tracker, 7, utc_at("2026-10-01T16:30:00Z"), 2.0, None);
    // 其他账号：过滤失效时 cost / credits_saved / tokens 都会被污染
    inject_credential_record_at(
        &tracker,
        8,
        utc_at("2026-10-01T16:30:00Z"),
        100.0,
        Some(0.0),
    );

    let summary = tracker.get_summary_for_credential(7);

    assert_eq!(summary.credential_id, 7);
    // 跨日累加：若实现误按「今日」过滤，这里只会有 0 或 1 条
    assert_eq!(summary.total_requests, 2);
    assert_eq!(summary.total_input_tokens, 200);
    assert_eq!(summary.total_output_tokens, 20);
    assert!((summary.total_cost - 3.0).abs() < 1e-9);
    // 第二笔无 credits_used，按 estimated_cost * k_ref 回退计入总 credits
    let fallback = 2.0 * get_k_ref("claude-opus-4.6");
    assert!((summary.total_credits - (1.5 + fallback)).abs() < 1e-9);
    // 节省额只来自账号 7 的第一笔，账号 8 的记录被排除
    let expected_saved = get_k_ref("claude-opus-4.6") - 1.5;
    assert!((summary.total_credits_saved - expected_saved).abs() < 1e-9);
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_summary_for_credential_zero_when_no_records() {
    let path = temp_usage_path("cred_summary_empty");
    let tracker = UsageTracker::load(&path).unwrap();

    let summary = tracker.get_summary_for_credential(42);

    assert_eq!(summary.credential_id, 42);
    assert_eq!(summary.total_requests, 0);
    assert_eq!(summary.total_input_tokens, 0);
    assert_eq!(summary.total_output_tokens, 0);
    assert_eq!(summary.total_cache_read_tokens, 0);
    assert_eq!(summary.total_cost, 0.0);
    assert_eq!(summary.total_credits, 0.0);
    assert_eq!(summary.total_credits_saved, 0.0);
    cleanup_usage_path(&path);
}

/// range：零记录返回零值汇总（from/to 仍为合法区间，不报错）
#[tokio::test]
async fn test_range_summary_for_credential_zero_when_no_records() {
    let path = temp_usage_path("range_summary_empty");
    let tracker = UsageTracker::load(&path).unwrap();

    let s = tracker.get_range_summary_for_credential(42, 7);

    assert_eq!(s.credential_id, 42);
    assert_eq!(s.total_requests, 0);
    assert_eq!(s.total_input_tokens, 0);
    assert_eq!(s.total_output_tokens, 0);
    assert_eq!(s.total_cache_read_tokens, 0);
    assert_eq!(s.total_cost, 0.0);
    assert_eq!(s.total_credits, 0.0);
    assert_eq!(s.total_credits_saved, 0.0);
    // 锁定窗口两端语义：to_date = 今日（CST），from_date = 今日 - (days-1)
    let cst = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
    let today = chrono::Utc::now().with_timezone(&cst).date_naive();
    assert_eq!(s.to_date, today.to_string());
    assert_eq!(s.from_date, (today - chrono::Duration::days(6)).to_string());
    // JSON 契约：camelCase 键名必须与前端 CredentialRangeSummary 类型一致，
    // 防止 rename_all 被移除或字段改名后前端静默拿到 undefined
    let json = serde_json::to_value(&s).unwrap();
    assert_eq!(json["credentialId"], 42);
    assert_eq!(json["fromDate"], s.from_date.as_str());
    assert_eq!(json["toDate"], today.to_string().as_str());
    assert_eq!(json["totalRequests"], 0);
    assert_eq!(json["totalInputTokens"], 0);
    assert_eq!(json["totalOutputTokens"], 0);
    assert_eq!(json["totalCost"], 0.0);
    assert_eq!(json["totalCredits"], 0.0);
    assert_eq!(json["totalCreditsSaved"], 0.0);
    assert_eq!(json["totalCacheReadTokens"], 0);
    cleanup_usage_path(&path);
}

/// range：区间窗口归属——「今日」记录计入，「昨日之前（超出 days-1 窗口）」不计入；
/// 账号隔离：其他账号的区间内记录不影响本账号汇总
#[tokio::test]
async fn test_range_summary_for_credential_window_and_isolation() {
    let path = temp_usage_path("range_summary_window");
    let tracker = UsageTracker::load(&path).unwrap();

    // 今日（CST）记录：3 次请求
    let cst = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
    let today = chrono::Utc::now().with_timezone(&cst).date_naive();
    let to_utc = |d: chrono::NaiveDate| {
        d.and_hms_opt(12, 0, 0)
            .unwrap()
            .and_local_timezone(cst)
            .unwrap()
            .with_timezone(&chrono::Utc)
    };
    let today_noon_utc = to_utc(today);

    // 窗口内但非今日：days=7 时应为 from 日当天（今日-6）
    let in_window_utc = to_utc(today - chrono::Duration::days(6));

    // 窗口外：今日-7（days=7 的 from 前一天）
    let out_window_utc = to_utc(today - chrono::Duration::days(7));

    inject_credential_record_at(&tracker, 7, today_noon_utc, 0.5, None);
    inject_credential_record_at(&tracker, 7, in_window_utc, 0.5, None);
    inject_credential_record_at(&tracker, 7, out_window_utc, 9.0, None);
    // 其他账号（区间内）：不应计入 cred 7
    inject_credential_record_at(&tracker, 8, today_noon_utc, 9.0, None);

    let s7 = tracker.get_range_summary_for_credential(7, 7);
    assert_eq!(s7.total_requests, 2); // 今日 + 窗口内非今日
    assert_eq!(s7.total_cost, 1.0); // 0.5 + 0.5，窗口外 9.0 不计入
    assert_eq!(
        s7.from_date,
        (today - chrono::Duration::days(6)).to_string()
    );

    // days=1 退化为「仅今日」：与 today 语义等价
    let s1 = tracker.get_range_summary_for_credential(7, 1);
    assert_eq!(s1.total_requests, 1);
    assert_eq!(s1.from_date, today.to_string());

    // days=30：窗口覆盖同批记录（仍是 2 条，out_window 在今日-7 落在 30 天窗口内）
    let s30 = tracker.get_range_summary_for_credential(7, 30);
    assert_eq!(s30.total_requests, 3);

    // 账号隔离
    let s8 = tracker.get_range_summary_for_credential(8, 7);
    assert_eq!(s8.total_requests, 1);

    cleanup_usage_path(&path);
}

/// range：days=0 兜底为 1（不 panic，等价今日）
#[tokio::test]
async fn test_range_summary_for_credential_days_zero_clamps_to_one() {
    let path = temp_usage_path("range_summary_zero_days");
    let tracker = UsageTracker::load(&path).unwrap();
    let cst = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
    let today = chrono::Utc::now().with_timezone(&cst).date_naive();
    let noon_utc = today
        .and_hms_opt(12, 0, 0)
        .unwrap()
        .and_local_timezone(cst)
        .unwrap()
        .with_timezone(&chrono::Utc);
    inject_credential_record_at(&tracker, 9, noon_utc, 0.1, None);

    let s = tracker.get_range_summary_for_credential(9, 0);
    assert_eq!(s.total_requests, 1);
    assert_eq!(s.from_date, today.to_string());

    cleanup_usage_path(&path);
}

/// range：credits 聚合口径——credits_used 优先、缺失按 estimated_cost * k_ref 回退；
/// credits_saved 仅在有真实 credits_used 时累计
#[tokio::test]
async fn test_range_summary_for_credential_credits_accounting() {
    let path = temp_usage_path("range_summary_credits");
    let tracker = UsageTracker::load(&path).unwrap();
    let cst = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
    let today = chrono::Utc::now().with_timezone(&cst).date_naive();
    let noon_utc = today
        .and_hms_opt(12, 0, 0)
        .unwrap()
        .and_local_timezone(cst)
        .unwrap()
        .with_timezone(&chrono::Utc);

    // credits_used=Some(2.0)：credits += 2.0；saved += cost*k - 2.0
    inject_credential_record_at(&tracker, 5, noon_utc, 1.0, Some(2.0));
    // credits_used=None：credits += cost * k_ref
    inject_credential_record_at(&tracker, 5, noon_utc, 3.0, None);

    let s = tracker.get_range_summary_for_credential(5, 7);
    let k = get_k_ref("claude-opus-4.6");
    assert!((s.total_credits - (2.0 + 3.0 * k)).abs() < 1e-9);
    assert!((s.total_credits_saved - (1.0 * k - 2.0)).abs() < 1e-9);

    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_summary_for_credential_clamps_negative_tokens() {
    let path = temp_usage_path("cred_summary_neg");
    let tracker = UsageTracker::load(&path).unwrap();
    tracker.record(
        1,
        "claude-sonnet-4.6".to_string(),
        -100,
        -50,
        RecordOptions {
            credential_id: Some(7),
            ..Default::default()
        },
    );

    let summary = tracker.get_summary_for_credential(7);

    assert_eq!(summary.total_input_tokens, 0);
    assert_eq!(summary.total_output_tokens, 0);
    assert_eq!(summary.total_requests, 1);
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_summary_for_credential_accumulates_credits_saved_only_with_real_credits() {
    let path = temp_usage_path("cred_summary_saved");
    let tracker = UsageTracker::load(&path).unwrap();
    inject_credential_record_at(&tracker, 7, utc_at("2026-10-01T02:00:00Z"), 1.0, Some(0.5));
    inject_credential_record_at(&tracker, 7, utc_at("2026-10-02T02:00:00Z"), 2.0, None);

    let summary = tracker.get_summary_for_credential(7);

    // 只有带 credits_used 的记录贡献节省额；回退估算的记录不参与
    assert!((summary.total_credits_saved - (get_k_ref("claude-opus-4.6") - 0.5)).abs() < 1e-9);
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_all_summaries_credit_windows_by_key() {
    use chrono::Duration;

    let path = temp_usage_path("all_summary_windows");
    let tracker = UsageTracker::load(&path).unwrap();
    let start = utc_at("2026-01-31T16:00:00Z"); // 北京时间 2 月 1 日零点
    let yesterday = start - Duration::seconds(1);
    let first = start - Duration::days(29);
    let before = first - Duration::seconds(1);
    let tomorrow = start + Duration::days(1);
    inject_key_record_at(&tracker, 3, Some(5), start, 1.0, Some(0.25));
    inject_key_record_at(&tracker, 3, Some(6), yesterday, 1.0, Some(0.5));
    inject_key_record_at(&tracker, 3, None, first, 1.0, Some(1.0));
    inject_key_record_at(&tracker, 3, None, before, 1.0, Some(2.0));
    inject_key_record_at(&tracker, 3, None, tomorrow, 1.0, Some(4.0));
    inject_key_record_at(&tracker, 4, Some(5), start, 1.0, None);

    let all = serde_json::to_value(tracker.get_all_summaries_at(start)).unwrap();
    assert_eq!(all[0]["apiKeyId"], 3);
    assert_eq!(all[0]["todayCredits"], 0.25);
    assert_eq!(all[0]["last30DaysCredits"], 1.75);
    assert_eq!(all[0]["totalCredits"], 7.75);
    let expected = get_k_ref("claude-opus-4.6");
    assert_eq!(all[1]["todayCredits"], expected);
    assert_eq!(all[1]["last30DaysCredits"], expected);

    let next = tracker.get_all_summaries_at(tomorrow);
    assert_eq!(next[0].today_credits, Some(4.0));
    assert_eq!(next[0].last_30_days_credits, Some(4.75));

    let single = serde_json::to_value(tracker.get_summary(3)).unwrap();
    assert!(single.get("todayCredits").is_none());
    assert!(single.get("last30DaysCredits").is_none());
    tracker.reset(3).unwrap();
    let remaining = tracker.get_all_summaries_at(start);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].api_key_id, 4);
    cleanup_usage_path(&path);
}

/// key range：零记录返回零值汇总（from/to 仍为合法区间，不报错）
#[tokio::test]
async fn test_range_summary_for_key_zero_when_no_records() {
    let path = temp_usage_path("range_summary_key_empty");
    let tracker = UsageTracker::load(&path).unwrap();

    let s = tracker.get_range_summary_for_key(42, 7);

    assert_eq!(s.api_key_id, 42);
    assert_eq!(s.total_requests, 0);
    assert_eq!(s.total_input_tokens, 0);
    assert_eq!(s.total_output_tokens, 0);
    assert_eq!(s.total_cache_read_tokens, 0);
    assert_eq!(s.total_cost, 0.0);
    assert_eq!(s.total_credits, 0.0);
    assert_eq!(s.total_credits_saved, 0.0);
    let cst = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
    let today = chrono::Utc::now().with_timezone(&cst).date_naive();
    assert_eq!(s.to_date, today.to_string());
    assert_eq!(s.from_date, (today - chrono::Duration::days(6)).to_string());
    // JSON 契约：camelCase 键名供外部调用方解析
    let json = serde_json::to_value(&s).unwrap();
    assert_eq!(json["apiKeyId"], 42);
    assert_eq!(json["fromDate"], s.from_date.as_str());
    assert_eq!(json["toDate"], today.to_string().as_str());
    assert_eq!(json["totalRequests"], 0);
    assert_eq!(json["totalInputTokens"], 0);
    assert_eq!(json["totalOutputTokens"], 0);
    assert_eq!(json["totalCost"], 0.0);
    assert_eq!(json["totalCredits"], 0.0);
    assert_eq!(json["totalCreditsSaved"], 0.0);
    assert_eq!(json["totalCacheReadTokens"], 0);
    cleanup_usage_path(&path);
}

/// key range：窗口归属 + Key 隔离 + credits 口径（credits_used 优先，缺失按 k_ref 回退）
#[tokio::test]
async fn test_range_summary_for_key_window_and_isolation() {
    let path = temp_usage_path("range_summary_key_window");
    let tracker = UsageTracker::load(&path).unwrap();

    let cst = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
    let today = chrono::Utc::now().with_timezone(&cst).date_naive();
    let to_utc = |d: chrono::NaiveDate| {
        d.and_hms_opt(12, 0, 0)
            .unwrap()
            .and_local_timezone(cst)
            .unwrap()
            .with_timezone(&chrono::Utc)
    };
    let today_noon_utc = to_utc(today);
    let in_window_utc = to_utc(today - chrono::Duration::days(6));
    let out_window_utc = to_utc(today - chrono::Duration::days(7));

    // key 3：今日（真实 credits）+ 窗口内（无 credits，按 k_ref 回退）+ 窗口外
    inject_key_record_at(&tracker, 3, Some(5), today_noon_utc, 1.0, Some(2.0));
    inject_key_record_at(&tracker, 3, Some(5), in_window_utc, 3.0, None);
    inject_key_record_at(&tracker, 3, Some(5), out_window_utc, 9.0, None);
    // 其他 Key（区间内）：不应计入 key 3
    inject_key_record_at(&tracker, 4, Some(5), today_noon_utc, 9.0, Some(9.0));

    let k = get_k_ref("claude-opus-4.6");
    let s7 = tracker.get_range_summary_for_key(3, 7);
    assert_eq!(s7.total_requests, 2);
    assert_eq!(s7.total_cost, 4.0);
    assert_eq!(s7.total_input_tokens, 200);
    assert_eq!(s7.total_output_tokens, 20);
    assert!((s7.total_credits - (2.0 + 3.0 * k)).abs() < 1e-9);
    assert!((s7.total_credits_saved - (1.0 * k - 2.0)).abs() < 1e-9);
    assert_eq!(
        s7.from_date,
        (today - chrono::Duration::days(6)).to_string()
    );

    // days=1 退化为「仅今日」
    let s1 = tracker.get_range_summary_for_key(3, 1);
    assert_eq!(s1.total_requests, 1);
    assert_eq!(s1.from_date, today.to_string());

    // days=30 覆盖窗口外的那条
    let s30 = tracker.get_range_summary_for_key(3, 30);
    assert_eq!(s30.total_requests, 3);

    // Key 隔离
    let s4 = tracker.get_range_summary_for_key(4, 7);
    assert_eq!(s4.total_requests, 1);
    assert_eq!(s4.total_credits, 9.0);

    cleanup_usage_path(&path);
}

/// key range：days 越界兜底（0 → 1，极大值 → 366），不 panic
#[tokio::test]
async fn test_range_summary_for_key_days_clamped() {
    let path = temp_usage_path("range_summary_key_days");
    let tracker = UsageTracker::load(&path).unwrap();
    let cst = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
    let today = chrono::Utc::now().with_timezone(&cst).date_naive();
    let noon_utc = today
        .and_hms_opt(12, 0, 0)
        .unwrap()
        .and_local_timezone(cst)
        .unwrap()
        .with_timezone(&chrono::Utc);
    inject_key_record_at(&tracker, 9, Some(1), noon_utc, 0.1, None);

    let s0 = tracker.get_range_summary_for_key(9, 0);
    assert_eq!(s0.total_requests, 1);
    assert_eq!(s0.from_date, today.to_string());

    let s_max = tracker.get_range_summary_for_key(9, u32::MAX);
    assert_eq!(s_max.total_requests, 1);
    assert_eq!(
        s_max.from_date,
        (today - chrono::Duration::days(365)).to_string()
    );

    cleanup_usage_path(&path);
}

#[test]
fn test_pricing_infer_cache_read_haiku_5_5_standard_and_long_context() {
    let model = "claude-haiku-5-5";
    // 常态档（<= 100K）部分失效：按实测费率构造命中 21000，反推应还原
    let credits = credits_for_cache_read(model, 53_776, 346, 21_000);
    assert_eq!(
        refine_prefix_cache_read(model, 53_650, 53_776, 346, Some(credits)),
        21_000
    );
    // 高命中：反推值超过静态前缀时被 prefix_estimated_tokens 截断
    let credits = credits_for_cache_read(model, 53_776, 100, 53_000);
    assert_eq!(
        refine_prefix_cache_read(model, 52_000, 53_776, 100, Some(credits)),
        52_000
    );
    // 长上下文档（> 100K）：整档 5 倍，半截命中如实还原
    let credits = credits_for_cache_read(model, 122_222, 857, 32_000);
    assert_eq!(
        refine_prefix_cache_read(model, 121_100, 122_222, 857, Some(credits)),
        32_000
    );
    // 长上下文档全量未命中 → 0
    let credits = credits_for_cache_read(model, 122_222, 319, 0);
    assert_eq!(
        refine_prefix_cache_read(model, 121_100, 122_222, 319, Some(credits)),
        0
    );
    // 2026-11-01 受控实验原始样本（同会话冷启动 / 原样重发），允许 ±10% 内容波动
    let cold = infer_cache_read_from_credits(model, 54_681, 1, 0.095_612_05).unwrap();
    assert!(cold < 5_500, "冷启动应判为未命中，实际 {cold}");
    let warm = infer_cache_read_from_credits(model, 54_681, 1, 0.009_781_74).unwrap();
    assert!(warm > 49_000, "重发应近乎全量命中，实际 {warm}");
    let warm_long = infer_cache_read_from_credits(model, 124_520, 1, 0.110_140_56).unwrap();
    assert!(
        warm_long > 112_000,
        "长上下文重发应近乎全量命中，实际 {warm_long}"
    );
    let cold_long = infer_cache_read_from_credits(model, 124_520, 1, 1.090_378_65).unwrap();
    assert!(
        cold_long < 12_500,
        "长上下文冷启动应判为未命中，实际 {cold_long}"
    );
}

#[test]
fn test_pricing_infer_cache_read_other_claude_and_boundaries() {
    // Sonnet / Opus / Haiku 4.5 全量未命中（高 credits）→ 下修为 0
    for model in [
        "claude-sonnet-4-6",
        "claude-opus-4-6",
        "claude-opus-5-5",
        "claude-haiku-4-5",
    ] {
        let miss = refine_prefix_cache_read(model, 45_000, 50_000, 500, Some(9.99));
        assert_eq!(miss, 0, "{} 全量未命中应下修为 0", model);
        // 正常高命中受 prefix_estimated_tokens 上界保护
        let hit = refine_prefix_cache_read(model, 45_000, 50_000, 500, Some(0.01));
        assert_eq!(hit, 45_000, "{} 正常命中应受静态前缀上界约束", model);
    }

    // 首轮 / history[0] 重置门控（prefix_estimated == 0）→ 无论 credits 多低均锁定为 0
    assert_eq!(
        refine_prefix_cache_read("claude-haiku-5-5", 0, 50_000, 100, Some(0.001)),
        0
    );
    // 短输入（< 4096）跳过反推，保留静态前缀估算
    assert_eq!(
        refine_prefix_cache_read("claude-haiku-5-5", 300, 500, 100, Some(0.5)),
        300
    );
    // 非 Claude 模型跳过反推，保留静态前缀估算
    assert_eq!(
        infer_cache_read_from_credits("gpt-5.6-luna", 50_000, 100, 0.01),
        None
    );
    assert_eq!(
        refine_prefix_cache_read("gpt-5.6-luna", 40_000, 50_000, 100, Some(9.9)),
        40_000
    );
    // 无 meteringEvent 时保留静态前缀估算
    assert_eq!(
        refine_prefix_cache_read("claude-haiku-5-5", 40_000, 50_000, 100, None),
        40_000
    );
}

#[test]
fn test_pricing_infer_cache_read_exact_thresholds_and_standard_miss() {
    let model = "claude-haiku-5-5";
    assert_eq!(
        refine_prefix_cache_read(model, 4_000, 4_095, 0, Some(9.99)),
        4_000
    );
    assert_eq!(
        refine_prefix_cache_read(model, 4_000, 4_096, 0, Some(9.99)),
        0
    );
    // 100_000 走常态档、100_001 走长上下文档，两档都能还原命中量
    for input in [100_000, 100_001] {
        let credits = credits_for_cache_read(model, input, 100, 20_000);
        assert_eq!(
            infer_cache_read_from_credits(model, input, 100, credits),
            Some(20_000)
        );
    }
    let low = get_claude_credit_rates(model, 100_000).unwrap();
    let high = get_claude_credit_rates(model, 100_001).unwrap();
    assert!(high.r_miss > 4.0 * low.r_miss, "长上下文档应为整档加价");
    let full_price = credits_for_cache_read(model, 53_776, 346, 0);
    assert_eq!(
        refine_prefix_cache_read(model, 53_650, 53_776, 346, Some(full_price)),
        0
    );
}

#[test]
fn test_pricing_infer_cache_read_skips_unmeasured_models() {
    // 未实测的模型不反推，保留静态前缀估算（fable 上游不可用，sonnet-4 未测）
    for model in [
        "claude-fable-5",
        "claude-sonnet-4-20250514",
        "gpt-5.6-luna",
        "kimi-k3",
    ] {
        assert_eq!(
            infer_cache_read_from_credits(model, 50_000, 500, 0.4),
            None,
            "{model}"
        );
        assert_eq!(
            refine_prefix_cache_read(model, 40_000, 50_000, 500, Some(9.9)),
            40_000,
            "{model}"
        );
    }
}

#[test]
fn test_pricing_infer_cache_read_round_trips_every_measured_model() {
    // 每个实测模型（含客户端常见的别名写法）按自身费率构造的 credits 都能还原命中量
    for model in [
        "claude-haiku-4-5",
        "claude-haiku-4-5-20251001",
        "claude-haiku-5-5",
        "claude-sonnet-4-5",
        "claude-sonnet-4-5-20250929",
        "claude-sonnet-4-6",
        "claude-sonnet-4.6",
        "claude-sonnet-5",
        "claude-sonnet-5-5",
        "claude-sonnet-5.5",
        "claude-opus-4-5",
        "claude-opus-4-6",
        "claude-opus-4-7",
        "claude-opus-4.8",
        "claude-opus-5",
        "claude-opus-5-5",
    ] {
        for read in [0, 12_345, 59_000] {
            let credits = credits_for_cache_read(model, 60_000, 700, read);
            assert_eq!(
                infer_cache_read_from_credits(model, 60_000, 700, credits),
                Some(read),
                "{model} read={read}"
            );
        }
    }
}

#[test]
fn test_pricing_infer_cache_read_matches_controlled_experiment_samples() {
    // 2026-11-01 受控实验原始数据：(模型, 输入, 冷启动 credits, 原样重发 credits)
    // 冷启动应判为基本未命中，重发应判为基本全量命中（单价随内容有 ±3–6% 波动，折算到命中量约 ±15%）
    let samples = [
        ("claude-haiku-4-5", 53_932, 0.090_723_90, 0.047_851_06),
        ("claude-sonnet-4-5", 23_995, 0.141_430_04, 0.074_767_20),
        ("claude-sonnet-5", 56_940, 0.356_135_71, 0.187_750_78),
        ("claude-sonnet-5-5", 56_151, 0.681_799_72, 0.184_767_04),
        ("claude-sonnet-5-5", 249_721, 2.998_775_92, 0.810_976_82),
        ("claude-opus-4-5", 62_905, 0.569_036_31, 0.300_051_83),
        ("claude-opus-4-6", 50_858, 0.474_483_74, 0.250_287_32),
        ("claude-opus-4-7", 62_529, 0.671_422_92, 0.354_268_29),
        ("claude-opus-4-8", 61_391, 0.629_462_61, 0.331_822_31),
        ("claude-opus-5", 55_126, 0.595_377_93, 0.313_883_01),
        ("claude-opus-5-5", 23_530, 0.476_655_98, 0.129_590_31),
    ];
    for (model, input, cold, warm) in samples {
        let cold_read = infer_cache_read_from_credits(model, input, 1, cold).unwrap();
        assert!(
            f64::from(cold_read) < 0.15 * f64::from(input),
            "{model} 冷启动应判为未命中，实际 {cold_read}/{input}"
        );
        let warm_read = infer_cache_read_from_credits(model, input, 1, warm).unwrap();
        assert!(
            f64::from(warm_read) > 0.85 * f64::from(input),
            "{model} 重发应判为全量命中，实际 {warm_read}/{input}"
        );
    }
}

#[test]
fn test_pricing_infer_cache_read_sonnet_55_server_log_samples() {
    // 2026-10-31 服务端日志真实样本：旧的派生费率下全部反推为 0（回归点）
    for model in ["claude-sonnet-5-5", "claude-sonnet-5.5"] {
        // 23:00:56 热续请求：I=113615 O=85 credits=0.4630，上一轮 4 秒前 → 约 91% 命中
        let warm = infer_cache_read_from_credits(model, 113_615, 85, 0.463_0).unwrap();
        assert!(
            (95_000..=110_000).contains(&warm),
            "{model} 热请求应判为大部分命中，实际 {warm}"
        );
        // 21:53:41 冷启动（新基线首个请求）：I=13069 O=19 credits=0.1659
        let cold = infer_cache_read_from_credits(model, 13_069, 19, 0.165_9).unwrap();
        assert!(cold < 1_300, "{model} 冷启动应判为未命中，实际 {cold}");
        // 22:27:47 冷启动长上下文：I=112025 O=193 credits=1.3200
        let cold_long = infer_cache_read_from_credits(model, 112_025, 193, 1.320_0).unwrap();
        assert!(
            cold_long < 16_800,
            "{model} 长上下文冷启动应判为基本未命中，实际 {cold_long}"
        );
    }
}

// ---- 失败 / 客户端取消记录 ----

fn guard_for(tracker: &Arc<UsageTracker>) -> RequestGuard {
    RequestGuard::new(
        Some(tracker),
        Some(7),
        "claude-opus-4.6",
        true,
        std::time::Instant::now(),
        Some("1.2.3.4".to_string()),
        Some("claude-cli/2.1.5".to_string()),
    )
    .unwrap()
}

/// 失败 / 取消只进明细：分页可见且带 outcome，但日汇总、费用、credits 与请求数不变
#[tokio::test]
async fn test_record_outcome_only_in_detail_not_in_summary() {
    let path = temp_usage_path("outcome_detail_only");
    let tracker = UsageTracker::load(&path).unwrap();
    tracker.record(
        7,
        "claude-opus-4.6".to_string(),
        1000,
        100,
        RecordOptions {
            credits_used: Some(1.5),
            ..Default::default()
        },
    );
    tracker.record_outcome(
        7,
        "claude-opus-4.6".to_string(),
        OUTCOME_FAILED,
        OutcomeOptions {
            error_message: Some("boom".to_string()),
            credential_id: Some(3),
            is_stream: true,
            duration_ms: Some(120),
            ..Default::default()
        },
    );
    tracker.record_outcome(
        7,
        "claude-opus-4.6".to_string(),
        OUTCOME_CLIENT_ABORTED,
        OutcomeOptions {
            first_token_ms: Some(50),
            duration_ms: Some(80),
            ..Default::default()
        },
    );

    let summary = tracker.get_summary(7);
    assert_eq!(summary.total_requests, 1);
    assert!((tracker.get_total_credits(7) - 1.5).abs() < 1e-9);

    let page = tracker.get_records_paged(7, 1, 10, &HashMap::new());
    assert_eq!(page.total, 3);
    let outcomes: Vec<Option<&str>> = page.records.iter().map(|r| r.outcome.as_deref()).collect();
    assert_eq!(outcomes.iter().filter(|o| **o == Some("failed")).count(), 1);
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| **o == Some("client_aborted"))
            .count(),
        1
    );
    assert_eq!(outcomes.iter().filter(|o| o.is_none()).count(), 1);
    let failed = page
        .records
        .iter()
        .find(|r| r.outcome.as_deref() == Some("failed"))
        .unwrap();
    assert_eq!(failed.error_message.as_deref(), Some("boom"));
    assert_eq!(failed.input_tokens, 0);
    assert_eq!(failed.credits_used, None);
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_record_outcome_truncates_long_error_message() {
    let path = temp_usage_path("outcome_truncate");
    let tracker = UsageTracker::load(&path).unwrap();
    // 多字节字符：按字符而非字节截断，不能切坏
    let long = "错".repeat(1000);
    tracker.record_outcome(
        1,
        "m".to_string(),
        OUTCOME_FAILED,
        OutcomeOptions {
            error_message: Some(long),
            is_stream: true,
            ..Default::default()
        },
    );
    let page = tracker.get_records_paged(1, 1, 10, &HashMap::new());
    let msg = page.records[0].error_message.clone().unwrap();
    assert_eq!(msg.chars().count(), 301);
    assert!(msg.ends_with('…'));
    cleanup_usage_path(&path);
}

/// 失败原因落库前脱敏：上游 HTTP 错误只保留状态码，丢弃响应体 / 结构化负载 / URL
#[tokio::test]
async fn test_record_outcome_redacts_sensitive_error_message() {
    let path = temp_usage_path("outcome_redact");
    let tracker = UsageTracker::load(&path).unwrap();
    let cases = [
        (
            "Kiro API 请求失败: 429 Too Many Requests {\"message\":\"token=secret-abc\"}",
            "Kiro API 请求失败: HTTP 429",
        ),
        (
            "Kiro API 请求失败（所有账号已用尽）: 402 Payment Required internal-host:8080",
            "Kiro API 请求失败（所有账号已用尽）: HTTP 402",
        ),
        (
            "Upstream stream interrupted after 5s: error sending request for url https://q.us-east-1.amazonaws.com/x [secret]",
            "Upstream stream interrupted after 5s: error sending request for url <url>",
        ),
        (
            "{\"only\":\"payload\"}",
            "Upstream error (details redacted)",
        ),
        (
            "Upstream returned an empty response",
            "Upstream returned an empty response",
        ),
    ];
    for (raw, _) in &cases {
        tracker.record_outcome(
            1,
            "m".to_string(),
            OUTCOME_FAILED,
            OutcomeOptions {
                error_message: Some((*raw).to_string()),
                ..Default::default()
            },
        );
    }
    let page = tracker.get_records_paged(1, 1, 10, &HashMap::new());
    let stored: Vec<&str> = page
        .records
        .iter()
        .map(|r| r.error_message.as_deref().unwrap())
        .collect();
    for (_, expected) in &cases {
        assert!(
            stored.contains(expected),
            "缺少脱敏结果 {expected:?}，实际 {stored:?}"
        );
    }
    for msg in &stored {
        assert!(!msg.contains("secret"), "脱敏后仍含敏感内容: {msg}");
        assert!(!msg.contains("internal-host"), "脱敏后仍含内部地址: {msg}");
    }
    cleanup_usage_path(&path);
}

/// guard 未结算即丢弃 = 客户端取消
#[tokio::test]
async fn test_request_guard_drop_records_client_abort() {
    let path = temp_usage_path("guard_drop");
    let tracker = Arc::new(UsageTracker::load(&path).unwrap());
    {
        let mut guard = guard_for(&tracker);
        guard.set_credential_id(9);
        guard.mark_first_token();
    }
    let page = tracker.get_records_paged(7, 1, 10, &HashMap::new());
    assert_eq!(page.total, 1);
    let r = &page.records[0];
    assert_eq!(r.outcome.as_deref(), Some("client_aborted"));
    assert_eq!(r.credential_id, Some(9));
    assert_eq!(r.is_stream, Some(true));
    assert_eq!(r.client_ip.as_deref(), Some("1.2.3.4"));
    assert!(r.first_token_ms.is_some());
    assert!(r.duration_ms.is_some());
    assert_eq!(tracker.get_summary(7).total_requests, 0);
    cleanup_usage_path(&path);
}

/// 已 settle（正常完成）的 guard 丢弃时不记录；fail 后丢弃不重复记录
#[tokio::test]
async fn test_request_guard_settle_and_fail_record_once() {
    let path = temp_usage_path("guard_settle_fail");
    let tracker = Arc::new(UsageTracker::load(&path).unwrap());
    {
        let mut guard = guard_for(&tracker);
        guard.settle();
    }
    assert_eq!(
        tracker.get_records_paged(7, 1, 10, &HashMap::new()).total,
        0
    );
    {
        let mut guard = guard_for(&tracker);
        guard.fail("upstream 429");
    }
    let page = tracker.get_records_paged(7, 1, 10, &HashMap::new());
    assert_eq!(page.total, 1);
    assert_eq!(page.records[0].outcome.as_deref(), Some("failed"));
    assert_eq!(
        page.records[0].error_message.as_deref(),
        Some("upstream 429")
    );
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_request_guard_none_without_tracker_or_key() {
    let now = std::time::Instant::now();
    assert!(RequestGuard::new(None, Some(1), "m", true, now, None, None).is_none());
    let path = temp_usage_path("guard_none");
    let tracker = Arc::new(UsageTracker::load(&path).unwrap());
    assert!(RequestGuard::new(Some(&tracker), None, "m", true, now, None, None).is_none());
    cleanup_usage_path(&path);
}

/// 旧数据无 outcome：反序列化为 None 并视为完成；新字段 None 时不写出
#[test]
fn test_usage_record_outcome_serde_compat() {
    let old_json = serde_json::json!({
        "apiKeyId": 1,
        "model": "claude-opus-4.6",
        "inputTokens": 100,
        "outputTokens": 10,
        "estimatedCost": 0.0,
        "cacheCreation5mInputTokens": 0,
        "cacheCreation1hInputTokens": 0,
        "createdAt": "2026-01-01T00:00:00Z"
    });
    let parsed: crate::model::usage::UsageRecord = serde_json::from_value(old_json).unwrap();
    assert!(parsed.outcome.is_none());
    assert!(parsed.is_completed());
    let json = serde_json::to_value(&parsed).unwrap();
    assert!(json.get("outcome").is_none());
    assert!(json.get("errorMessage").is_none());
}

#[test]
fn test_usage_filter_matching_semantics() {
    use crate::model::usage::UsageFilter;
    use crate::model::usage::aggregate::DailyKey;

    let rec = |api_key_id: u32, credential_id: Option<u64>| -> crate::model::usage::UsageRecord {
        serde_json::from_value(serde_json::json!({
            "apiKeyId": api_key_id,
            "credentialId": credential_id,
            "model": "claude-opus-4.6",
            "inputTokens": 100,
            "outputTokens": 10,
            "estimatedCost": 0.0,
            "cacheCreation5mInputTokens": 0,
            "cacheCreation1hInputTokens": 0,
            "createdAt": "2026-10-02T00:00:00Z"
        }))
        .unwrap()
    };
    let key = |api_key_id: u32, credential_id: Option<u64>| DailyKey {
        api_key_id,
        date: "2026-10-02".to_string(),
        credential_id,
        codex: None,
        model: "claude-opus-4.6".to_string(),
    };

    // 两个维度同时过滤：必须都命中；无账号记录被账号维度排除
    let both = UsageFilter {
        api_key_id: Some(1),
        credential_id: Some(7),
        codex: None,
        source: None,
        model: None,
        ip: None,
    };
    assert!(both.matches_record(&rec(1, Some(7))));
    assert!(!both.matches_record(&rec(1, None)));
    assert!(!both.matches_record(&rec(1, Some(8))));
    assert!(!both.matches_record(&rec(2, Some(7))));
    assert!(both.matches_daily_key(&key(1, Some(7))));
    assert!(!both.matches_daily_key(&key(1, None)));

    // 仅 API Key：账号维度为 None 时放行，含无账号记录
    let key_only = UsageFilter {
        api_key_id: Some(1),
        credential_id: None,
        codex: None,
        source: None,
        model: None,
        ip: None,
    };
    assert!(key_only.matches_record(&rec(1, None)));
    assert!(key_only.matches_record(&rec(1, Some(7))));
    assert!(!key_only.matches_record(&rec(2, Some(7))));
    assert!(key_only.matches_daily_key(&key(1, None)));

    // 仅账号：无账号记录被排除
    let acct_only = UsageFilter {
        api_key_id: None,
        credential_id: Some(7),
        codex: None,
        source: None,
        model: None,
        ip: None,
    };
    assert!(acct_only.matches_record(&rec(9, Some(7))));
    assert!(!acct_only.matches_record(&rec(9, None)));
    assert!(!acct_only.matches_daily_key(&key(9, None)));

    // 全 None：全部放行
    let none = UsageFilter::default();
    assert!(none.matches_record(&rec(9, None)));
    assert!(none.matches_daily_key(&key(9, None)));

    let model_only = UsageFilter {
        model: Some("claude-opus-4.6".to_string()),
        ..Default::default()
    };
    assert!(model_only.matches_record(&rec(9, None)));
    assert!(model_only.matches_daily_key(&key(9, None)));
    let alias_rec: crate::model::usage::UsageRecord = serde_json::from_value(serde_json::json!({
        "apiKeyId": 9, "model": "claude-opus-4-6", "inputTokens": 100, "outputTokens": 10,
        "estimatedCost": 0.0, "cacheCreation5mInputTokens": 0, "cacheCreation1hInputTokens": 0,
        "createdAt": "2026-10-02T00:00:00Z"
    }))
    .unwrap();
    assert!(model_only.matches_record(&alias_rec));
    let other_model = UsageFilter {
        model: Some("claude-sonnet-4.5".to_string()),
        ..Default::default()
    };
    assert!(!other_model.matches_record(&rec(9, None)));

    // 来源过滤：Kiro 只放行无 codex 字段的记录，Codex 只放行带 codex 字段的记录
    let codex_rec: crate::model::usage::UsageRecord = serde_json::from_value(serde_json::json!({
        "apiKeyId": 9,
        "model": "gpt-6.3-astra",
        "inputTokens": 100,
        "outputTokens": 10,
        "estimatedCost": 0.0,
        "cacheCreation5mInputTokens": 0,
        "cacheCreation1hInputTokens": 0,
        "createdAt": "2026-10-02T00:00:00Z",
        "codex": { "account": { "id": 1, "createdAt": "2026-10-01T00:00:00Z" }, "retried": false }
    }))
    .unwrap();
    let codex_key = DailyKey {
        api_key_id: 9,
        date: "2026-10-02".to_string(),
        credential_id: None,
        codex: codex_rec.codex.map(|c| c.account),
        model: "gpt-6.3-astra".to_string(),
    };
    use crate::model::usage::UsageSource;
    let kiro_only = UsageFilter {
        source: Some(UsageSource::Kiro),
        ..Default::default()
    };
    assert!(kiro_only.matches_record(&rec(9, Some(7))));
    assert!(kiro_only.matches_daily_key(&key(9, Some(7))));
    assert!(!kiro_only.matches_record(&codex_rec));
    assert!(!kiro_only.matches_daily_key(&codex_key));

    let codex_only = UsageFilter {
        source: Some(UsageSource::Codex),
        ..Default::default()
    };
    assert!(codex_only.matches_record(&codex_rec));
    assert!(codex_only.matches_daily_key(&codex_key));
    assert!(!codex_only.matches_record(&rec(9, Some(7))));
    assert!(!codex_only.matches_daily_key(&key(9, Some(7))));
}

#[tokio::test]
async fn test_usage_source_filter_separates_kiro_and_codex_summaries() {
    use crate::model::usage::{
        CodexIdentity, CodexRequest, RecordOptions, UsageFilter, UsageSource,
    };
    let path = temp_usage_path("source_filter");
    let tracker = UsageTracker::load(&path).unwrap();
    tracker.record(
        1,
        "claude-opus-4.6".to_string(),
        1000,
        100,
        RecordOptions {
            credential_id: Some(7),
            credits_used: Some(2.0),
            ..Default::default()
        },
    );
    tracker.record(
        1,
        "gpt-6.3-astra".to_string(),
        2000,
        200,
        RecordOptions {
            codex: Some(CodexRequest {
                account: CodexIdentity {
                    id: 1,
                    created_at: chrono::Utc::now(),
                },
                retried: false,
            }),
            ..Default::default()
        },
    );

    let all = tracker.get_daily_summaries_filtered(UsageFilter::default());
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].total_requests, 2);
    assert_eq!(all[0].total_input_tokens, 3000);

    let kiro = tracker.get_daily_summaries_filtered(UsageFilter {
        source: Some(UsageSource::Kiro),
        ..Default::default()
    });
    assert_eq!(kiro[0].total_requests, 1);
    assert_eq!(kiro[0].total_input_tokens, 1000);
    assert_eq!(kiro[0].total_output_tokens, 100);

    let codex = tracker.get_daily_summaries_filtered(UsageFilter {
        source: Some(UsageSource::Codex),
        ..Default::default()
    });
    assert_eq!(codex[0].total_requests, 1);
    assert_eq!(codex[0].total_input_tokens, 2000);
    assert_eq!(codex[0].total_output_tokens, 200);

    let date = all[0].date.clone();
    let labels = HashMap::new();
    let kiro_page = tracker.get_records_paged_by_date_filtered(
        &date,
        1,
        10,
        &labels,
        UsageFilter {
            source: Some(UsageSource::Kiro),
            ..Default::default()
        },
    );
    assert_eq!(kiro_page.total, 1);
    assert_eq!(kiro_page.records[0].credential_id, Some(7));

    let csv = tracker.export_records_csv(
        crate::model::usage::ExportScope::DateRange {
            from: &date,
            to: &date,
            filter: UsageFilter {
                source: Some(UsageSource::Codex),
                ..Default::default()
            },
        },
        crate::model::usage::ExportAudience::Admin,
        &labels,
    );
    assert_eq!(csv.trim_end().split("\r\n").count(), 2, "表头 + Codex 1 条");
    assert!(csv.contains("gpt-6.3-astra"));
    assert!(!csv.contains("claude-opus-4.6"));
    cleanup_usage_path(&path);
}

/// 注入指定账号 / 模型 / 时间戳的记录，同步写入日汇总（input 100 / output 10）
fn inject_model_record_at(
    tracker: &UsageTracker,
    credential_id: u64,
    model: &str,
    created_at: chrono::DateTime<chrono::Utc>,
    credits_used: f64,
) {
    let record = crate::model::usage::UsageRecord {
        api_key_id: 1,
        credential_id: Some(credential_id),
        codex_account_label: None,
        codex: None,
        model: model.to_string(),
        input_tokens: 100,
        output_tokens: 10,
        estimated_cost: 0.5,
        credits_used: Some(credits_used),
        cache_read_input_tokens: None,
        cache_creation_input_tokens: None,
        cache_creation_5m_input_tokens: 0,
        cache_creation_1h_input_tokens: 0,
        created_at,
        client_ip: None,
        effort: None,
        first_token_ms: None,
        duration_ms: None,
        thinking_token_count: None,
        is_stream: None,
        user_agent: None,
        outcome: None,
        error_message: None,
        protocol: None,
    };
    tracker.daily.write().add(&record);
    tracker.records.write().push(record);
}

#[tokio::test]
async fn test_model_summaries_group_range_and_filter() {
    use crate::model::usage::UsageFilter;
    let path = temp_usage_path("model_summaries");
    let tracker = UsageTracker::load(&path).unwrap();
    inject_model_record_at(
        &tracker,
        1,
        "claude-opus-4.6",
        utc_at("2026-10-01T04:00:00Z"),
        2.0,
    );
    inject_model_record_at(
        &tracker,
        1,
        "claude-opus-4.6",
        utc_at("2026-10-02T04:00:00Z"),
        3.0,
    );
    inject_model_record_at(
        &tracker,
        2,
        "claude-sonnet-4.5",
        utc_at("2026-10-02T05:00:00Z"),
        1.0,
    );

    // 不限日期：跨日累加，Kiro credits 降序（opus 5.0 在 sonnet 1.0 之前）
    let all = tracker.get_model_summaries_filtered(None, UsageFilter::default());
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].model, "claude-opus-4.6");
    assert_eq!(all[0].requests, 2);
    assert_eq!(all[0].input_tokens, 200);
    assert_eq!(all[0].output_tokens, 20);
    assert!((all[0].credits - 5.0).abs() < 1e-9);
    assert_eq!(all[1].model, "claude-sonnet-4.5");

    // 闭区间仅含 10-02
    let day2 = tracker
        .get_model_summaries_filtered(Some(("2026-10-02", "2026-10-02")), UsageFilter::default());
    assert_eq!(day2.len(), 2);
    assert_eq!(day2[0].requests, 1);
    assert!((day2[0].credits - 3.0).abs() < 1e-9);

    // 区间外为空
    let none = tracker
        .get_model_summaries_filtered(Some(("2026-10-03", "2026-10-05")), UsageFilter::default());
    assert!(none.is_empty());

    // 账号过滤
    let acct2 = tracker.get_model_summaries_filtered(
        None,
        UsageFilter {
            api_key_id: None,
            credential_id: Some(2),
            codex: None,
            source: None,
            model: None,
            ip: None,
        },
    );
    assert_eq!(acct2.len(), 1);
    assert_eq!(acct2[0].model, "claude-sonnet-4.5");
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_model_summaries_kiro_credits_excludes_codex() {
    use crate::model::usage::{CodexIdentity, CodexRequest, UsageFilter};
    let path = temp_usage_path("model_kiro_credits");
    let tracker = UsageTracker::load(&path).unwrap();
    let codex = || {
        Some(CodexRequest {
            account: CodexIdentity {
                id: 1,
                created_at: chrono::Utc::now(),
            },
            retried: false,
        })
    };
    // 纯 Codex 模型
    tracker.record(
        1,
        "gpt-6.3-astra".to_string(),
        1000,
        100,
        RecordOptions {
            codex: codex(),
            ..Default::default()
        },
    );
    // 纯 Kiro 模型
    tracker.record(
        1,
        "claude-opus-4.6".to_string(),
        1000,
        100,
        RecordOptions {
            credits_used: Some(2.0),
            ..Default::default()
        },
    );
    // 同一模型混跑 Kiro 与 Codex
    for options in [
        RecordOptions {
            codex: codex(),
            ..Default::default()
        },
        RecordOptions {
            credits_used: Some(1.5),
            ..Default::default()
        },
    ] {
        tracker.record(1, "gpt-5.6-terra".to_string(), 500, 50, options);
    }

    let grouped = tracker.get_model_summaries_filtered(None, UsageFilter::default());
    let find = |items: &[crate::model::usage::ModelUsage], name: &str| {
        items.iter().find(|m| m.model == name).unwrap().clone()
    };
    assert_eq!(find(&grouped, "gpt-6.3-astra").kiro_credits, None);
    assert_eq!(find(&grouped, "claude-opus-4.6").kiro_credits, Some(2.0));
    let mixed = find(&grouped, "gpt-5.6-terra");
    assert_eq!(mixed.kiro_credits, Some(1.5));
    assert!(mixed.credits > 1.5);

    let by_key = tracker.get_summary(1).by_model;
    assert_eq!(find(&by_key, "gpt-6.3-astra").kiro_credits, None);
    assert_eq!(find(&by_key, "gpt-5.6-terra").kiro_credits, Some(1.5));
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_model_summaries_excludes_legacy_codex_rows_without_codex_key() {
    use crate::model::usage::UsageFilter;
    let path = temp_usage_path("model_legacy_codex_rows");
    // 模拟 342a1bc7 之前落盘的历史日汇总行：Codex 行与 Kiro 行均无 codex 键、无 credential_id
    let daily = serde_json::json!([
        {"apiKeyId": 1, "date": "2026-12-19", "model": "gpt-6-astra", "requests": 2, "inputTokens": 2000, "outputTokens": 100, "cacheReadTokens": 0, "cost": 1.0, "credits": 10.0, "creditsSaved": 0.0},
        {"apiKeyId": 1, "date": "2026-12-19", "model": "gpt-6.3-astra", "requests": 3, "inputTokens": 3000, "outputTokens": 150, "cacheReadTokens": 0, "cost": 1.5, "credits": 15.0, "creditsSaved": 0.0},
        {"apiKeyId": 1, "date": "2026-12-19", "model": "claude-haiku-4-5", "requests": 4, "inputTokens": 4000, "outputTokens": 200, "cacheReadTokens": 0, "cost": 0.5, "credits": 4.0, "creditsSaved": 0.0},
        {"apiKeyId": 1, "date": "2026-12-20", "model": "gpt-6.3-astra", "requests": 1, "inputTokens": 1000, "outputTokens": 50, "cacheReadTokens": 0, "cost": 0.3, "credits": 3.0, "creditsSaved": 0.0}
    ]);
    std::fs::write(
        path.parent().unwrap().join("api_key_daily_usage.json"),
        serde_json::to_vec(&daily).unwrap(),
    )
    .unwrap();
    let tracker = UsageTracker::load(&path).unwrap();

    let grouped = tracker.get_model_summaries_filtered(None, UsageFilter::default());
    let find = |items: &[crate::model::usage::ModelUsage], name: &str| {
        items.iter().find(|m| m.model == name).unwrap().clone()
    };
    // 旧 Codex 行不计入 kiro_credits，但原 credits 保留
    assert_eq!(find(&grouped, "gpt-6-astra").kiro_credits, None);
    let mixed = find(&grouped, "gpt-6.3-astra");
    assert_eq!(mixed.kiro_credits, Some(3.0));
    assert!((mixed.credits - 18.0).abs() < 1e-9);
    assert_eq!(
        find(&grouped, "claude-haiku-4.5").kiro_credits,
        Some(4.0),
        "credential_id 为空的非 Codex 历史 Kiro 行必须保留"
    );
    assert_eq!(
        tracker
            .get_summary(1)
            .by_model
            .iter()
            .find(|m| m.model == "gpt-6.3-astra")
            .unwrap()
            .kiro_credits,
        Some(3.0)
    );
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_model_summaries_sorted_by_kiro_credits() {
    use crate::model::usage::{CodexIdentity, CodexRequest, UsageFilter};
    let path = temp_usage_path("model_kiro_credits_sort");
    let tracker = UsageTracker::load(&path).unwrap();
    let codex_record = |model: &str, credits: f64| {
        tracker.record(
            1,
            model.to_string(),
            100,
            10,
            RecordOptions {
                codex: Some(CodexRequest {
                    account: CodexIdentity {
                        id: 1,
                        created_at: chrono::Utc::now(),
                    },
                    retried: false,
                }),
                credits_used: Some(credits),
                ..Default::default()
            },
        )
    };
    // 纯 Codex 模型 A：credits 100（最高），无 Kiro 用量；Kiro 模型 B：credits 5；纯 Codex 模型 C：credits 1
    codex_record("model-codex-big", 100.0);
    codex_record("model-codex-tiny", 1.0);
    tracker.record(
        1,
        "model-kiro-small".to_string(),
        100,
        10,
        RecordOptions {
            credential_id: Some(7),
            credits_used: Some(5.0),
            ..Default::default()
        },
    );
    let grouped = tracker.get_model_summaries_filtered(None, UsageFilter::default());
    let names: Vec<&str> = grouped.iter().map(|m| m.model.as_str()).collect();
    assert_eq!(
        names,
        vec!["model-kiro-small", "model-codex-big", "model-codex-tiny"]
    );
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_usage_ips_filter_before_dedup_and_respect_cst() {
    let path = temp_usage_path("usage_ips");
    let tracker = UsageTracker::load(&path).unwrap();
    for (ip, model, at) in [
        ("192.0.2.1", "first", "2026-10-01T15:59:59Z"),
        ("192.0.2.3:443", "first", "2026-10-01T16:00:00Z"),
        ("192.0.2.3:80", "first", "2026-10-02T15:59:59Z"),
        ("192.0.2.3", "first", "2026-10-02T16:00:00Z"),
        ("[2001:db8::2]:443", "first", "2026-10-02T00:00:00Z"),
        ("2001:db8::1", "first", "2026-10-01T16:00:00Z"),
        ("2001:0db8::1", "first", "2026-10-02T00:00:00Z"),
        ("192.0.2.2", "second", "2026-10-02T00:00:00Z"),
        ("invalid", "first", "2026-10-02T00:00:00Z"),
    ] {
        let rec = serde_json::from_value(serde_json::json!({
            "apiKeyId": 1, "model": model, "clientIp": ip, "createdAt": at,
            "inputTokens": 1, "outputTokens": 1, "estimatedCost": 0.0,
            "cacheCreation5mInputTokens": 0, "cacheCreation1hInputTokens": 0
        }))
        .unwrap();
        tracker.records.write().push(rec);
    }
    let filter = super::UsageFilter {
        model: Some("first".into()),
        ..Default::default()
    };
    assert_eq!(
        tracker.get_usage_ips("2026-10-02", "2026-10-02", &filter),
        ["192.0.2.3", "2001:db8::1", "2001:db8::2"]
    );
    let filter = super::UsageFilter {
        ip: Some("192.0.2.3".parse().unwrap()),
        ..filter
    };
    let range = Some(("2026-10-02", "2026-10-02"));
    let grouped = tracker.get_model_summaries_filtered(range, filter.clone());
    assert_eq!(grouped.len(), 1);
    assert_eq!(grouped[0].requests, 2);
    assert_eq!(tracker.get_daily_summaries_filtered(filter).len(), 2);
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_usage_models_normalize_aliases_and_ignore_model_filter() {
    use crate::model::usage::UsageFilter;
    let path = temp_usage_path("usage_models");
    let tracker = UsageTracker::load(&path).unwrap();
    inject_model_record_at(
        &tracker,
        1,
        "claude-haiku-4-5",
        utc_at("2026-10-01T02:00:00Z"),
        1.0,
    );
    inject_model_record_at(
        &tracker,
        2,
        "claude-haiku-4.5",
        utc_at("2026-10-02T02:00:00Z"),
        1.0,
    );
    inject_model_record_at(
        &tracker,
        1,
        "gpt-6.3-astra",
        utc_at("2026-10-01T03:00:00Z"),
        1.0,
    );
    let all = tracker.get_usage_models(None, &UsageFilter::default());
    assert_eq!(all, vec!["claude-haiku-4.5", "gpt-6.3-astra"]);
    let filtered = tracker.get_usage_models(
        Some(("2026-10-02", "2026-10-02")),
        &UsageFilter {
            model: Some("gpt-6.3-astra".to_string()),
            ..Default::default()
        },
    );
    assert_eq!(filtered, vec!["claude-haiku-4.5"]);
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_usage_models_exclude_invalid_model_names() {
    use crate::model::usage::{UsageFilter, is_valid_model_filter};
    let path = temp_usage_path("usage_models_invalid");
    let tracker = UsageTracker::load(&path).unwrap();
    inject_model_record_at(
        &tracker,
        1,
        "bad\u{0001}model",
        utc_at("2026-10-01T02:00:00Z"),
        1.0,
    );
    inject_model_record_at(
        &tracker,
        1,
        &"x".repeat(201),
        utc_at("2026-10-01T03:00:00Z"),
        1.0,
    );
    inject_model_record_at(&tracker, 1, "all", utc_at("2026-10-01T04:00:00Z"), 1.0);
    assert!(!is_valid_model_filter("bad\u{0001}model"));
    assert!(!is_valid_model_filter(&"x".repeat(201)));
    assert!(is_valid_model_filter("all"));
    let all = tracker.get_usage_models(None, &UsageFilter::default());
    assert_eq!(all, vec!["all"]);
    cleanup_usage_path(&path);
}

/// 协议字段分页透传：两种来源与旧数据（None）在 Key / 日期路径上都正确返回
#[tokio::test]
async fn test_record_protocol_persisted_and_paged() {
    let path = temp_usage_path("protocol_field");
    let tracker = UsageTracker::load(&path).unwrap();
    // CST 2026-10-01 10:00 起三条记录，间隔 1s（显式时间戳，不依赖 Utc::now）
    let base = utc_at("2026-10-01T02:00:00Z");
    inject_record_at_with_protocol(&tracker, base, Some("anthropic"));
    inject_record_at_with_protocol(
        &tracker,
        base + chrono::Duration::seconds(1),
        Some("openai"),
    );
    inject_record_at_with_protocol(&tracker, base + chrono::Duration::seconds(2), None);

    let page = tracker.get_records_paged(1, 1, 10, &HashMap::new());
    assert_eq!(page.records.len(), 3);
    let protocols: Vec<Option<&str>> = page.records.iter().map(|r| r.protocol.as_deref()).collect();
    // 记录按 created_at 降序：后写入的在前
    assert_eq!(protocols, vec![None, Some("openai"), Some("anthropic")]);

    // 序列化为 camelCase 且 None 时省略
    let value = serde_json::to_value(&page.records[1]).unwrap();
    assert_eq!(value["protocol"], "openai");
    let value_none = serde_json::to_value(&page.records[0]).unwrap();
    assert!(value_none.get("protocol").is_none());

    // 日期路径同样透传（固定查询 2026-10-01，与执行时刻无关）
    let daily = tracker.get_records_paged_by_date("2026-10-01", 1, 10, &HashMap::new());
    assert_eq!(daily.records.len(), 3);
    assert_eq!(daily.records[1].protocol.as_deref(), Some("openai"));

    cleanup_usage_path(&path);
}

/// record() 生产写入路径透传协议（RecordOptions.protocol → UsageRecord）
#[tokio::test]
async fn test_record_options_protocol_wired() {
    let path = temp_usage_path("protocol_record_options");
    let tracker = UsageTracker::load(&path).unwrap();
    tracker.record(
        1,
        "gpt-5.6-terra".to_string(),
        100,
        10,
        RecordOptions {
            protocol: Some("openai".to_string()),
            ..Default::default()
        },
    );
    let page = tracker.get_records_paged(1, 1, 10, &HashMap::new());
    assert_eq!(page.records.len(), 1);
    assert_eq!(page.records[0].protocol.as_deref(), Some("openai"));
    cleanup_usage_path(&path);
}

/// protocol 字段的 serde 兼容：旧 JSON（无该字段）反序列化为 None，且不回写
#[test]
fn test_usage_record_protocol_serde_compat() {
    let old_json = serde_json::json!({
        "apiKeyId": 1,
        "model": "claude-opus-4.6",
        "inputTokens": 100,
        "outputTokens": 10,
        "estimatedCost": 0.0,
        "cacheCreation5mInputTokens": 0,
        "cacheCreation1hInputTokens": 0,
        "createdAt": "2026-01-01T00:00:00Z"
    });
    let parsed: crate::model::usage::UsageRecord = serde_json::from_value(old_json).unwrap();
    assert_eq!(parsed.protocol, None);
    let reserialized = serde_json::to_value(&parsed).unwrap();
    assert!(reserialized.get("protocol").is_none());
}

/// 失败 / 客户端取消记录同样携带协议（RequestGuard 在入口设置）
#[tokio::test]
async fn test_protocol_recorded_on_failed_outcome() {
    let path = temp_usage_path("protocol_outcome");
    let tracker = Arc::new(UsageTracker::load(&path).unwrap());
    let now = std::time::Instant::now();
    {
        let mut guard = RequestGuard::new(
            Some(&tracker),
            Some(1),
            "claude-opus-4.6",
            true,
            now,
            None,
            None,
        )
        .unwrap();
        guard.set_protocol("openai");
        guard.fail("upstream error");
    }
    let page = tracker.get_records_paged(1, 1, 10, &HashMap::new());
    assert_eq!(page.records.len(), 1);
    assert_eq!(page.records[0].protocol.as_deref(), Some("openai"));
    assert_eq!(page.records[0].outcome.as_deref(), Some(OUTCOME_FAILED));

    // Drop 路径：不 settle、不 fail，离开作用域由 Drop 记为 client_aborted
    {
        let mut guard = RequestGuard::new(
            Some(&tracker),
            Some(9),
            "claude-opus-4.6",
            true,
            now,
            None,
            None,
        )
        .unwrap();
        guard.set_protocol("anthropic");
    }
    let page = tracker.get_records_paged(9, 1, 10, &HashMap::new());
    assert_eq!(page.records.len(), 1);
    assert_eq!(page.records[0].protocol.as_deref(), Some("anthropic"));
    assert_eq!(
        page.records[0].outcome.as_deref(),
        Some(OUTCOME_CLIENT_ABORTED)
    );
    cleanup_usage_path(&path);
}

#[test]
fn cst_range_checks_date_arithmetic_limits() {
    use super::aggregate::cst_date_range_to_utc;
    let min = chrono::NaiveDate::MIN.to_string();
    let max = chrono::NaiveDate::MAX.to_string();
    assert!(cst_date_range_to_utc(&min, &min).is_none());
    assert!(cst_date_range_to_utc(&max, &max).is_none());
}

#[tokio::test]
async fn interleaved_buckets_have_identical_quota_before_and_after_restart() {
    let path = temp_usage_path("quota_restart");
    let tracker = UsageTracker::load(&path).unwrap();
    let at = utc_at("2026-10-01T02:00:00Z");
    for (cid, charge) in [(1, 0.04), (2, 0.05), (1, 0.01)] {
        inject_key_record_at(&tracker, 7, Some(cid), at, charge, Some(charge));
    }
    assert_eq!(tracker.get_total_cost(7), 0.1);
    assert_eq!(tracker.get_total_credits(7), 0.1);
    tracker.flush().await.unwrap();
    let reloaded = UsageTracker::load(&path).unwrap();
    assert_eq!(reloaded.get_total_cost(7), tracker.get_total_cost(7));
    assert_eq!(reloaded.get_total_credits(7), tracker.get_total_credits(7));
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn equal_timestamp_order_survives_out_of_order_insert_in_other_key() {
    use super::{ExportAudience, ExportScope};
    let path = temp_usage_path("tie_order");
    let tracker = UsageTracker::load(&path).unwrap();
    let at = utc_at("2026-10-01T02:00:00Z");
    inject_credential_record_at(&tracker, 10, at, 0.01, None);
    inject_credential_record_at(&tracker, 10, at, 0.02, None);
    let labels = HashMap::new();
    inject_credential_record_at(&tracker, 10, at, 0.03, None);
    let assert_csv = || {
        for scope in [
            ExportScope::ApiKey(1),
            ExportScope::Credential {
                id: 10,
                filter: Default::default(),
            },
            ExportScope::DateRange {
                from: "2026-10-01",
                to: "2026-10-01",
                filter: Default::default(),
            },
        ] {
            let csv = tracker.export_records_csv(scope, ExportAudience::Admin, &labels);
            let mut rows = csv.lines();
            let col = rows
                .next()
                .unwrap()
                .split(',')
                .position(|v| v == "cost_usd")
                .unwrap();
            let costs: Vec<_> = rows.map(|row| row.split(',').nth(col).unwrap()).collect();
            assert_eq!(costs, ["0.010000", "0.020000", "0.030000"]);
        }
    };
    let assert_page = |page, cost| {
        assert_eq!(
            tracker.get_records_paged(1, page, 1, &labels).records[0].estimated_cost,
            cost
        );
        assert_eq!(
            tracker
                .get_records_paged_by_credential(10, page, 1, &labels)
                .records[0]
                .estimated_cost,
            cost
        );
        assert_eq!(
            tracker
                .get_records_paged_by_date("2026-10-01", page, 1, &labels)
                .records[0]
                .estimated_cost,
            cost
        );
    };
    assert_page(1, 0.01);
    assert_csv();
    let mut old = tracker.records.read().iter().next().unwrap().clone();
    old.created_at -= chrono::Duration::days(1);
    old.api_key_id = 2;
    old.credential_id = Some(20);
    tracker.records.write().push(old);
    assert_page(2, 0.02);
    assert_page(3, 0.03);
    assert_page(1, 0.01);
    assert_csv();
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn equal_timestamp_date_limits_keep_earliest_insertions() {
    let path = temp_usage_path("tie_cutoff");
    let tracker = UsageTracker::load(&path).unwrap();
    let day = "2026-10-01";
    let at = utc_at("2026-10-01T02:00:00Z");
    for sequence in 0..10_003 {
        inject_credential_record_at(&tracker, 10, at, f64::from(sequence), None);
    }
    let labels = HashMap::new();
    let assert_cutoffs = || {
        for (limit, page) in [
            (
                2_000,
                tracker.get_records_paged_by_date(day, 4, 500, &labels),
            ),
            (
                10_000,
                tracker.get_records_paged_by_date_range(day, day, 20, 500, &labels),
            ),
        ] {
            assert_eq!(page.total, limit);
            let members: Vec<_> = page
                .records
                .iter()
                .map(|r| r.estimated_cost as usize)
                .collect();
            assert_eq!(members, (limit - 500..limit).collect::<Vec<_>>());
        }
    };
    assert_cutoffs();
    inject_credential_record_at(&tracker, 10, at - chrono::Duration::days(1), 0.0, None);
    assert_cutoffs();
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn stores_report_write_errors_and_retry_latest_data() {
    use crate::model::{failure_log::FailureLogStore, throttle_log::ThrottleLogStore};
    // 加载失败后的降级实例没有 writer，无可刷盘内容，停机 flush 视为成功
    assert!(ThrottleLogStore::empty("unused").flush().await.is_ok());
    assert!(FailureLogStore::empty("unused").flush().await.is_ok());
    let path = temp_usage_path("flush_error");
    let throttle_path = path.with_file_name("throttle.json");
    let failure_path = path.with_file_name("failure.json");
    let usage = UsageTracker::load(&path).unwrap();
    let throttles = ThrottleLogStore::load(&throttle_path).unwrap();
    let failures = FailureLogStore::load(&failure_path).unwrap();
    for p in [&path, &throttle_path, &failure_path] {
        std::fs::create_dir(p).unwrap();
    }
    usage.record(1, "model".into(), 1, 1, Default::default());
    throttles.record(1, "api", 429, "first", None);
    failures.record(1, "api", 500, "first");
    assert!(usage.flush().await.is_err());
    assert!(throttles.flush().await.is_err());
    assert!(failures.flush().await.is_err());
    for p in [&path, &throttle_path, &failure_path] {
        std::fs::remove_dir(p).unwrap();
    }
    usage.record(1, "model".into(), 1, 1, Default::default());
    throttles.record(1, "api", 429, "second", None);
    failures.record(1, "api", 500, "second");
    usage.flush().await.unwrap();
    throttles.flush().await.unwrap();
    failures.flush().await.unwrap();
    for p in [&path, &throttle_path, &failure_path] {
        let json: Vec<serde_json::Value> =
            serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap();
        assert_eq!(json.len(), 2);
    }
    let reloaded = UsageTracker::load(&path).unwrap();
    assert_eq!(reloaded.get_summary(1).total_requests, 2);
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn concurrent_successes_and_failures_keep_record_order_monotonic() {
    let path = temp_usage_path("concurrent_record");
    let tracker = UsageTracker::load(&path).unwrap();
    let barrier = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        for key in 1..=4 {
            let tracker = &tracker;
            let barrier = &barrier;
            scope.spawn(move || {
                barrier.wait();
                for _ in 0..200 {
                    tracker.record(key, "model".into(), 1, 1, Default::default());
                    tracker.record_outcome(key, "model".into(), OUTCOME_FAILED, Default::default());
                }
            });
        }
    });
    assert!(tracker.records.read().is_monotonic());
    tracker.flush().await.unwrap();
    cleanup_usage_path(&path);
}

// ---- 单账号用量详情统计（get_usage_stats_for_credential） ----

/// 构造带完整质量字段的用量记录并同时写入日汇总与明细
#[allow(clippy::too_many_arguments)]
fn push_full_record(
    tracker: &UsageTracker,
    api_key_id: u32,
    credential_id: Option<u64>,
    model: &str,
    created_at: chrono::DateTime<chrono::Utc>,
    input_tokens: i32,
    output_tokens: i32,
    cache_read: Option<i32>,
    cost: f64,
    credits_used: Option<f64>,
    duration_ms: Option<u64>,
    first_token_ms: Option<u64>,
    thinking_token_count: Option<i32>,
    is_stream: Option<bool>,
    outcome: Option<&str>,
) {
    let record = crate::model::usage::UsageRecord {
        api_key_id,
        credential_id,
        codex_account_label: None,
        codex: None,
        model: model.to_string(),
        input_tokens,
        output_tokens,
        estimated_cost: cost,
        credits_used,
        cache_read_input_tokens: cache_read,
        cache_creation_input_tokens: None,
        cache_creation_5m_input_tokens: 0,
        cache_creation_1h_input_tokens: 0,
        created_at,
        client_ip: None,
        effort: None,
        first_token_ms,
        duration_ms,
        thinking_token_count,
        is_stream,
        user_agent: None,
        outcome: outcome.map(str::to_string),
        error_message: None,
        protocol: None,
    };
    if outcome.is_none() {
        tracker.daily.write().add(&record);
    }
    tracker.records.write().push(record);
}

fn usage_stats_now() -> chrono::DateTime<chrono::Utc> {
    // 固定基准：2026-10-20 04:00 UTC = 12:00 CST
    utc_at("2026-10-20T04:00:00Z")
}

#[tokio::test]
async fn test_usage_stats_default_range_aggregates_days_models_keys_and_quality() {
    let path = temp_usage_path("usage_stats_full");
    let tracker = UsageTracker::load(&path).unwrap();
    let now = usage_stats_now(); // CST 2026-10-20
    // 2026-10-20 CST（今日）: key1 / model A / 1000 in / 100 out / 250 cache / cost 1.0 / credits 2.0
    push_full_record(
        &tracker,
        1,
        Some(7),
        "model-a",
        utc_at("2026-10-20T02:00:00Z"),
        1000,
        100,
        Some(250),
        1.0,
        Some(2.0),
        Some(1000),
        Some(200),
        Some(30),
        Some(true),
        None,
    );
    // 2026-10-19 CST: key2 / model B / 500 in / 50 out / cost 3.0 / credits 1.0 / 非流式 / 无思考
    push_full_record(
        &tracker,
        2,
        Some(7),
        "model-b",
        utc_at("2026-10-19T02:00:00Z"),
        500,
        50,
        None,
        3.0,
        Some(1.0),
        Some(3000),
        Some(900),
        None,
        Some(false),
        None,
    );
    // 2026-10-18 CST: key1 / model A / 500 in / 50 out / cost 1.0 / credits 0.5
    push_full_record(
        &tracker,
        1,
        Some(7),
        "model-a",
        utc_at("2026-10-18T02:00:00Z"),
        500,
        50,
        None,
        1.0,
        Some(0.5),
        Some(2000),
        None,
        None,
        Some(true),
        None,
    );
    // 区间外（31 天前 CST 2026-09-19）不计入
    push_full_record(
        &tracker,
        1,
        Some(7),
        "model-a",
        utc_at("2026-09-19T02:00:00Z"),
        999,
        99,
        None,
        99.0,
        Some(99.0),
        None,
        None,
        None,
        None,
        None,
    );
    // 另一账号 8 的记录不计入
    push_full_record(
        &tracker,
        1,
        Some(8),
        "model-a",
        utc_at("2026-10-20T03:00:00Z"),
        100,
        10,
        None,
        5.0,
        Some(5.0),
        None,
        None,
        None,
        None,
        None,
    );
    // credential_id=None 的旧明细不计入质量样本
    push_full_record(
        &tracker,
        1,
        None,
        "model-a",
        utc_at("2026-10-20T03:00:00Z"),
        100,
        10,
        None,
        0.5,
        Some(0.5),
        None,
        None,
        None,
        None,
        None,
    );
    // 失败与客户端取消（只进明细）
    push_full_record(
        &tracker,
        1,
        Some(7),
        "model-a",
        utc_at("2026-10-20T03:10:00Z"),
        0,
        0,
        None,
        0.0,
        None,
        Some(500),
        None,
        None,
        None,
        Some(OUTCOME_FAILED),
    );
    push_full_record(
        &tracker,
        1,
        Some(7),
        "model-a",
        utc_at("2026-10-20T03:20:00Z"),
        0,
        0,
        None,
        0.0,
        None,
        Some(700),
        None,
        None,
        None,
        Some(OUTCOME_CLIENT_ABORTED),
    );

    let stats = tracker.get_usage_stats_for_credential_at(7, 30, now);
    assert_eq!(stats.credential_id, 7);
    assert_eq!(stats.period_days, 30);
    assert_eq!(stats.from_date, "2026-09-21");
    assert_eq!(stats.to_date, "2026-10-20");
    assert_eq!(stats.active_days, 3);
    assert_eq!(stats.total_requests, 3);
    assert_eq!(stats.total_input_tokens, 2000);
    assert_eq!(stats.total_output_tokens, 200);
    assert_eq!(stats.total_cache_read_tokens, 250);
    assert!((stats.total_credits - 3.5).abs() < 1e-9);
    assert!((stats.cache_hit_rate - 12.5).abs() < 1e-9);
    assert!((stats.avg_daily_requests - 1.0).abs() < 1e-9);
    assert!((stats.avg_daily_tokens - (2200.0 / 3.0)).abs() < 1e-9);
    assert!((stats.avg_daily_credits - (3.5 / 3.0)).abs() < 1e-9);

    // 今日（CST 2026-10-20）
    assert_eq!(stats.today.date, "2026-10-20");
    assert_eq!(stats.today.requests, 1);
    assert_eq!(stats.today.input_tokens, 1000);
    assert_eq!(stats.today.output_tokens, 100);
    assert!((stats.today.credits - 2.0).abs() < 1e-9);

    // 最高 Credits 日：10-18 为 0.5、10-19 为 1.0、10-20 为 2.0 → 10-20；最高请求日每项请求数均为 1，并列取 credits 更高者 10-20
    assert_eq!(
        stats.highest_credits_day.as_ref().unwrap().date,
        "2026-10-20"
    );
    assert_eq!(
        stats.highest_request_day.as_ref().unwrap().date,
        "2026-10-20"
    );

    // 历史升序
    let dates: Vec<&str> = stats.history.iter().map(|d| d.date.as_str()).collect();
    assert_eq!(dates, vec!["2026-10-18", "2026-10-19", "2026-10-20"]);

    // 模型按 credits 降序：model-a 2.5 > model-b 1.0
    assert_eq!(stats.models.len(), 2);
    assert_eq!(stats.models[0].model, "model-a");
    assert!((stats.models[0].credits - 2.5).abs() < 1e-9);
    assert_eq!(stats.models[1].model, "model-b");

    // Key 按请求数降序再按 apiKeyId 升序：key1 请求 2、key2 请求 1
    assert_eq!(stats.by_api_key.len(), 2);
    assert_eq!(stats.by_api_key[0].api_key_id, 1);
    assert_eq!(stats.by_api_key[0].requests, 2);
    assert!(stats.by_api_key[0].api_key_name.is_none());
    assert_eq!(stats.by_api_key[1].api_key_id, 2);
    assert_eq!(stats.by_api_key[1].requests, 1);

    // 质量：完成 3（10-20 1 条 + 10-19 1 条 + 10-18 1 条）+ 失败 1 + 取消 1，credential_id=None 不计入
    let q = &stats.quality;
    assert_eq!(q.completed_requests, 3);
    assert_eq!(q.failed_requests, 1);
    assert_eq!(q.client_aborted_requests, 1);
    assert!((q.error_rate - (1.0 / 5.0 * 100.0)).abs() < 1e-9);
    assert_eq!(q.duration_samples, 3); // 1000 / 3000 / 2000
    assert!((q.avg_duration_ms - 2000.0).abs() < 1e-9);
    assert!((q.p95_duration_ms - 3000.0).abs() < 1e-9);
    assert_eq!(q.first_token_samples, 2); // 200 / 900
    assert!((q.avg_first_token_ms - 550.0).abs() < 1e-9);
    assert_eq!(q.stream_requests, 2);
    assert!((q.stream_rate - (2.0 / 3.0 * 100.0)).abs() < 1e-9);
    assert_eq!(q.thinking_tokens, 30);
    assert!((q.thinking_token_rate - 15.0).abs() < 1e-9); // 30 / 200 output
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_usage_stats_empty_account_returns_zero_shape() {
    let path = temp_usage_path("usage_stats_empty");
    let tracker = UsageTracker::load(&path).unwrap();
    let now = usage_stats_now();
    let stats = tracker.get_usage_stats_for_credential_at(99, 30, now);
    assert_eq!(stats.period_days, 30);
    assert_eq!(stats.from_date, "2026-09-21");
    assert_eq!(stats.to_date, "2026-10-20");
    assert_eq!(stats.active_days, 0);
    assert_eq!(stats.total_requests, 0);
    assert_eq!(stats.cache_hit_rate, 0.0);
    assert!(stats.highest_credits_day.is_none());
    assert!(stats.highest_request_day.is_none());
    assert!(stats.history.is_empty());
    assert!(stats.models.is_empty());
    assert!(stats.by_api_key.is_empty());
    assert_eq!(stats.quality.completed_requests, 0);
    assert_eq!(stats.quality.error_rate, 0.0);
    assert_eq!(stats.quality.p95_duration_ms, 0.0);
    assert_eq!(stats.quality.thinking_token_rate, 0.0);
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_usage_stats_all_range_and_days_clamp() {
    let path = temp_usage_path("usage_stats_range");
    let tracker = UsageTracker::load(&path).unwrap();
    let now = usage_stats_now();
    push_full_record(
        &tracker,
        1,
        Some(7),
        "model-a",
        utc_at("2026-01-01T02:00:00Z"),
        100,
        10,
        None,
        1.0,
        Some(1.0),
        None,
        None,
        None,
        None,
        None,
    );
    push_full_record(
        &tracker,
        1,
        Some(7),
        "model-a",
        utc_at("2026-10-20T02:00:00Z"),
        100,
        10,
        None,
        2.0,
        Some(2.0),
        None,
        None,
        None,
        None,
        None,
    );

    // days=0 全部：periodDays=0，fromDate 取最早日期，toDate 恒今日
    let all = tracker.get_usage_stats_for_credential_at(7, 0, now);
    assert_eq!(all.period_days, 0);
    assert_eq!(all.from_date, "2026-01-01");
    assert_eq!(all.to_date, "2026-10-20");
    assert_eq!(all.total_requests, 2);
    assert_eq!(all.active_days, 2);

    // days=999 钳制为 366（今日减 365 天）
    let clamped = tracker.get_usage_stats_for_credential_at(7, 999, now);
    assert_eq!(clamped.period_days, 366);
    assert_eq!(clamped.from_date, "2025-10-20");
    assert_eq!(clamped.total_requests, 2);

    // days=1 仅今日
    let one = tracker.get_usage_stats_for_credential_at(7, 1, now);
    assert_eq!(one.period_days, 1);
    assert_eq!(one.from_date, "2026-10-20");
    assert_eq!(one.to_date, "2026-10-20");
    assert_eq!(one.total_requests, 1);
    assert_eq!(one.active_days, 1);

    // 无记录账号 days=0：fromDate 回退今日
    let empty_all = tracker.get_usage_stats_for_credential_at(123, 0, now);
    assert_eq!(empty_all.from_date, "2026-10-20");
    assert_eq!(empty_all.to_date, "2026-10-20");
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_usage_stats_quality_excludes_out_of_range_and_handles_none_samples() {
    let path = temp_usage_path("usage_stats_quality");
    let tracker = UsageTracker::load(&path).unwrap();
    let now = usage_stats_now();
    // 区间内完成记录：只有 1 条有 duration_ms，无 first_token_ms / is_stream / thinking
    push_full_record(
        &tracker,
        1,
        Some(7),
        "model-a",
        utc_at("2026-10-20T02:00:00Z"),
        100,
        10,
        None,
        1.0,
        Some(1.0),
        Some(1500),
        None,
        None,
        None,
        None,
    );
    // 区间外失败记录：不计入 failed_requests
    push_full_record(
        &tracker,
        1,
        Some(7),
        "model-a",
        utc_at("2026-08-01T02:00:00Z"),
        0,
        0,
        None,
        0.0,
        None,
        Some(100),
        None,
        None,
        None,
        Some(OUTCOME_FAILED),
    );
    let stats = tracker.get_usage_stats_for_credential_at(7, 30, now);
    let q = &stats.quality;
    assert_eq!(q.completed_requests, 1);
    assert_eq!(q.failed_requests, 0);
    assert_eq!(q.error_rate, 0.0);
    assert_eq!(q.duration_samples, 1);
    assert!((q.avg_duration_ms - 1500.0).abs() < 1e-9);
    assert!((q.p95_duration_ms - 1500.0).abs() < 1e-9);
    assert_eq!(q.first_token_samples, 0);
    assert_eq!(q.avg_first_token_ms, 0.0);
    assert_eq!(q.stream_requests, 0);
    assert_eq!(q.thinking_tokens, 0);
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_usage_stats_all_range_uses_earliest_detail_and_keeps_failures_before_first_success() {
    let path = temp_usage_path("usage_stats_all_failures");
    let tracker = UsageTracker::load(&path).unwrap();
    let now = usage_stats_now(); // CST 2026-10-20
    // 首次成功之前（2026-10-17）的失败与取消：只进明细
    push_full_record(
        &tracker,
        1,
        Some(7),
        "model-a",
        utc_at("2026-10-17T02:00:00Z"),
        0,
        0,
        None,
        0.0,
        None,
        Some(100),
        None,
        None,
        None,
        Some(OUTCOME_FAILED),
    );
    push_full_record(
        &tracker,
        1,
        Some(7),
        "model-a",
        utc_at("2026-10-16T02:00:00Z"),
        0,
        0,
        None,
        0.0,
        None,
        Some(100),
        None,
        None,
        None,
        Some(OUTCOME_CLIENT_ABORTED),
    );
    // 唯一一次成功（2026-10-20）
    push_full_record(
        &tracker,
        1,
        Some(7),
        "model-a",
        utc_at("2026-10-20T02:00:00Z"),
        100,
        10,
        None,
        1.0,
        Some(1.0),
        Some(1000),
        None,
        None,
        Some(true),
        None,
    );

    // days=0 全部：fromDate 取日汇总与明细最早日期（2026-10-16），失败/取消均计入
    let all = tracker.get_usage_stats_for_credential_at(7, 0, now);
    assert_eq!(all.from_date, "2026-10-16");
    assert_eq!(all.quality.completed_requests, 1);
    assert_eq!(all.quality.failed_requests, 1);
    assert_eq!(all.quality.client_aborted_requests, 1);
    assert!((all.quality.error_rate - (1.0 / 3.0 * 100.0)).abs() < 1e-9);
    // 费用/活跃天数仍只统计完成请求
    assert_eq!(all.active_days, 1);
    assert_eq!(all.total_requests, 1);

    // 近 7 天（from 2026-10-14）：包含全部三条
    let week = tracker.get_usage_stats_for_credential_at(7, 7, now);
    assert_eq!(week.quality.failed_requests, 1);
    assert_eq!(week.quality.client_aborted_requests, 1);
    assert_eq!(week.from_date, "2026-10-14");
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_usage_stats_all_range_ignores_future_rows_and_thinking_rate_uses_detail_output() {
    let path = temp_usage_path("usage_stats_all_bounds");
    let tracker = UsageTracker::load(&path).unwrap();
    let now = usage_stats_now(); // CST 2026-10-20
    // 未来日期（时钟回拨场景）：仅日汇总行，不应计入，避免 fromDate > toDate
    push_full_record(
        &tracker,
        1,
        Some(7),
        "model-a",
        utc_at("2026-10-21T02:00:00Z"),
        100,
        10,
        None,
        1.0,
        Some(1.0),
        Some(500),
        None,
        None,
        None,
        None,
    );
    // 今日完成：output=100、thinking=50，detail 输出 token 合计 100
    push_full_record(
        &tracker,
        1,
        Some(7),
        "model-a",
        utc_at("2026-10-20T02:00:00Z"),
        100,
        100,
        None,
        1.0,
        Some(1.0),
        Some(500),
        None,
        Some(50),
        Some(true),
        None,
    );

    let all = tracker.get_usage_stats_for_credential_at(7, 0, now);
    // 未来行整段排除
    assert_eq!(all.total_requests, 1);
    assert_eq!(all.total_output_tokens, 100);
    assert!(
        all.from_date <= all.to_date,
        "{} <= {}",
        all.from_date,
        all.to_date
    );
    assert_eq!(all.from_date, "2026-10-20");
    assert_eq!(all.to_date, "2026-10-20");
    // 思考 Token 占比分母为同一批明细完成记录的输出 token：50 / 100 = 50%
    assert_eq!(all.quality.thinking_tokens, 50);
    assert!((all.quality.thinking_token_rate - 50.0).abs() < 1e-9);
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_usage_stats_days_range_ignores_future_detail_records() {
    let path = temp_usage_path("usage_stats_future_detail");
    let tracker = UsageTracker::load(&path).unwrap();
    let now = usage_stats_now(); // CST 2026-10-20
    // 未来日期的明细（时钟回拨）：不应计入 30 天区间质量
    push_full_record(
        &tracker,
        1,
        Some(7),
        "model-a",
        utc_at("2026-10-21T02:00:00Z"),
        100,
        10,
        None,
        1.0,
        Some(1.0),
        Some(500),
        None,
        None,
        Some(true),
        Some(OUTCOME_FAILED),
    );
    let stats = tracker.get_usage_stats_for_credential_at(7, 30, now);
    assert_eq!(stats.quality.failed_requests, 0);
    assert_eq!(stats.total_requests, 0);
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_usage_stats_merges_model_aliases_into_single_model_row() {
    let path = temp_usage_path("usage_stats_model_alias");
    let tracker = UsageTracker::load(&path).unwrap();
    let now = usage_stats_now();
    // 同一上游模型的两个客户端写法：claude-haiku-4-5 与 claude-haiku-4.5
    // （数据里同样存在 sonnet-4-5 / sonnet-4.5 / 带日期后缀与 opus-4-6 / opus-4.6）
    push_full_record(
        &tracker,
        1,
        Some(7),
        "claude-haiku-4-5",
        utc_at("2026-10-19T02:00:00Z"),
        100,
        10,
        None,
        1.0,
        Some(4.0),
        None,
        None,
        None,
        None,
        None,
    );
    push_full_record(
        &tracker,
        1,
        Some(7),
        "claude-haiku-4.5",
        utc_at("2026-10-20T02:00:00Z"),
        100,
        10,
        None,
        1.0,
        Some(2.0),
        None,
        None,
        None,
        None,
        None,
    );
    push_full_record(
        &tracker,
        1,
        Some(7),
        "claude-sonnet-4-5-20250929",
        utc_at("2026-10-20T03:00:00Z"),
        100,
        10,
        None,
        1.0,
        Some(1.0),
        None,
        None,
        None,
        None,
        None,
    );
    push_full_record(
        &tracker,
        1,
        Some(7),
        "claude-sonnet-4.5",
        utc_at("2026-10-20T04:00:00Z"),
        100,
        10,
        None,
        1.0,
        Some(1.0),
        None,
        None,
        None,
        None,
        None,
    );

    let stats = tracker.get_usage_stats_for_credential_at(7, 30, now);
    // 两个 haiku 写法合并为一行，两个 sonnet 写法合并为一行
    assert_eq!(stats.models.len(), 2);
    let haiku = stats
        .models
        .iter()
        .find(|m| m.model == "claude-haiku-4.5")
        .expect("应归并为 claude-haiku-4.5");
    assert_eq!(haiku.requests, 2);
    assert!((haiku.credits - 6.0).abs() < 1e-9);
    let sonnet = stats
        .models
        .iter()
        .find(|m| m.model == "claude-sonnet-4.5")
        .expect("应归并为 claude-sonnet-4.5");
    assert_eq!(sonnet.requests, 2);
    assert!((sonnet.credits - 2.0).abs() < 1e-9);
    // 与归并前的原名列表无关：不再出现连字符 / 带日期后缀的别名
    assert!(stats.models.iter().all(|m| m.model != "claude-haiku-4-5"));
    assert!(
        stats
            .models
            .iter()
            .all(|m| m.model != "claude-sonnet-4-5-20250929")
    );
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_model_summaries_merges_model_aliases_into_single_model_row() {
    use crate::model::usage::UsageFilter;
    let path = temp_usage_path("model_summaries_alias");
    let tracker = UsageTracker::load(&path).unwrap();
    inject_model_record_at(
        &tracker,
        1,
        "claude-haiku-4-5",
        utc_at("2026-10-19T02:00:00Z"),
        3.0,
    );
    inject_model_record_at(
        &tracker,
        1,
        "claude-haiku-4.5",
        utc_at("2026-10-20T02:00:00Z"),
        2.0,
    );

    let all = tracker.get_model_summaries_filtered(None, UsageFilter::default());
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].model, "claude-haiku-4.5");
    assert_eq!(all[0].requests, 2);
    assert!((all[0].credits - 5.0).abs() < 1e-9);
    cleanup_usage_path(&path);
}

#[test]
fn canonical_model_name_keeps_codex_models_and_still_merges_kiro_aliases() {
    use super::aggregate::canonical_model_name;
    // Codex 模型名不能被 Kiro 的 map_model 关键词兜底改写（含 astra 会被归到 gpt-6.2-astra）
    for m in [
        "gpt-6.3-astra",
        "gpt-6.2-sol",
        "gpt-6-sol",
        "gpt-5.5",
        "gpt-5.3-codex-spark",
    ] {
        assert_eq!(canonical_model_name(m), m);
    }
    // Kiro 别名归一不受影响
    assert_eq!(
        canonical_model_name("claude-haiku-4-5"),
        canonical_model_name("claude-haiku-4.5")
    );
    assert_eq!(canonical_model_name("GPT 6.2 Astra"), "gpt-6.2-astra");
}

#[tokio::test]
async fn codex_requests_are_priced_with_codex_rates_not_the_claude_fallback() {
    use crate::model::usage::{CodexIdentity, CodexRequest};
    let path = temp_usage_path("codex_pricing");
    let tracker = UsageTracker::load(&path).unwrap();
    let codex = Some(CodexRequest {
        account: CodexIdentity {
            id: 1,
            created_at: chrono::Utc::now(),
        },
        retried: false,
    });
    // gpt-6.2-astra：输入 $8 / 缓存读取 $0.4 / 输出 $40（每百万 tokens）
    // 1M 输入中 500K 命中缓存，另 100K 输出：0.5×8 + 0.5×0.4 + 0.1×40 = 8.2
    tracker.record(
        1,
        "gpt-6.2-astra".to_string(),
        1_000_000,
        100_000,
        RecordOptions {
            codex,
            cache_read_input_tokens: Some(500_000),
            ..Default::default()
        },
    );
    let page = tracker.get_records_paged(1, 1, 10, &HashMap::new());
    let item = &page.records[0];
    assert!(
        (item.estimated_cost - 8.2).abs() < 1e-9,
        "{}",
        item.estimated_cost
    );
    assert!(item.is_codex);
    // 同一模型名走 Kiro 链路仍是原兜底价，不受影响
    assert!((calculate_cost("gpt-6.2-astra", 1_000_000, 100_000) - 4.5).abs() < 1e-9);
    cleanup_usage_path(&path);
}

#[tokio::test]
async fn test_credential_pagination_model_filter_monotonic_and_zero_match() {
    use crate::model::usage::UsageFilter;
    let path = temp_usage_path("cred_page_model_filter");
    let tracker = UsageTracker::load(&path).unwrap();
    // 按时间顺序插入，保持 monotonic_time 为真
    inject_model_record_at(
        &tracker,
        7,
        "claude-opus-4.6",
        utc_at("2026-10-01T02:00:00Z"),
        1.0,
    );
    inject_model_record_at(
        &tracker,
        7,
        "claude-sonnet-4.5",
        utc_at("2026-10-02T02:00:00Z"),
        1.0,
    );
    inject_model_record_at(
        &tracker,
        7,
        "claude-opus-4.6",
        utc_at("2026-10-03T02:00:00Z"),
        1.0,
    );
    assert!(tracker.records.read().is_monotonic());
    let labels = HashMap::new();
    let filter = UsageFilter {
        model: Some(crate::model::usage::canonical_model_name("claude-opus-4-6")),
        ..Default::default()
    };
    let page1 = tracker.get_records_paged_by_credential_filtered(7, 1, 1, &labels, &filter);
    assert_eq!(page1.total, 2);
    assert_eq!(page1.records.len(), 1);
    // 页码越界 clamp 到末页
    let page99 = tracker.get_records_paged_by_credential_filtered(7, 99, 1, &labels, &filter);
    assert_eq!(page99.page, 2);
    assert_eq!(page99.records[0].model, "claude-opus-4.6");
    // 零匹配
    let none = UsageFilter {
        model: Some("nonexistent-model".to_string()),
        ..Default::default()
    };
    let empty = tracker.get_records_paged_by_credential_filtered(7, 1, 1, &labels, &none);
    assert_eq!(empty.total, 0);
    assert!(empty.records.is_empty());
    cleanup_usage_path(&path);
}
