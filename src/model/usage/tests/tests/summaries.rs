//! 日汇总、账号 / Key 维度区间汇总与按模型分组（自 tests.rs 拆分，纯代码搬移）。

use super::*;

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
        model: "claude-opus-4.6".to_string(),
    };

    // 两个维度同时过滤：必须都命中；无账号记录被账号维度排除
    let both = UsageFilter {
        api_key_id: Some(1),
        credential_id: Some(7),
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
    };
    assert!(key_only.matches_record(&rec(1, None)));
    assert!(key_only.matches_record(&rec(1, Some(7))));
    assert!(!key_only.matches_record(&rec(2, Some(7))));
    assert!(key_only.matches_daily_key(&key(1, None)));

    // 仅账号：无账号记录被排除
    let acct_only = UsageFilter {
        api_key_id: None,
        credential_id: Some(7),
    };
    assert!(acct_only.matches_record(&rec(9, Some(7))));
    assert!(!acct_only.matches_record(&rec(9, None)));
    assert!(!acct_only.matches_daily_key(&key(9, None)));

    // 全 None：全部放行
    let none = UsageFilter::default();
    assert!(none.matches_record(&rec(9, None)));
    assert!(none.matches_daily_key(&key(9, None)));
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

    // 不限日期：跨日累加，credits 降序（opus 5.0 在 sonnet 1.0 之前）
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
        },
    );
    assert_eq!(acct2.len(), 1);
    assert_eq!(acct2[0].model, "claude-sonnet-4.5");
    cleanup_usage_path(&path);
}
