//! 用量日报：按日期（CST）汇总的单日/单账号用量结构与日报查询。
use chrono::FixedOffset;
use serde::Serialize;

use super::aggregate::{DailyKey, DayTotals, cst_date_of};
use super::pagination::{UsageRecordItem, UsageRecordsPage};
use super::{ModelUsage, UsageRecord, UsageTracker, get_k_ref};

/// 单日明细查询的截断上限（既有行为，保持不变）
const MAX_DAILY_TOTAL: usize = 2000;
/// 区间明细查询的截断上限：降序保留最新 10000 条（OpenSpec T6 用户裁决值；
/// 独立于单 Key 明细存量上限 MAX_RECORDS_PER_KEY）
const MAX_RANGE_TOTAL: usize = 10_000;

/// 使用日志查询过滤条件（按 API Key 与/或 账号过滤；None 表示不过滤该维度）
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct UsageFilter {
    pub api_key_id: Option<u32>,
    pub credential_id: Option<u64>,
}

impl UsageFilter {
    pub(crate) fn matches_daily_key(&self, k: &DailyKey) -> bool {
        self.api_key_id.is_none_or(|id| k.api_key_id == id)
            && self
                .credential_id
                .is_none_or(|cid| k.credential_id == Some(cid))
    }

    pub(crate) fn matches_record(&self, r: &UsageRecord) -> bool {
        self.api_key_id.is_none_or(|id| r.api_key_id == id)
            && self
                .credential_id
                .is_none_or(|cid| r.credential_id == Some(cid))
    }
}

/// 按日期汇总的用量
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DailySummary {
    pub date: String,
    pub total_requests: u64,
    pub total_cost: f64,
    pub total_credits: f64,
    /// 节省的 credits 总量（仅含有 credits_used 的记录）
    pub total_credits_saved: f64,
    /// 累计输入 tokens（含 cache 命中部分）
    pub total_input_tokens: u64,
    /// 累计输出 tokens
    pub total_output_tokens: u64,
    /// 累计 cache 命中的输入 tokens（None 按 0 计入）
    pub total_cache_read_tokens: u64,
}

/// 指定账号在指定 CST 日期的用量汇总
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialDaySummary {
    pub date: String,
    pub credential_id: u64,
    pub total_requests: u64,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub total_cost: f64,
    pub total_credits: f64,
    /// 节省的 credits 总量（仅含有 credits_used 的记录）
    pub total_credits_saved: f64,
    /// 累计 cache 命中的输入 tokens（None 按 0 计入）
    pub total_cache_read_tokens: u64,
}

/// 指定账号在 CST 最近 N 天（含今日）的用量汇总
///
/// 数据源为日汇总，不受明细裁剪影响。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialRangeSummary {
    pub credential_id: u64,
    /// 区间起始 CST 日期（含），格式 YYYY-MM-DD
    pub from_date: String,
    /// 区间结束 CST 日期（含），恒为今日
    pub to_date: String,
    pub total_requests: u64,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub total_cost: f64,
    pub total_credits: f64,
    /// 节省的 credits 总量（仅含有 credits_used 的记录）
    pub total_credits_saved: f64,
    /// 累计 cache 命中的输入 tokens（None 按 0 计入）
    pub total_cache_read_tokens: u64,
}

/// 指定 API Key 在 CST 最近 N 天（含今日）的用量汇总
///
/// 数据源为日汇总，不受明细分页与单 Key 留存上限影响。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiKeyRangeSummary {
    pub api_key_id: u32,
    /// 区间起始 CST 日期（含），格式 YYYY-MM-DD
    pub from_date: String,
    /// 区间结束 CST 日期（含），恒为今日
    pub to_date: String,
    pub total_requests: u64,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub total_cost: f64,
    pub total_credits: f64,
    /// 节省的 credits 总量（仅含有 credits_used 的记录）
    pub total_credits_saved: f64,
    /// 累计 cache 命中的输入 tokens（None 按 0 计入）
    pub total_cache_read_tokens: u64,
}

/// 指定账号全部留存统计的用量汇总
///
/// 数据源为日汇总（不受明细裁剪影响），覆盖日汇总上线以来的全部请求；
/// 更早且已被旧版本裁剪的历史无法恢复。费用为估算 USD，Credits 真实用量优先、缺失按模型回退估算。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialUsageSummary {
    pub credential_id: u64,
    pub total_requests: u64,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub total_cost: f64,
    pub total_credits: f64,
    /// 节省的 credits 总量（仅含有 credits_used 的记录）
    pub total_credits_saved: f64,
    /// 累计 cache 命中的输入 tokens（None 按 0 计入）
    pub total_cache_read_tokens: u64,
}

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

impl UsageTracker {
    /// 汇总指定账号满足 `keep` 条件的日汇总行
    fn sum_credential(&self, credential_id: u64, keep: impl Fn(&DailyKey) -> bool) -> DayTotals {
        let mut total = DayTotals::default();
        for (k, t) in self.daily.read().iter() {
            if k.credential_id == Some(credential_id) && keep(k) {
                total.merge(t);
            }
        }
        total
    }

    /// 按账号聚合全部留存统计（不限日期）。
    ///
    /// 无记录时返回零值汇总（不报错），与 `get_today_summary_for_credential` 一致。
    pub fn get_summary_for_credential(&self, credential_id: u64) -> CredentialUsageSummary {
        let t = self.sum_credential(credential_id, |_| true);
        CredentialUsageSummary {
            credential_id,
            total_requests: t.requests,
            total_input_tokens: t.input_tokens,
            total_output_tokens: t.output_tokens,
            total_cache_read_tokens: t.cache_read_tokens,
            total_cost: t.cost,
            total_credits: t.credits,
            total_credits_saved: t.credits_saved,
        }
    }

    /// 按 CST（UTC+8）当前日期聚合指定 credential 的用量。
    ///
    /// 返回结构包含今日的请求数、输入/输出 token、估算费用、credits 用量及节省值。
    /// 当 credential 在今日没有记录时返回零值汇总（不报错）。
    pub fn get_today_summary_for_credential(&self, credential_id: u64) -> CredentialDaySummary {
        let today = cst_date_of(&chrono::Utc::now());
        let t = self.sum_credential(credential_id, |k| k.date == today);
        CredentialDaySummary {
            date: today,
            credential_id,
            total_requests: t.requests,
            total_input_tokens: t.input_tokens,
            total_output_tokens: t.output_tokens,
            total_cache_read_tokens: t.cache_read_tokens,
            total_cost: t.cost,
            total_credits: t.credits,
            total_credits_saved: t.credits_saved,
        }
    }

    /// 按 CST（UTC+8）聚合指定 credential 最近 N 天（含今日）的用量。
    ///
    /// 区间为 [今日 - (days-1), 今日]，闭区间按 CST 归属日比较；
    /// 聚合口径与 `get_today_summary_for_credential` 完全一致。
    /// 无记录时返回零值汇总（不报错）。
    pub fn get_range_summary_for_credential(
        &self,
        credential_id: u64,
        days: u32,
    ) -> CredentialRangeSummary {
        // 防御极大入参：NaiveDate 减法越界会 panic，区间查询无理由超过留存窗口
        const MAX_RANGE_DAYS: u32 = 366;
        let days = days.clamp(1, MAX_RANGE_DAYS);
        let cst = FixedOffset::east_opt(8 * 3600).unwrap();
        let today = chrono::Utc::now().with_timezone(&cst).date_naive();
        let from = today - chrono::Duration::days((days - 1) as i64);
        let from_s = from.format("%Y-%m-%d").to_string();
        let to_s = today.format("%Y-%m-%d").to_string();

        // YYYY-MM-DD 字典序即时间序
        let t = self.sum_credential(credential_id, |k| {
            from_s.as_str() <= k.date.as_str() && k.date.as_str() <= to_s.as_str()
        });
        CredentialRangeSummary {
            credential_id,
            from_date: from_s,
            to_date: to_s,
            total_requests: t.requests,
            total_input_tokens: t.input_tokens,
            total_output_tokens: t.output_tokens,
            total_cache_read_tokens: t.cache_read_tokens,
            total_cost: t.cost,
            total_credits: t.credits,
            total_credits_saved: t.credits_saved,
        }
    }

    /// 按 CST（UTC+8）聚合指定 API Key 最近 N 天（含今日）的用量。
    ///
    /// 口径与 `get_range_summary_for_credential` 一致：区间 [今日-(days-1), 今日]，
    /// 读日汇总。无记录时返回零值汇总（不报错）。
    pub fn get_range_summary_for_key(&self, api_key_id: u32, days: u32) -> ApiKeyRangeSummary {
        const MAX_RANGE_DAYS: u32 = 366;
        let days = days.clamp(1, MAX_RANGE_DAYS);
        let cst = FixedOffset::east_opt(8 * 3600).unwrap();
        let today = chrono::Utc::now().with_timezone(&cst).date_naive();
        let from_s = (today - chrono::Duration::days((days - 1) as i64))
            .format("%Y-%m-%d")
            .to_string();
        let to_s = today.format("%Y-%m-%d").to_string();

        // YYYY-MM-DD 字典序即时间序
        let mut total = DayTotals::default();
        for (k, t) in self.daily.read().iter_key(api_key_id) {
            if from_s.as_str() <= k.date.as_str() && k.date.as_str() <= to_s.as_str() {
                total.merge(t);
            }
        }
        ApiKeyRangeSummary {
            api_key_id,
            from_date: from_s,
            to_date: to_s,
            total_requests: total.requests,
            total_input_tokens: total.input_tokens,
            total_output_tokens: total.output_tokens,
            total_cache_read_tokens: total.cache_read_tokens,
            total_cost: total.cost,
            total_credits: total.credits,
            total_credits_saved: total.credits_saved,
        }
    }

    /// 按 CST（UTC+8）日期聚合所有请求，返回按日期降序的汇总列表
    ///
    /// 读日汇总而非明细缓冲：已结束的日期不会随新请求到来而减少。
    #[cfg(test)]
    pub fn get_daily_summaries(&self) -> Vec<DailySummary> {
        self.get_daily_summaries_filtered(UsageFilter::default())
    }

    /// 按 CST（UTC+8）日期聚合满足过滤条件（API Key / 账号）的请求，返回按日期降序的汇总列表
    pub fn get_daily_summaries_filtered(&self, filter: UsageFilter) -> Vec<DailySummary> {
        use std::collections::BTreeMap;
        let mut map: BTreeMap<String, DayTotals> = BTreeMap::new();
        for (k, t) in self.daily.read().iter() {
            if filter.matches_daily_key(k) {
                map.entry(k.date.clone()).or_default().merge(t);
            }
        }
        let mut result: Vec<DailySummary> = map
            .into_iter()
            .map(|(date, t)| DailySummary {
                date,
                total_requests: t.requests,
                total_cost: t.cost,
                total_credits: t.credits,
                total_credits_saved: t.credits_saved,
                total_input_tokens: t.input_tokens,
                total_output_tokens: t.output_tokens,
                total_cache_read_tokens: t.cache_read_tokens,
            })
            .collect();
        result.sort_by(|a, b| b.date.cmp(&a.date));
        result
    }

    /// 按模型聚合日汇总：range 为 CST 闭区间 [from, to]，None 表示不限日期；叠加 API Key / 账号过滤。
    /// 读日汇总而非明细缓冲，只含已完成请求，不受明细截断影响；按 credits 降序。
    pub fn get_model_summaries_filtered(
        &self,
        range: Option<(&str, &str)>,
        filter: UsageFilter,
    ) -> Vec<ModelUsage> {
        use std::collections::BTreeMap;
        let mut map: BTreeMap<String, DayTotals> = BTreeMap::new();
        for (k, t) in self.daily.read().iter() {
            if !filter.matches_daily_key(k) {
                continue;
            }
            if range.is_some_and(|(from, to)| k.date.as_str() < from || k.date.as_str() > to) {
                continue;
            }
            map.entry(k.model.clone()).or_default().merge(t);
        }
        let mut result: Vec<ModelUsage> = map
            .into_iter()
            .map(|(model, t)| ModelUsage {
                model,
                requests: t.requests,
                input_tokens: t.input_tokens as i64,
                output_tokens: t.output_tokens as i64,
                cost: t.cost,
                credits: t.credits,
                credits_saved: t.credits_saved,
            })
            .collect();
        result.sort_by(|a, b| {
            b.credits
                .total_cmp(&a.credits)
                .then_with(|| a.model.cmp(&b.model))
        });
        result
    }

    /// 分页查询指定 CST（UTC+8）日期的原始记录，硬限总量 2000 条
    ///（from == to == date 的薄包装，与区间版共用管线）
    #[cfg(test)]
    pub fn get_records_paged_by_date(
        &self,
        date: &str,
        page: usize,
        page_size: usize,
        credential_labels: &std::collections::HashMap<u64, String>,
    ) -> UsageRecordsPage {
        self.get_records_paged_by_date_filtered(
            date,
            page,
            page_size,
            credential_labels,
            UsageFilter::default(),
        )
    }

    /// 分页查询指定 CST（UTC+8）日期且满足过滤条件的原始记录，硬限总量 2000 条
    pub fn get_records_paged_by_date_filtered(
        &self,
        date: &str,
        page: usize,
        page_size: usize,
        credential_labels: &std::collections::HashMap<u64, String>,
        filter: UsageFilter,
    ) -> UsageRecordsPage {
        self.paginate_records_in_range(
            date,
            date,
            page,
            page_size,
            credential_labels,
            MAX_DAILY_TOTAL,
            filter,
        )
    }

    /// 分页查询 CST（UTC+8）闭区间 [from, to]（含两端）的原始记录，
    /// 按时间降序保留最新 10000 条后再分页
    #[cfg(test)]
    pub fn get_records_paged_by_date_range(
        &self,
        from: &str,
        to: &str,
        page: usize,
        page_size: usize,
        credential_labels: &std::collections::HashMap<u64, String>,
    ) -> UsageRecordsPage {
        self.get_records_paged_by_date_range_filtered(
            from,
            to,
            page,
            page_size,
            credential_labels,
            UsageFilter::default(),
        )
    }

    /// 分页查询 CST（UTC+8）闭区间 [from, to]（含两端）且满足过滤条件的原始记录，
    /// 按时间降序保留最新 10000 条后再分页
    pub fn get_records_paged_by_date_range_filtered(
        &self,
        from: &str,
        to: &str,
        page: usize,
        page_size: usize,
        credential_labels: &std::collections::HashMap<u64, String>,
        filter: UsageFilter,
    ) -> UsageRecordsPage {
        self.paginate_records_in_range(
            from,
            to,
            page,
            page_size,
            credential_labels,
            MAX_RANGE_TOTAL,
            filter,
        )
    }

    /// 单日/区间明细共用管线：按 API Key / 账号过滤 + CST 日期闭区间过滤（YYYY-MM-DD 字典序即时间序）
    /// → 降序排序 → 按上限截断 → 分页 → DTO 映射
    #[allow(clippy::too_many_arguments)]
    fn paginate_records_in_range(
        &self,
        from: &str,
        to: &str,
        page: usize,
        page_size: usize,
        credential_labels: &std::collections::HashMap<u64, String>,
        max_total: usize,
        filter: UsageFilter,
    ) -> UsageRecordsPage {
        let page_size = page_size.clamp(1, 500);
        let utc_range = super::aggregate::cst_date_range_to_utc(from, to);
        let cst = FixedOffset::east_opt(8 * 3600).unwrap();

        let matches_date = |created_at: chrono::DateTime<chrono::Utc>| -> bool {
            if let Some((start_utc, end_utc)) = utc_range {
                created_at >= start_utc && created_at < end_utc
            } else {
                let d = created_at
                    .with_timezone(&cst)
                    .format("%Y-%m-%d")
                    .to_string();
                from <= d.as_str() && d.as_str() <= to
            }
        };

        let (total, page, page_records): (usize, usize, Vec<UsageRecord>) = {
            let store = self.records.read();
            if store.is_monotonic() {
                // 单调有序快路径：逆序扫描天然按 created_at 降序，遇到早于 start_utc 立刻短路，
                // 且只克隆当前页的至多 page_size 条记录（避免 10 万级全表深拷贝与排序）。
                let mut matched_indices: Vec<usize> = Vec::new();
                let start_bound = utc_range.map(|(s, _)| s);
                for (idx, r) in store.iter_newest_first() {
                    if let Some(s) = start_bound
                        && r.created_at < s
                    {
                        break;
                    }
                    if !filter.matches_record(r) || !matches_date(r.created_at) {
                        continue;
                    }
                    matched_indices.push(idx);
                    if matched_indices.len() >= max_total {
                        break;
                    }
                }
                let total = matched_indices.len();
                if total == 0 {
                    (0, 1, Vec::new())
                } else {
                    let total_pages = total.div_ceil(page_size);
                    let p = page.max(1).min(total_pages);
                    let start = (p - 1) * page_size;
                    let page_recs = matched_indices
                        .into_iter()
                        .skip(start)
                        .take(page_size)
                        .filter_map(|idx| store.get(idx).cloned())
                        .collect();
                    (total, p, page_recs)
                }
            } else {
                // 非单调回退路径（如单测手工插入乱序时间戳）：仅收集 (idx, ts) 排序，仍只克隆当前页
                let mut matched: Vec<(usize, chrono::DateTime<chrono::Utc>)> = store
                    .iter_indexed()
                    .filter(|(_, r)| filter.matches_record(r) && matches_date(r.created_at))
                    .map(|(idx, r)| (idx, r.created_at))
                    .collect();
                matched.sort_unstable_by_key(|&(idx, ts)| (std::cmp::Reverse(ts), idx));
                matched.truncate(max_total);
                let total = matched.len();
                if total == 0 {
                    (0, 1, Vec::new())
                } else {
                    let total_pages = total.div_ceil(page_size);
                    let p = page.max(1).min(total_pages);
                    let start = (p - 1) * page_size;
                    let page_recs = matched
                        .into_iter()
                        .skip(start)
                        .take(page_size)
                        .filter_map(|(idx, _)| store.get(idx).cloned())
                        .collect();
                    (total, p, page_recs)
                }
            }
        };

        if total == 0 {
            return UsageRecordsPage {
                records: vec![],
                total: 0,
                page: 1,
                page_size,
                total_pages: 0,
            };
        }

        let total_pages = total.div_ceil(page_size);
        let items: Vec<UsageRecordItem> = page_records
            .into_iter()
            .map(|r| {
                let credential_label = r
                    .credential_id
                    .and_then(|cid| credential_labels.get(&cid).cloned());
                let credits_saved = r
                    .credits_used
                    .map(|cu| r.estimated_cost * get_k_ref(&r.model) - cu);
                UsageRecordItem {
                    model: r.model,
                    input_tokens: r.input_tokens,
                    output_tokens: r.output_tokens,
                    estimated_cost: r.estimated_cost,
                    credits_used: r.credits_used,
                    credits_saved,
                    cache_read_input_tokens: r.cache_read_input_tokens,
                    cache_creation_input_tokens: r.cache_creation_input_tokens,
                    created_at: r.created_at,
                    credential_id: r.credential_id,
                    credential_label,
                    client_ip: r.client_ip,
                    effort: r.effort,
                    first_token_ms: r.first_token_ms,
                    duration_ms: r.duration_ms,
                    thinking_token_count: r.thinking_token_count,
                    is_stream: r.is_stream,
                    user_agent: r.user_agent,
                    outcome: r.outcome,
                    error_message: r.error_message,
                    protocol: r.protocol,
                }
            })
            .collect();

        UsageRecordsPage {
            records: items,
            total,
            page,
            page_size,
            total_pages,
        }
    }

    /// 单账号用量详情统计（`days` 语义与 `get_range_summary_for_credential` 一致：
    /// 非零钳制到 1..=366，0 表示全部留存日期；「今日」取当前 UTC 转换的 CST 日期）。
    pub fn get_usage_stats_for_credential(
        &self,
        credential_id: u64,
        days: u32,
    ) -> CredentialUsageStats {
        self.get_usage_stats_for_credential_at(credential_id, days, chrono::Utc::now())
    }

    /// 同上，基准时间可注入（测试固定 `now`，避免 CST 午夜边界抖动）。
    pub fn get_usage_stats_for_credential_at(
        &self,
        credential_id: u64,
        days: u32,
        now: chrono::DateTime<chrono::Utc>,
    ) -> CredentialUsageStats {
        const MAX_RANGE_DAYS: u32 = 366;
        let cst = FixedOffset::east_opt(8 * 3600).unwrap();
        let today = now.with_timezone(&cst).date_naive();
        let today_s = today.format("%Y-%m-%d").to_string();
        let (period_days, from_s) = if days == 0 {
            (0u32, today_s.clone())
        } else {
            let clamped = days.clamp(1, MAX_RANGE_DAYS);
            let from = today - chrono::Duration::days((clamped - 1) as i64);
            (clamped, from.format("%Y-%m-%d").to_string())
        };
        let to_s = today_s.clone();

        // 按 CST 日期合并该账号区间内全部日汇总行
        let mut by_date: std::collections::BTreeMap<String, DayTotals> =
            std::collections::BTreeMap::new();
        let mut by_model: std::collections::BTreeMap<String, DayTotals> =
            std::collections::BTreeMap::new();
        let mut by_key: std::collections::BTreeMap<u32, DayTotals> =
            std::collections::BTreeMap::new();
        let mut total = DayTotals::default();
        let mut today_totals = DayTotals::default();
        let mut earliest_date: Option<String> = None;
        {
            let daily = self.daily.read();
            for (k, t) in daily.iter() {
                if k.credential_id != Some(credential_id) {
                    continue;
                }
                let all_range = days == 0;
                let in_range = all_range
                    || (from_s.as_str() <= k.date.as_str() && k.date.as_str() <= to_s.as_str());
                if !in_range {
                    continue;
                }
                total.merge(t);
                by_date.entry(k.date.clone()).or_default().merge(t);
                by_model.entry(k.model.clone()).or_default().merge(t);
                by_key.entry(k.api_key_id).or_default().merge(t);
                if k.date == to_s {
                    today_totals.merge(t);
                }
                if earliest_date.as_ref().is_none_or(|d| k.date < *d) {
                    earliest_date = Some(k.date.clone());
                }
            }
        }

        // 全部区间：fromDate 取日汇总最早日期（无记录为今日）；否则保持计算出的起点
        let from_s = if days == 0 {
            earliest_date.unwrap_or(today_s.clone())
        } else {
            from_s
        };

        let active_days = by_date.len() as u64;
        let total_tokens = total.input_tokens + total.output_tokens;
        let cache_hit_rate = if total.input_tokens > 0 {
            total.cache_read_tokens as f64 / total.input_tokens as f64 * 100.0
        } else {
            0.0
        };

        let history: Vec<CredentialUsageDayStat> = by_date
            .iter()
            .filter(|(_, t)| t.requests > 0)
            .map(|(date, t)| CredentialUsageDayStat {
                date: date.clone(),
                requests: t.requests,
                input_tokens: t.input_tokens,
                output_tokens: t.output_tokens,
                cache_read_tokens: t.cache_read_tokens,
                cost: t.cost,
                credits: t.credits,
                credits_saved: t.credits_saved,
            })
            .collect();

        let to_highlight = |date: &str, t: &DayTotals| CredentialUsageHighlightDay {
            date: date.to_string(),
            requests: t.requests,
            cost: t.cost,
            credits: t.credits,
        };

        // 最高费用日：费用高者胜；并列取请求数多者；仍并列取更早日期（BTreeMap 已按日期升序）
        let mut highest_cost_day: Option<CredentialUsageHighlightDay> = None;
        let mut highest_request_day: Option<CredentialUsageHighlightDay> = None;
        for (date, t) in &by_date {
            if t.requests == 0 {
                continue;
            }
            let better_cost = match &highest_cost_day {
                None => true,
                Some(h) => t.cost > h.cost || (t.cost == h.cost && t.requests > h.requests),
            };
            if better_cost {
                highest_cost_day = Some(to_highlight(date, t));
            }
            let better_req = match &highest_request_day {
                None => true,
                Some(h) => t.requests > h.requests || (t.requests == h.requests && t.cost > h.cost),
            };
            if better_req {
                highest_request_day = Some(to_highlight(date, t));
            }
        }

        let mut models: Vec<CredentialUsageModelStat> = by_model
            .into_iter()
            .map(|(model, t)| CredentialUsageModelStat {
                model,
                requests: t.requests,
                input_tokens: t.input_tokens,
                output_tokens: t.output_tokens,
                cache_read_tokens: t.cache_read_tokens,
                cost: t.cost,
                credits: t.credits,
                credits_saved: t.credits_saved,
            })
            .collect();
        models.sort_by(|a, b| {
            b.credits
                .total_cmp(&a.credits)
                .then_with(|| a.model.cmp(&b.model))
        });

        let mut by_api_key: Vec<CredentialUsageKeyStat> = by_key
            .into_iter()
            .map(|(api_key_id, t)| CredentialUsageKeyStat {
                api_key_id,
                api_key_name: None,
                api_key_masked: None,
                requests: t.requests,
                input_tokens: t.input_tokens,
                output_tokens: t.output_tokens,
                cost: t.cost,
                credits: t.credits,
            })
            .collect();
        by_api_key.sort_by(|a, b| {
            b.requests
                .cmp(&a.requests)
                .then_with(|| a.api_key_id.cmp(&b.api_key_id))
        });

        let quality = self.quality_stats_for_credential(
            credential_id,
            &from_s,
            &to_s,
            &cst,
            total.output_tokens,
        );

        CredentialUsageStats {
            credential_id,
            period_days,
            from_date: from_s,
            to_date: to_s.clone(),
            active_days,
            total_requests: total.requests,
            total_input_tokens: total.input_tokens,
            total_output_tokens: total.output_tokens,
            total_cache_read_tokens: total.cache_read_tokens,
            total_cost: total.cost,
            total_credits: total.credits,
            total_credits_saved: total.credits_saved,
            cache_hit_rate,
            avg_daily_requests: if active_days > 0 {
                total.requests as f64 / active_days as f64
            } else {
                0.0
            },
            avg_daily_tokens: if active_days > 0 {
                total_tokens as f64 / active_days as f64
            } else {
                0.0
            },
            avg_daily_cost: if active_days > 0 {
                total.cost / active_days as f64
            } else {
                0.0
            },
            today: CredentialUsageTodayStat {
                date: today_s,
                requests: today_totals.requests,
                input_tokens: today_totals.input_tokens,
                output_tokens: today_totals.output_tokens,
                cost: today_totals.cost,
                credits: today_totals.credits,
            },
            highest_cost_day,
            highest_request_day,
            history,
            models,
            by_api_key,
            quality,
        }
    }

    /// 基于留存明细计算单账号质量指标（只读索引迭代器，不克隆记录）
    fn quality_stats_for_credential(
        &self,
        credential_id: u64,
        from_s: &str,
        to_s: &str,
        cst: &FixedOffset,
        total_output_tokens: u64,
    ) -> UsageQualityStats {
        let mut stats = UsageQualityStats::default();
        let mut durations: Vec<u64> = Vec::new();
        let mut duration_sum: f64 = 0.0;
        let mut first_token_sum: f64 = 0.0;
        let mut first_token_samples: u64 = 0;
        let mut completed: u64 = 0;
        let mut failed: u64 = 0;
        let mut aborted: u64 = 0;
        let mut stream: u64 = 0;
        let mut thinking: u64 = 0;

        {
            let store = self.records.read();
            for r in store.iter_by_credential(credential_id) {
                let date = r
                    .created_at
                    .with_timezone(cst)
                    .format("%Y-%m-%d")
                    .to_string();
                if date.as_str() < from_s || date.as_str() > to_s {
                    continue;
                }
                match r.outcome.as_deref() {
                    Some(super::outcome::OUTCOME_FAILED) => {
                        failed += 1;
                        continue;
                    }
                    Some(super::outcome::OUTCOME_CLIENT_ABORTED) => {
                        aborted += 1;
                        continue;
                    }
                    Some(_) => continue,
                    None => completed += 1,
                }
                if let Some(d) = r.duration_ms.filter(|d| *d > 0) {
                    durations.push(d);
                    duration_sum += d as f64;
                }
                if let Some(ft) = r.first_token_ms.filter(|ft| *ft > 0) {
                    first_token_samples += 1;
                    first_token_sum += ft as f64;
                }
                if r.is_stream == Some(true) {
                    stream += 1;
                }
                thinking += r.thinking_token_count.unwrap_or(0).max(0) as u64;
            }
        }

        let duration_samples = durations.len() as u64;
        let avg_duration_ms = if duration_samples > 0 {
            duration_sum / duration_samples as f64
        } else {
            0.0
        };
        let p95_duration_ms = if duration_samples > 0 {
            durations.sort_unstable();
            let idx = ((duration_samples as f64) * 0.95).ceil() as usize;
            let idx = idx.saturating_sub(1).min(durations.len() - 1);
            durations[idx] as f64
        } else {
            0.0
        };
        let attempts = completed + failed + aborted;
        let avg_first_token_ms = if first_token_samples > 0 {
            first_token_sum / first_token_samples as f64
        } else {
            0.0
        };
        stats.completed_requests = completed;
        stats.failed_requests = failed;
        stats.client_aborted_requests = aborted;
        stats.error_rate = if attempts > 0 {
            failed as f64 / attempts as f64 * 100.0
        } else {
            0.0
        };
        stats.avg_duration_ms = avg_duration_ms;
        stats.avg_first_token_ms = avg_first_token_ms;
        stats.p95_duration_ms = p95_duration_ms;
        stats.duration_samples = duration_samples;
        stats.first_token_samples = first_token_samples;
        stats.stream_requests = stream;
        stats.stream_rate = if completed > 0 {
            stream as f64 / completed as f64 * 100.0
        } else {
            0.0
        };
        stats.thinking_tokens = thinking;
        stats.thinking_token_rate = if total_output_tokens > 0 {
            thinking as f64 / total_output_tokens as f64 * 100.0
        } else {
            0.0
        };
        stats
    }
}
