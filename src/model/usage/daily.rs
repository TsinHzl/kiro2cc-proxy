//! 用量日报：按日期（CST）汇总的单日/单账号用量结构与日报查询。
use chrono::FixedOffset;
use serde::Serialize;

use super::aggregate::{DailyKey, DayTotals, canonical_model_name, cst_date_of, is_kiro_daily_key};
use super::pagination::{UsageRecordItem, UsageRecordsPage};
use super::{ModelUsage, UsageRecord, UsageTracker, get_k_ref};

/// 单日明细查询的截断上限（既有行为，保持不变）
const MAX_DAILY_TOTAL: usize = 2000;
/// 区间明细查询的截断上限：降序保留最新 10000 条（OpenSpec T6 用户裁决值；
/// 独立于单 Key 明细存量上限 MAX_RECORDS_PER_KEY）
const MAX_RANGE_TOTAL: usize = 10_000;

/// 用量来源：Kiro 与 Codex 的账号 ID 空间互相独立，凭 `codex` 字段是否存在区分
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageSource {
    Kiro,
    Codex,
}

/// 使用日志查询过滤条件（按 API Key / 账号 / 来源 / 模型过滤；None 表示不过滤该维度）
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct UsageFilter {
    pub api_key_id: Option<u32>,
    pub credential_id: Option<u64>,
    pub codex: Option<super::CodexIdentity>,
    /// 来源过滤：None 表示 Kiro 与 Codex 全部；Codex 记录不会有 `credential_id`
    pub source: Option<UsageSource>,
    /// 归一化后的模型名（与 canonical_model_name 同口径）；None 表示不按模型过滤
    pub model: Option<String>,
    pub ip: Option<std::net::IpAddr>,
}

fn record_ip(r: &UsageRecord) -> Option<std::net::IpAddr> {
    let raw = r.client_ip.as_deref()?.trim();
    raw.parse().ok().or_else(|| {
        raw.parse::<std::net::SocketAddr>()
            .ok()
            .map(|addr| addr.ip())
    })
}

impl UsageFilter {
    fn matches_source(&self, is_codex: bool) -> bool {
        self.source.is_none_or(|source| match source {
            UsageSource::Kiro => !is_codex,
            UsageSource::Codex => is_codex,
        })
    }

    fn matches_daily_key_without_model(&self, k: &DailyKey) -> bool {
        self.api_key_id.is_none_or(|id| k.api_key_id == id)
            && self.codex.is_none_or(|id| k.codex == Some(id))
            && self
                .credential_id
                .is_none_or(|cid| k.credential_id == Some(cid))
            && self.matches_source(k.codex.is_some())
    }

    fn matches_record_without_model(&self, r: &UsageRecord) -> bool {
        self.api_key_id.is_none_or(|id| r.api_key_id == id)
            && self
                .codex
                .is_none_or(|id| r.codex.map(|c| c.account) == Some(id))
            && self
                .credential_id
                .is_none_or(|cid| r.credential_id == Some(cid))
            && self.matches_source(r.codex.is_some())
            && self.ip.is_none_or(|ip| record_ip(r) == Some(ip))
    }

    /// 模型维度过滤：原始名直接等于筛选值时短路，否则按归一化结果比较
    pub(crate) fn matches_model(&self, model: &str) -> bool {
        self.model
            .as_deref()
            .is_none_or(|want| model == want || canonical_model_name(model) == want)
    }

    pub(crate) fn matches_daily_key(&self, k: &DailyKey) -> bool {
        self.matches_daily_key_without_model(k) && self.matches_model(&k.model)
    }

    pub(crate) fn matches_record(&self, r: &UsageRecord) -> bool {
        self.matches_record_without_model(r) && self.matches_model(&r.model)
    }
}

/// `model` 筛选值的准入规则（admin 解析与模型选项列表共用）
pub(crate) fn is_valid_model_filter(model: &str) -> bool {
    model.len() <= 200 && !model.chars().any(char::is_control)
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
    #[cfg(test)]
    pub fn get_summary_for_credential(&self, credential_id: u64) -> CredentialUsageSummary {
        self.get_summary_for_credential_filtered(credential_id, &UsageFilter::default())
    }

    /// 按账号聚合全部留存统计，可按模型过滤（`filter.model`）
    pub fn get_summary_for_credential_filtered(
        &self,
        credential_id: u64,
        filter: &UsageFilter,
    ) -> CredentialUsageSummary {
        let t = self.sum_credential(credential_id, |k| filter.matches_model(&k.model));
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
    #[cfg(test)]
    pub fn get_today_summary_for_credential(&self, credential_id: u64) -> CredentialDaySummary {
        self.get_today_summary_for_credential_filtered(credential_id, &UsageFilter::default())
    }

    /// 按 CST 今日聚合指定账号用量，可按模型过滤（`filter.model`）
    pub fn get_today_summary_for_credential_filtered(
        &self,
        credential_id: u64,
        filter: &UsageFilter,
    ) -> CredentialDaySummary {
        let today = cst_date_of(&chrono::Utc::now());
        let t = self.sum_credential(credential_id, |k| {
            k.date == today && filter.matches_model(&k.model)
        });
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

    pub(crate) fn get_usage_ips(&self, from: &str, to: &str, filter: &UsageFilter) -> Vec<String> {
        let Some((start, end)) = super::aggregate::cst_date_range_to_utc(from, to) else {
            return Vec::new();
        };
        let ips = self
            .records
            .read()
            .iter()
            .filter(|r| start <= r.created_at && r.created_at < end && filter.matches_record(r))
            .filter_map(record_ip)
            .collect::<std::collections::BTreeSet<_>>();
        ips.into_iter().map(|ip| ip.to_string()).collect()
    }

    /// 指定时间范围与 API Key / 账号筛选下出现过的模型（归一化去重，按字典序）；
    /// 忽略 `filter.model` 自身，供模型下拉选项使用。
    pub fn get_usage_models(
        &self,
        range: Option<(&str, &str)>,
        filter: &UsageFilter,
    ) -> Vec<String> {
        use std::collections::{BTreeSet, HashSet};
        let mut models = BTreeSet::new();
        // 日汇总：读锁止于块尾，不与 records 锁嵌套（全仓锁序保持 records → daily）
        if filter.ip.is_none() {
            let daily = self.daily.read();
            let mut seen: HashSet<&str> = HashSet::new();
            for (k, _) in daily.iter() {
                if !filter.matches_daily_key_without_model(k) {
                    continue;
                }
                if range.is_some_and(|(from, to)| k.date.as_str() < from || k.date.as_str() > to) {
                    continue;
                }
                Self::insert_canonical(&mut models, &mut seen, &k.model);
            }
        }
        let utc_range =
            range.and_then(|(from, to)| super::aggregate::cst_date_range_to_utc(from, to));
        // 明细：单独取锁；下拉选项不要求两源同一快照
        let records = self.records.read();
        let mut seen: HashSet<&str> = HashSet::new();
        for r in records.iter() {
            if !filter.matches_record_without_model(r) {
                continue;
            }
            match (utc_range, range) {
                (Some((start, end)), _) => {
                    if r.created_at < start || r.created_at >= end {
                        continue;
                    }
                }
                (None, Some((from, to))) => {
                    let date = cst_date_of(&r.created_at);
                    if date.as_str() < from || date.as_str() > to {
                        continue;
                    }
                }
                (None, None) => {}
            }
            Self::insert_canonical(&mut models, &mut seen, &r.model);
        }
        models.into_iter().collect()
    }

    /// 归一化并入集：同一原始模型名只归一化一次；调用方按准入规则过滤
    fn insert_canonical<'a>(
        models: &mut std::collections::BTreeSet<String>,
        seen: &mut std::collections::HashSet<&'a str>,
        raw: &'a str,
    ) {
        if seen.insert(raw) {
            let name = canonical_model_name(raw);
            if is_valid_model_filter(&name) {
                models.insert(name);
            }
        }
    }

    /// 按 CST（UTC+8）日期聚合所有请求，返回按日期降序的汇总列表
    ///
    /// 读日汇总而非明细缓冲：已结束的日期不会随新请求到来而减少。
    #[cfg(test)]
    pub fn get_daily_summaries(&self) -> Vec<DailySummary> {
        self.get_daily_summaries_filtered(UsageFilter::default())
    }

    /// 日汇总没有 IP 维度；仅在选中 IP 时用留存的已完成明细临时聚合。
    fn visit_usage_totals(
        &self,
        filter: &UsageFilter,
        range: Option<(&str, &str)>,
        mut visit: impl FnMut(&DailyKey, &DayTotals),
    ) {
        if filter.ip.is_none() {
            for (k, t) in self.daily.read().iter() {
                if filter.matches_daily_key(k) {
                    visit(k, t);
                }
            }
            return;
        }
        let bounds = range.and_then(|(from, to)| super::aggregate::cst_date_range_to_utc(from, to));
        let mut daily = super::DailyStore::default();
        for r in self.records.read().iter() {
            if bounds.is_some_and(|(start, end)| r.created_at < start || r.created_at >= end) {
                continue;
            }
            if r.is_completed() && filter.matches_record(r) {
                daily.add(r);
            }
        }
        for (k, t) in daily.iter() {
            visit(k, t);
        }
    }

    /// 按 CST（UTC+8）日期聚合满足过滤条件（API Key / 账号 / 模型）的请求，返回按日期降序的汇总列表
    pub fn get_daily_summaries_filtered(&self, filter: UsageFilter) -> Vec<DailySummary> {
        use std::collections::BTreeMap;
        let mut map: BTreeMap<String, DayTotals> = BTreeMap::new();
        self.visit_usage_totals(&filter, None, |k, t| {
            map.entry(k.date.clone()).or_default().merge(t);
        });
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

    /// 按模型聚合日汇总：range 为 CST 闭区间 [from, to]，None 表示不限日期；叠加 API Key / 账号 / 模型过滤。
    /// 仅含已完成请求，按 Kiro credits 降序（无 Kiro 用量视为 0 排最后）；筛选 IP 时限于留存明细。
    pub fn get_model_summaries_filtered(
        &self,
        range: Option<(&str, &str)>,
        filter: UsageFilter,
    ) -> Vec<ModelUsage> {
        use std::collections::BTreeMap;
        let mut map: BTreeMap<String, DayTotals> = BTreeMap::new();
        let mut kiro_map: BTreeMap<String, DayTotals> = BTreeMap::new();
        self.visit_usage_totals(&filter, range, |k, t| {
            if range.is_some_and(|(from, to)| k.date.as_str() < from || k.date.as_str() > to) {
                return;
            }
            let model = canonical_model_name(&k.model);
            map.entry(model.clone()).or_default().merge(t);
            if is_kiro_daily_key(k) {
                kiro_map.entry(model).or_default().merge(t);
            }
        });
        let mut result: Vec<ModelUsage> = map
            .into_iter()
            .map(|(model, t)| {
                let kiro_credits = kiro_map.get(&model).map(|k| k.credits);
                ModelUsage {
                    model,
                    requests: t.requests,
                    input_tokens: t.input_tokens as i64,
                    output_tokens: t.output_tokens as i64,
                    cost: t.cost,
                    credits: t.credits,
                    kiro_credits,
                    credits_saved: t.credits_saved,
                }
            })
            .collect();
        result.sort_by(|a, b| {
            b.kiro_credits
                .unwrap_or(0.0)
                .total_cmp(&a.kiro_credits.unwrap_or(0.0))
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

    /// 单日/区间明细共用管线：按 API Key / 账号 / 模型过滤 + CST 日期闭区间过滤（YYYY-MM-DD 字典序即时间序）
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
                    if !matches_date(r.created_at) || !filter.matches_record(r) {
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
                    .filter(|(_, r)| matches_date(r.created_at) && filter.matches_record(r))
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
                let is_codex = r.codex.is_some();
                UsageRecordItem {
                    api_key_id: r.api_key_id,
                    api_key_name: None,
                    api_key_masked: None,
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
                    credential_label: r.codex_account_label.or(credential_label),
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
                    pricing: None,
                    is_codex,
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
}
