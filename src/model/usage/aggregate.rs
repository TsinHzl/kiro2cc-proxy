//! 按日聚合的用量汇总存储。
//!
//! 明细缓冲（`UsageTracker::records`）受 `MAX_RECORDS_PER_KEY` 裁剪，只适合做「使用日志」
//! 分页展示；日报、账号区间汇总、Key 累计费用/credits 等统计必须读这里的聚合，
//! 否则高流量 Key 的历史日期会随新请求到来被逐条挤掉（数字倒退直至为 0）。
//!
//! 聚合粒度为 `(api_key_id, CST 日期, credential_id, 模型)`：每天每个 Key 每个账号
//! 每个模型最多一行，行数通常与请求量无关（只随天数、账号数、模型数增长），不做裁剪：
//! 配额检查与累计统计都依赖完整历史，裁剪会让已用量回落。
//! 持久化到与 `api_key_usage.json` 同目录的 `api_key_daily_usage.json`。

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Duration as ChronoDuration, FixedOffset, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

use super::{UsageRecord, get_k_ref};

/// 聚合键。字段顺序即 `Ord` 顺序：按 `api_key_id` 优先，使单 Key 查询可走 `range`
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DailyKey {
    pub api_key_id: u32,
    /// CST（UTC+8）日期，`YYYY-MM-DD`（字典序即时间序）
    pub date: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex: Option<super::CodexIdentity>,
    pub model: String,
}

/// Billing totals in billionths. Persist the exact bucket sums as well as the
/// legacy decimal fields, so quota checks have the same value after a restart.
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize)]
struct QuotaTotals {
    cost: i128,
    credits: i128,
}

impl QuotaTotals {
    const SCALE: f64 = 1_000_000_000.0;

    fn from_amounts(cost: f64, credits: f64) -> Self {
        Self {
            cost: (cost * Self::SCALE).round() as i128,
            credits: (credits * Self::SCALE).round() as i128,
        }
    }

    fn add(&mut self, other: Self) {
        self.cost = self.cost.saturating_add(other.cost);
        self.credits = self.credits.saturating_add(other.credits);
    }
}

/// 聚合值。token 数按 `max(0)` 钳制后累加，与此前日报口径一致
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DayTotals {
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub reasoning_tokens: u64,
    pub cost: f64,
    /// 真实 credits 优先，缺失按 `estimated_cost * k_ref` 回退
    pub credits: f64,
    /// 节省的 credits（仅含有 `credits_used` 的记录）
    pub credits_saved: f64,
    #[serde(skip)]
    quota_nanos: QuotaTotals,
}

impl DayTotals {
    fn add_quota(&mut self, delta: QuotaTotals) {
        self.quota_nanos.add(delta);
        self.cost = self.quota_nanos.cost as f64 / QuotaTotals::SCALE;
        self.credits = self.quota_nanos.credits as f64 / QuotaTotals::SCALE;
    }

    fn add_record(&mut self, r: &UsageRecord) -> QuotaTotals {
        let k_ref = get_k_ref(&r.model);
        self.requests += 1;
        if r.codex.is_some() {
            self.reasoning_tokens = self
                .reasoning_tokens
                .saturating_add(r.thinking_token_count.unwrap_or(0).max(0) as u64);
        }
        self.input_tokens = self
            .input_tokens
            .saturating_add(r.input_tokens.max(0) as u64);
        self.output_tokens = self
            .output_tokens
            .saturating_add(r.output_tokens.max(0) as u64);
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(r.cache_read_input_tokens.unwrap_or(0).max(0) as u64);
        let delta = QuotaTotals::from_amounts(
            r.estimated_cost,
            r.credits_used.unwrap_or(r.estimated_cost * k_ref),
        );
        self.add_quota(delta);
        if let Some(cu) = r.credits_used {
            self.credits_saved += r.estimated_cost * k_ref - cu;
        }
        delta
    }

    pub fn merge(&mut self, other: &DayTotals) {
        self.requests += other.requests;
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(other.reasoning_tokens);
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(other.cache_read_tokens);
        self.add_quota(other.quota_nanos);
        self.credits_saved += other.credits_saved;
    }
}

/// 落盘行：键与值平铺，避免 JSON 对象不支持结构体作键
#[derive(Debug, Serialize, Deserialize)]
struct DailyEntry {
    #[serde(default, rename = "quotaNanos")]
    quota_nanos: Option<QuotaTotals>,
    #[serde(flatten)]
    key: DailyKey,
    #[serde(flatten)]
    totals: DayTotals,
}

/// `DailyEntry` 的借用版本，仅用于序列化
#[derive(Serialize)]
struct DailyEntryRef<'a> {
    #[serde(rename = "quotaNanos")]
    quota_nanos: QuotaTotals,
    #[serde(flatten)]
    key: &'a DailyKey,
    #[serde(flatten)]
    totals: &'a DayTotals,
}

/// 记录所属的 CST（UTC+8）日期
pub(crate) fn cst_date_of(t: &DateTime<Utc>) -> String {
    let cst = FixedOffset::east_opt(8 * 3600).unwrap();
    t.with_timezone(&cst).format("%Y-%m-%d").to_string()
}

/// 用量统计的模型名归一：与请求路由 `map_model` 同一口径，把客户端别名
/// （`claude-haiku-4-5` / `claude-haiku-4.5`、`claude-sonnet-4-5-20250929` / `claude-sonnet-4.5`、
/// `claude-opus-4-6` / `claude-opus-4.6` 等）合并到同一上游 Kiro 模型 ID，
/// 使同一模型在模型分布 / 按模型分组中只展示一行。未命中内置映射的模型保持原名。
///
/// Codex 模型名（`gpt-6.3-astra` 等）不属于 Kiro 路由：`map_model` 会把任何含 `astra` 的名字
/// 兜底成 `gpt-6.2-astra`，所以精确命中 Codex 模型表时直接保持原名。
pub(crate) fn canonical_model_name(model: &str) -> String {
    if crate::codex::models::is_codex_model(model) {
        return model.trim().to_string();
    }
    crate::anthropic::converter::map_model(model).unwrap_or_else(|| model.to_string())
}

/// 日汇总行是否属于 Kiro：codex 字段缺失时（342a1bc7 之前的旧日汇总），
/// 2026-12-19 当天 credential_id 也为空且模型属于 Codex 模型表的行是旧 Codex 记录，不计入 Kiro。
pub(crate) fn is_kiro_daily_key(k: &DailyKey) -> bool {
    k.codex.is_none()
        && !(k.credential_id.is_none()
            && k.date == "2026-12-19"
            && crate::codex::models::is_codex_model(&k.model))
}

/// 将 CST（UTC+8）闭区间日期 `[from, to]`（`YYYY-MM-DD`）转为精确的 UTC 闭开区间 `[start, end)`，
/// 用于过滤阶段零堆分配整型时间戳比较（比逐条 `format("%Y-%m-%d")` 快 ~50x–100x）。
pub(crate) fn cst_date_range_to_utc(
    from: &str,
    to: &str,
) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let from_d = NaiveDate::parse_from_str(from, "%Y-%m-%d").ok()?;
    let to_d = NaiveDate::parse_from_str(to, "%Y-%m-%d").ok()?;
    let offset = ChronoDuration::hours(8);
    let start = from_d
        .and_hms_opt(0, 0, 0)?
        .and_utc()
        .checked_sub_signed(offset)?;
    let end = to_d
        .succ_opt()?
        .and_hms_opt(0, 0, 0)?
        .and_utc()
        .checked_sub_signed(offset)?;
    Some((start, end))
}

#[derive(Debug, Default)]
pub(crate) struct DailyStore {
    map: BTreeMap<DailyKey, DayTotals>,
    /// 按 `api_key_id` 维护的实时累计 `(cost, credits)` 缓存，使鉴权热路径额度检查降至 O(1)
    key_totals: HashMap<u32, QuotaTotals>,
}

impl DailyStore {
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// 累加一条记录
    pub fn add(&mut self, r: &UsageRecord) {
        let key = DailyKey {
            api_key_id: r.api_key_id,
            date: cst_date_of(&r.created_at),
            credential_id: r.credential_id,
            codex: r.codex.map(|c| c.account),
            model: r.model.clone(),
        };
        let delta = self.map.entry(key).or_default().add_record(r);
        self.key_totals.entry(r.api_key_id).or_default().add(delta);
    }

    /// O(1) 获取指定 API Key 的累计估算费用
    #[inline]
    pub fn total_cost_of(&self, api_key_id: u32) -> f64 {
        self.key_totals
            .get(&api_key_id)
            .map_or(0.0, |t| t.cost as f64 / QuotaTotals::SCALE)
    }

    /// O(1) 获取指定 API Key 的累计真实 credits 消耗
    #[inline]
    pub fn total_credits_of(&self, api_key_id: u32) -> f64 {
        self.key_totals
            .get(&api_key_id)
            .map_or(0.0, |t| t.credits as f64 / QuotaTotals::SCALE)
    }

    /// 由现存明细重建（升级后首次启动的回填；已被裁剪的历史无法恢复）
    pub fn from_records(records: &[UsageRecord]) -> Self {
        let mut store = Self::default();
        for r in records {
            // 失败 / 客户端取消只存明细，不计入汇总（与 record() 路径同口径）
            if r.is_completed() {
                store.add(r);
            }
        }
        store
    }

    pub fn iter(&self) -> impl Iterator<Item = (&DailyKey, &DayTotals)> {
        self.map.iter()
    }

    /// 按 (API Key, 日期) 定位各 Key 当天的聚合行，不扫描其他日期的历史。
    pub(super) fn iter_day(&self, day: &str) -> impl Iterator<Item = (&DailyKey, &DayTotals)> {
        self.key_totals.keys().flat_map(move |&api_key_id| {
            let start = DailyKey {
                api_key_id,
                date: day.to_owned(),
                credential_id: None,
                codex: None,
                model: String::new(),
            };
            self.map
                .range(start..)
                .take_while(move |(k, _)| k.api_key_id == api_key_id && k.date == day)
        })
    }

    /// 单个 API Key 的全部聚合行
    pub fn iter_key(&self, api_key_id: u32) -> impl Iterator<Item = (&DailyKey, &DayTotals)> {
        let start = DailyKey {
            api_key_id,
            date: String::new(),
            credential_id: None,
            codex: None,
            model: String::new(),
        };
        self.map
            .range(start..)
            .take_while(move |(k, _)| k.api_key_id == api_key_id)
    }

    /// 聚合中出现过的最大 API Key ID
    pub fn max_api_key_id(&self) -> u32 {
        self.map.keys().next_back().map_or(0, |k| k.api_key_id)
    }

    pub fn key_ids(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.map.keys().map(|k| k.api_key_id).collect();
        ids.dedup();
        ids
    }

    pub fn remove_key(&mut self, api_key_id: u32) {
        self.map.retain(|k, _| k.api_key_id != api_key_id);
        self.key_totals.remove(&api_key_id);
    }

    pub fn to_json(&self) -> serde_json::Result<String> {
        // 借用视图序列化，刷盘路径上不克隆键值；与 DailyEntry 的平铺格式一致
        let entries: Vec<DailyEntryRef<'_>> = self
            .map
            .iter()
            .map(|(k, v)| DailyEntryRef {
                key: k,
                totals: v,
                quota_nanos: v.quota_nanos,
            })
            .collect();
        serde_json::to_string(&entries)
    }

    pub fn from_json(content: &str) -> serde_json::Result<Self> {
        let entries: Vec<DailyEntry> = serde_json::from_str(content)?;
        let mut map: BTreeMap<DailyKey, DayTotals> = BTreeMap::new();
        let mut key_totals: HashMap<u32, QuotaTotals> = HashMap::new();
        for mut e in entries {
            e.totals.quota_nanos = e
                .quota_nanos
                .unwrap_or_else(|| QuotaTotals::from_amounts(e.totals.cost, e.totals.credits));
            key_totals
                .entry(e.key.api_key_id)
                .or_default()
                .add(e.totals.quota_nanos);
            // 重复键（手工编辑所致）合并而非覆盖
            map.entry(e.key).or_default().merge(&e.totals);
        }
        Ok(Self { map, key_totals })
    }
}
