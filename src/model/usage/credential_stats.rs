//! 单账号用量详情统计：日汇总区间聚合 + 留存明细质量指标。
//!
//! 供 `GET /api/admin/credentials/:id/usage/stats` 使用；数据源分工：
//! - 区间汇总 / 今日 / 最高日 / 历史 / 模型 / Key 读不裁剪的日汇总（仅正常完成请求）；
//! - 质量指标读留存明细（含失败与客户端取消），两者在同一快照锁序下读取（records → daily）。
use std::collections::BTreeMap;

use chrono::{FixedOffset, NaiveDate, Utc};
use serde::Serialize;

use super::UsageTracker;
use super::aggregate::{DailyStore, DayTotals, cst_date_of, cst_date_range_to_utc};
use super::outcome::{OUTCOME_CLIENT_ABORTED, OUTCOME_FAILED};

/// 区间天数上限（与 `get_range_summary_for_credential` 一致）
const MAX_RANGE_DAYS: u32 = 366;

/// 单账号用量统计的按日历史项（仅含请求数大于 0 的 CST 日期）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialUsageDayStat {
    pub date: String,
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cost: f64,
    pub credits: f64,
    pub credits_saved: f64,
}

impl CredentialUsageDayStat {
    fn from_totals(date: &str, t: &DayTotals) -> Self {
        Self {
            date: date.to_string(),
            requests: t.requests,
            input_tokens: t.input_tokens,
            output_tokens: t.output_tokens,
            cache_read_tokens: t.cache_read_tokens,
            cost: t.cost,
            credits: t.credits,
            credits_saved: t.credits_saved,
        }
    }
}

/// 单账号用量统计的今日概览
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialUsageTodayStat {
    pub date: String,
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost: f64,
    pub credits: f64,
}

/// 单账号用量统计的最高费用日 / 最高请求日摘要
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialUsageHighlightDay {
    pub date: String,
    pub requests: u64,
    pub cost: f64,
    pub credits: f64,
}

/// 单账号用量统计的按模型聚合项
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialUsageModelStat {
    pub model: String,
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cost: f64,
    pub credits: f64,
    pub credits_saved: f64,
}

impl CredentialUsageModelStat {
    fn from_totals(model: String, t: &DayTotals) -> Self {
        Self {
            model,
            requests: t.requests,
            input_tokens: t.input_tokens,
            output_tokens: t.output_tokens,
            cache_read_tokens: t.cache_read_tokens,
            cost: t.cost,
            credits: t.credits,
            credits_saved: t.credits_saved,
        }
    }
}

/// 单账号用量统计的按 API Key 聚合项（名称与脱敏由 admin 层补齐）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialUsageKeyStat {
    pub api_key_id: u32,
    pub api_key_name: Option<String>,
    pub api_key_masked: Option<String>,
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost: f64,
    pub credits: f64,
}

impl CredentialUsageKeyStat {
    fn from_totals(api_key_id: u32, t: &DayTotals) -> Self {
        Self {
            api_key_id,
            api_key_name: None,
            api_key_masked: None,
            requests: t.requests,
            input_tokens: t.input_tokens,
            output_tokens: t.output_tokens,
            cost: t.cost,
            credits: t.credits,
        }
    }
}

/// 单账号响应质量指标（基于留存明细记录）
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageQualityStats {
    pub completed_requests: u64,
    pub failed_requests: u64,
    pub client_aborted_requests: u64,
    pub error_rate: f64,
    pub avg_duration_ms: f64,
    pub avg_first_token_ms: f64,
    pub p95_duration_ms: f64,
    pub duration_samples: u64,
    pub first_token_samples: u64,
    pub stream_requests: u64,
    pub stream_rate: f64,
    pub thinking_tokens: u64,
    pub thinking_token_rate: f64,
}

/// 单账号用量详情统计（`GET /api/admin/credentials/:id/usage/stats` 响应体）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialUsageStats {
    pub credential_id: u64,
    /// 区间天数；0 表示全部区间
    pub period_days: u32,
    pub from_date: String,
    pub to_date: String,
    pub active_days: u64,
    pub total_requests: u64,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub total_cache_read_tokens: u64,
    pub total_cost: f64,
    pub total_credits: f64,
    pub total_credits_saved: f64,
    pub cache_hit_rate: f64,
    pub avg_daily_requests: f64,
    pub avg_daily_tokens: f64,
    pub avg_daily_cost: f64,
    pub today: CredentialUsageTodayStat,
    pub highest_cost_day: Option<CredentialUsageHighlightDay>,
    pub highest_request_day: Option<CredentialUsageHighlightDay>,
    pub history: Vec<CredentialUsageDayStat>,
    pub models: Vec<CredentialUsageModelStat>,
    pub by_api_key: Vec<CredentialUsageKeyStat>,
    pub quality: UsageQualityStats,
}

/// 解析后的 CST 区间
struct StatsRange {
    period_days: u32,
    from_s: String,
    to_s: String,
    all_range: bool,
}

impl StatsRange {
    fn resolve(days: u32, today_s: &str) -> Self {
        let (period_days, from_s, all_range) = if days == 0 {
            (0, today_s.to_string(), true)
        } else {
            let clamped = days.clamp(1, MAX_RANGE_DAYS);
            let today =
                NaiveDate::parse_from_str(today_s, "%Y-%m-%d").expect("today_s 为 CST 日期字符串");
            let from = today - chrono::Duration::days((clamped - 1) as i64);
            (clamped, from.format("%Y-%m-%d").to_string(), false)
        };
        Self {
            period_days,
            from_s,
            to_s: today_s.to_string(),
            all_range,
        }
    }

    fn contains(&self, date: &str) -> bool {
        let upper_ok = date <= self.to_s.as_str();
        upper_ok && (self.all_range || date >= self.from_s.as_str())
    }
}

/// 锁内日汇总聚合结果
#[derive(Default)]
struct DailyAggregate {
    by_date: BTreeMap<String, DayTotals>,
    by_model: BTreeMap<String, DayTotals>,
    by_key: BTreeMap<u32, DayTotals>,
    total: DayTotals,
    today_totals: DayTotals,
    earliest_daily_date: Option<String>,
}

impl DailyAggregate {
    fn merge_row(&mut self, key: &super::aggregate::DailyKey, totals: &DayTotals, to_s: &str) {
        self.total.merge(totals);
        self.by_date
            .entry(key.date.clone())
            .or_default()
            .merge(totals);
        self.by_model
            .entry(key.model.clone())
            .or_default()
            .merge(totals);
        self.by_key.entry(key.api_key_id).or_default().merge(totals);
        if key.date == to_s {
            self.today_totals.merge(totals);
        }
        if self
            .earliest_daily_date
            .as_ref()
            .is_none_or(|d| key.date < *d)
        {
            self.earliest_daily_date = Some(key.date.clone());
        }
    }
}

/// 质量累加器（锁内逐条累加，锁外 finalize）
#[derive(Default)]
struct QualityAcc {
    durations: Vec<u64>,
    first_token_sum: f64,
    first_token_samples: u64,
    completed: u64,
    failed: u64,
    aborted: u64,
    stream: u64,
    thinking: u64,
    completed_output_tokens: u64,
}

impl QualityAcc {
    fn push(&mut self, r: &super::UsageRecord) {
        match r.outcome.as_deref() {
            Some(OUTCOME_FAILED) => {
                self.failed += 1;
                return;
            }
            Some(OUTCOME_CLIENT_ABORTED) => {
                self.aborted += 1;
                return;
            }
            Some(_) => return,
            None => self.completed += 1,
        }
        if let Some(d) = r.duration_ms.filter(|d| *d > 0) {
            self.durations.push(d);
        }
        if let Some(ft) = r.first_token_ms.filter(|ft| *ft > 0) {
            self.first_token_samples += 1;
            self.first_token_sum += ft as f64;
        }
        if r.is_stream == Some(true) {
            self.stream += 1;
        }
        self.thinking += r.thinking_token_count.unwrap_or(0).max(0) as u64;
        self.completed_output_tokens += r.output_tokens.max(0) as u64;
    }

    fn finalize(mut self) -> UsageQualityStats {
        let duration_samples = self.durations.len() as u64;
        let avg_duration_ms = if duration_samples > 0 {
            self.durations.iter().sum::<u64>() as f64 / duration_samples as f64
        } else {
            0.0
        };
        let p95_duration_ms = if duration_samples > 0 {
            self.durations.sort_unstable();
            let idx = ((duration_samples as f64) * 0.95).ceil() as usize;
            let idx = idx.saturating_sub(1).min(self.durations.len() - 1);
            self.durations[idx] as f64
        } else {
            0.0
        };
        let attempts = self.completed + self.failed + self.aborted;
        UsageQualityStats {
            completed_requests: self.completed,
            failed_requests: self.failed,
            client_aborted_requests: self.aborted,
            error_rate: ratio_percent(self.failed, attempts),
            avg_duration_ms,
            avg_first_token_ms: if self.first_token_samples > 0 {
                self.first_token_sum / self.first_token_samples as f64
            } else {
                0.0
            },
            p95_duration_ms,
            duration_samples,
            first_token_samples: self.first_token_samples,
            stream_requests: self.stream,
            stream_rate: ratio_percent(self.stream, self.completed),
            thinking_tokens: self.thinking,
            thinking_token_rate: ratio_percent(self.thinking, self.completed_output_tokens),
        }
    }
}

fn ratio_percent(part: u64, total: u64) -> f64 {
    if total > 0 {
        part as f64 / total as f64 * 100.0
    } else {
        0.0
    }
}

/// 明细满足区间条件（`all_range` 时无下界，仅 `<= toDate`）
fn record_in_range(
    created_at: chrono::DateTime<Utc>,
    bounds: Option<(chrono::DateTime<Utc>, chrono::DateTime<Utc>)>,
    from_s: &str,
    to_s: &str,
    all_range: bool,
) -> bool {
    match bounds {
        Some((start, end)) => created_at < end && (all_range || created_at >= start),
        None => {
            let date = cst_date_of(&created_at);
            date.as_str() <= to_s && (all_range || date.as_str() >= from_s)
        }
    }
}

impl UsageTracker {
    /// 单账号用量详情统计（`days` 语义与 `get_range_summary_for_credential` 一致：
    /// 非零钳制到 1..=366，0 表示全部留存日期；「今日」取当前 UTC 转换的 CST 日期）。
    pub fn get_usage_stats_for_credential(
        &self,
        credential_id: u64,
        days: u32,
    ) -> CredentialUsageStats {
        self.get_usage_stats_for_credential_at(credential_id, days, Utc::now())
    }

    /// 同上，基准时间可注入（测试固定 `now`，避免 CST 午夜边界抖动）。
    ///
    /// 锁序与写入路径 `record()` 一致：先取 `records` 读锁再取 `daily` 读锁，
    /// 保证日汇总与质量明细来自同一快照（避免两把锁分开获取时被写入穿插）。
    pub fn get_usage_stats_for_credential_at(
        &self,
        credential_id: u64,
        days: u32,
        now: chrono::DateTime<Utc>,
    ) -> CredentialUsageStats {
        let cst = FixedOffset::east_opt(8 * 3600).unwrap();
        let today_s = now.with_timezone(&cst).format("%Y-%m-%d").to_string();
        let range = StatsRange::resolve(days, &today_s);

        // 同一快照：先 records 后 daily（与 record() 锁序一致）
        let records = self.records.read();
        let daily = self.daily.read();
        let agg = aggregate_daily(&daily, credential_id, &range);
        let from_s = effective_from(&range, &agg, &records, credential_id);
        let quality = quality_stats(&records, credential_id, &from_s, &range);
        drop(daily);
        drop(records);

        assemble_stats(credential_id, &range, from_s, agg, quality)
    }
}

/// 锁内合并该账号区间内的全部日汇总行
fn aggregate_daily(daily: &DailyStore, credential_id: u64, range: &StatsRange) -> DailyAggregate {
    let mut agg = DailyAggregate::default();
    for (k, t) in daily.iter() {
        if k.credential_id == Some(credential_id) && range.contains(k.date.as_str()) {
            agg.merge_row(k, t, &range.to_s);
        }
    }
    agg
}

/// 全部区间的 fromDate：取日汇总与明细两种数据源的最早日期（失败/取消只进明细，
/// 不取下界会漏计首次成功之前的失败与取消）；无任何记录回退今日。
fn effective_from(
    range: &StatsRange,
    agg: &DailyAggregate,
    records: &super::UsageRecordStore,
    credential_id: u64,
) -> String {
    if !range.all_range {
        return range.from_s.clone();
    }
    let first_detail = records
        .iter_by_credential(credential_id)
        .map(|r| cst_date_of(&r.created_at))
        .min();
    agg.earliest_daily_date
        .iter()
        .chain(first_detail.iter())
        .min()
        .cloned()
        .unwrap_or_else(|| range.to_s.clone())
}

/// 基于留存明细计算质量指标（只读索引迭代器，UTC 区间整型比较，不逐条格式化）
fn quality_stats(
    records: &super::UsageRecordStore,
    credential_id: u64,
    from_s: &str,
    range: &StatsRange,
) -> UsageQualityStats {
    let bounds = cst_date_range_to_utc(from_s, &range.to_s);
    let mut acc = QualityAcc::default();
    for r in records.iter_by_credential(credential_id) {
        if record_in_range(r.created_at, bounds, from_s, &range.to_s, range.all_range) {
            acc.push(r);
        }
    }
    acc.finalize()
}

/// 组装响应（历史 / 最高日 / 模型 / Key / 日均与各项比率）
fn assemble_stats(
    credential_id: u64,
    range: &StatsRange,
    from_date: String,
    agg: DailyAggregate,
    quality: UsageQualityStats,
) -> CredentialUsageStats {
    let history: Vec<CredentialUsageDayStat> = agg
        .by_date
        .iter()
        .filter(|(_, t)| t.requests > 0)
        .map(|(date, t)| CredentialUsageDayStat::from_totals(date, t))
        .collect();
    let active_days = history.len() as u64;
    let (highest_cost_day, highest_request_day) = highlight_days(&agg.by_date);
    let models = sorted_models(agg.by_model);
    let by_api_key = sorted_keys(agg.by_key);
    let total = agg.total;
    let total_tokens = total.input_tokens + total.output_tokens;
    let per_active = |value: f64| {
        if active_days > 0 {
            value / active_days as f64
        } else {
            0.0
        }
    };
    CredentialUsageStats {
        credential_id,
        period_days: range.period_days,
        from_date,
        to_date: range.to_s.clone(),
        active_days,
        total_requests: total.requests,
        total_input_tokens: total.input_tokens,
        total_output_tokens: total.output_tokens,
        total_cache_read_tokens: total.cache_read_tokens,
        total_cost: total.cost,
        total_credits: total.credits,
        total_credits_saved: total.credits_saved,
        cache_hit_rate: ratio_percent(total.cache_read_tokens, total.input_tokens),
        avg_daily_requests: per_active(total.requests as f64),
        avg_daily_tokens: per_active(total_tokens as f64),
        avg_daily_cost: per_active(total.cost),
        today: CredentialUsageTodayStat {
            date: range.to_s.clone(),
            requests: agg.today_totals.requests,
            input_tokens: agg.today_totals.input_tokens,
            output_tokens: agg.today_totals.output_tokens,
            cost: agg.today_totals.cost,
            credits: agg.today_totals.credits,
        },
        highest_cost_day,
        highest_request_day,
        history,
        models,
        by_api_key,
        quality,
    }
}

/// 最高费用日 / 最高请求日（并列规则见 spec；BTreeMap 已按日期升序，先到者胜）
fn highlight_days(
    by_date: &BTreeMap<String, DayTotals>,
) -> (
    Option<CredentialUsageHighlightDay>,
    Option<CredentialUsageHighlightDay>,
) {
    let to_highlight = |date: &str, t: &DayTotals| CredentialUsageHighlightDay {
        date: date.to_string(),
        requests: t.requests,
        cost: t.cost,
        credits: t.credits,
    };
    let (mut best_cost, mut best_req): (
        Option<CredentialUsageHighlightDay>,
        Option<CredentialUsageHighlightDay>,
    ) = (None, None);
    for (date, t) in by_date {
        if t.requests == 0 {
            continue;
        }
        let better_cost = match &best_cost {
            None => true,
            Some(h) => t.cost > h.cost || (t.cost == h.cost && t.requests > h.requests),
        };
        if better_cost {
            best_cost = Some(to_highlight(date, t));
        }
        let better_req = match &best_req {
            None => true,
            Some(h) => t.requests > h.requests || (t.requests == h.requests && t.cost > h.cost),
        };
        if better_req {
            best_req = Some(to_highlight(date, t));
        }
    }
    (best_cost, best_req)
}

fn sorted_models(by_model: BTreeMap<String, DayTotals>) -> Vec<CredentialUsageModelStat> {
    let mut models: Vec<CredentialUsageModelStat> = by_model
        .into_iter()
        .map(|(model, t)| CredentialUsageModelStat::from_totals(model, &t))
        .collect();
    models.sort_by(|a, b| {
        b.credits
            .total_cmp(&a.credits)
            .then_with(|| a.model.cmp(&b.model))
    });
    models
}

fn sorted_keys(by_key: BTreeMap<u32, DayTotals>) -> Vec<CredentialUsageKeyStat> {
    let mut keys: Vec<CredentialUsageKeyStat> = by_key
        .into_iter()
        .map(|(id, t)| CredentialUsageKeyStat::from_totals(id, &t))
        .collect();
    keys.sort_by(|a, b| {
        b.requests
            .cmp(&a.requests)
            .then_with(|| a.api_key_id.cmp(&b.api_key_id))
    });
    keys
}
