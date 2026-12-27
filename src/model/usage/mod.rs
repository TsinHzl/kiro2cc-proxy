// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! API Key 用量追踪模块
//!
//! 记录每个 API Key 的请求用量（input/output tokens），并根据模型定价估算费用。
//! 数据持久化到两份文件：
//! - `api_key_usage.json`：请求明细，每个 Key / 账号最多保留 `MAX_RECORDS_PER_KEY` 条，
//!   仅用于「使用日志」分页展示；
//! - `api_key_daily_usage.json`：按 `(Key, CST 日期, 账号, 模型)` 聚合的日汇总，不裁剪，
//!   日报、账号汇总、Key 累计费用/credits 等所有统计都读这份（见 `aggregate.rs`）。
//!
//! 性能与可靠性重构：
//! - `UsageRecordStore` 采用槽位表 + per-key/per-credential 索引队列 + 惰性压缩，
//!   将 `push_record` 裁剪从 O(N) 全表扫描/搬移降至摊还 O(1)（10 万条写入提速 >1000x）；
//! - 分页查询在单调有序快路径下逆序直取当前页，避免全表克隆与排序；
//! - 后台写手将全部 JSON 序列化与 `atomic_write` 移入 `spawn_blocking`，
//!   不阻塞 Tokio worker 且杜绝裸写截断损坏；
//! - 定时保存与显式 `flush()` 共用单个写手，停机时等待写盘确认。

use crate::common::fs::{StoreWriter, atomic_write};
use chrono::{DateTime, Utc};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize, Serializer};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use aggregate::{DailyStore, DayTotals};

/// 账号编号在删除并重启后可能复用，创建时间用于区分不同实例。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexIdentity {
    pub id: u64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct CodexRequest {
    pub account: CodexIdentity,
    pub retried: bool,
}

/// 单条用量记录
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageRecord {
    /// API Key ID（0 = 主密钥）
    pub api_key_id: u32,
    /// 账号 ID（None 表示旧数据或未知）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential_id: Option<u64>,
    /// 管理端展示的 Codex 账号快照，不参与 Kiro 凭据索引。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_account_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex: Option<CodexRequest>,
    /// 模型名称
    pub model: String,
    /// 输入 tokens
    pub input_tokens: i32,
    /// 输出 tokens
    pub output_tokens: i32,
    /// 估算费用（美元）
    pub estimated_cost: f64,
    /// 真实 credits 消耗（来自 meteringEvent，None 表示旧数据）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credits_used: Option<f64>,
    /// 缓存命中的输入 token 数（来自 meteringEvent 或反推，None 表示旧数据）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_read_input_tokens: Option<i32>,
    /// 缓存创建的输入 token 数（来自 meteringEvent，None 表示旧数据）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_creation_input_tokens: Option<i32>,
    /// 5m ephemeral tier 的 cache_creation 拆分（默认 0，向后兼容）
    #[serde(default)]
    pub cache_creation_5m_input_tokens: i32,
    /// 1h ephemeral tier 的 cache_creation 拆分（默认 0，向后兼容）
    #[serde(default)]
    pub cache_creation_1h_input_tokens: i32,
    /// 记录时间
    pub created_at: DateTime<Utc>,
    /// 客户端 IP（None 表示旧数据或未知）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_ip: Option<String>,
    /// 请求的 effort 级别（low/medium/high/xhigh/max；None 表示旧数据或客户端未传 output_config）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// 首 token 延迟（请求开始到首个上游业务数据事件，毫秒；None 表示旧数据或非流式请求）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_token_ms: Option<u64>,
    /// 服务端处理总耗时（请求开始到落库前，毫秒；None 表示旧数据）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// 深度思考文案 token 数（客户端实际收到的 thinking 内容；None 表示旧数据
    /// 或该请求未产生 thinking 内容）。流式与非流式均为 BPE 真值（count_tokens），
    /// 与客户端「💭 N tokens」显示同源同口径
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_token_count: Option<i32>,
    /// 请求类型（true = 流式 SSE，false = 非流式；None 表示旧数据）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_stream: Option<bool>,
    /// 客户端 User-Agent（截断至 256 字符、最坏 1024 字节；None 表示旧数据或客户端未携带）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    /// 请求结果：`failed` / `client_aborted`；None 表示正常完成（含全部旧数据）。
    /// 非完成记录只进明细（供使用日志展示），不计入日汇总与任何费用/credits 统计。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    /// 失败原因（仅 `failed` 记录，已脱敏并截断；None 表示非失败记录）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    /// 入口协议：`anthropic`（/v1/messages、/cc/v1/messages）/ `openai`（/v1/chat/completions、
    /// /v1/responses）；None 表示旧数据
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
}

impl UsageRecord {
    /// 是否为正常完成的请求（旧数据无 outcome 字段，视同完成）
    pub fn is_completed(&self) -> bool {
        self.outcome.is_none()
    }
}

/// `record()` 的可选参数集合
#[derive(Debug, Clone, Default)]
pub struct RecordOptions {
    pub credential_id: Option<u64>,
    pub codex_account_label: Option<String>,
    pub codex: Option<CodexRequest>,
    pub client_ip: Option<String>,
    pub credits_used: Option<f64>,
    pub cache_read_input_tokens: Option<i32>,
    pub cache_creation_input_tokens: Option<i32>,
    pub effort: Option<String>,
    pub first_token_ms: Option<u64>,
    pub duration_ms: Option<u64>,
    pub thinking_token_count: Option<i32>,
    pub is_stream: Option<bool>,
    pub user_agent: Option<String>,
    pub protocol: Option<String>,
}

/// 单个 API Key 的用量汇总
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummary {
    pub api_key_id: u32,
    pub total_requests: u64,
    pub total_input_tokens: i64,
    pub total_output_tokens: i64,
    pub total_cost: f64,
    pub total_credits: f64,
    pub total_credits_saved: f64,
    /// 仅批量概览返回，按 UTC+8 自然日统计。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub today_credits: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_30_days_credits: Option<f64>,
    pub by_model: Vec<ModelUsage>,
}

/// 按模型分组的用量
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelUsage {
    pub model: String,
    pub requests: u64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cost: f64,
    pub credits: f64,
    /// 仅 Kiro 请求的 credits（Kiro Credits 列口径）；该模型无 Kiro 请求时为 None
    #[serde(default)]
    pub kiro_credits: Option<f64>,
    pub credits_saved: f64,
}

/// 每个 API Key / 账号的最大明细条数，超出时删除最老的记录
#[cfg(not(test))]
const MAX_RECORDS_PER_KEY: usize = 100_000;
#[cfg(test)]
const MAX_RECORDS_PER_KEY: usize = 2_000;
#[cfg(test)]
pub(crate) const MAX_RECORDS_PER_KEY_FOR_TEST: usize = MAX_RECORDS_PER_KEY;

/// 引入日汇总之前已被裁剪掉的历史（只读遗留基数，按 api_key_id 分组）
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LifetimeTotals {
    pruned_requests: u64,
    pruned_input_tokens: i64,
    pruned_output_tokens: i64,
}

fn lifetime_path_for(usage_path: &Path) -> Option<PathBuf> {
    usage_path.parent().map(|d| d.join("api_key_lifetime.json"))
}

fn daily_path_for(usage_path: &Path) -> Option<PathBuf> {
    usage_path
        .parent()
        .map(|d| d.join("api_key_daily_usage.json"))
}

/// 带 O(1) 按 Key / 账号裁剪与快速分页索引的内存明细仓库。
///
/// 对外兼容 `push` / `extend` / `iter` / `Serialize`（序列化为扁平 JSON 数组，与原 `Vec<UsageRecord>` 磁盘格式 100% 一致）。
#[derive(Debug, Default)]
pub(crate) struct UsageRecordStore {
    slots: Vec<Option<UsageRecord>>,
    live_count: usize,
    key_indices: HashMap<u32, VecDeque<usize>>,
    key_live: HashMap<u32, usize>,
    cred_indices: HashMap<u64, VecDeque<usize>>,
    cred_live: HashMap<u64, usize>,
    monotonic_time: bool,
    last_ts: Option<DateTime<Utc>>,
}

impl Serialize for UsageRecordStore {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter())
    }
}

impl UsageRecordStore {
    pub(crate) fn from_vec(records: Vec<UsageRecord>) -> Self {
        let mut store = Self {
            slots: Vec::with_capacity(records.len()),
            live_count: 0,
            key_indices: HashMap::new(),
            key_live: HashMap::new(),
            cred_indices: HashMap::new(),
            cred_live: HashMap::new(),
            monotonic_time: true,
            last_ts: None,
        };
        for r in records {
            store.push(r);
        }
        store
    }

    #[inline]
    pub(crate) fn is_monotonic(&self) -> bool {
        self.monotonic_time
    }

    #[inline]
    pub(crate) fn get(&self, idx: usize) -> Option<&UsageRecord> {
        self.slots.get(idx).and_then(Option::as_ref)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &UsageRecord> {
        self.slots.iter().filter_map(Option::as_ref)
    }

    pub(crate) fn iter_indexed(&self) -> impl Iterator<Item = (usize, &UsageRecord)> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, r)| r.as_ref().map(|rec| (i, rec)))
    }

    // 输入按插入序排列且时间单调。按组从后往前扫描，每组按插入顺序输出。
    // 只保留组的边界，分页即使落在大批同戳记录中也无需分配整组缓冲。
    fn newest_first<'a>(
        len: usize,
        entry: impl Fn(usize) -> Option<(usize, &'a UsageRecord)> + 'a,
    ) -> impl Iterator<Item = (usize, &'a UsageRecord)> {
        let mut end = len;
        let mut group = 0..0;
        std::iter::from_fn(move || {
            loop {
                if let Some(next) = group.find_map(&entry) {
                    return Some(next);
                }
                let last = end.checked_sub(1)?;
                end = last;
                let Some(newest) = entry(last) else { continue };
                while end > 0
                    && entry(end - 1).is_none_or(|(_, r)| r.created_at == newest.1.created_at)
                {
                    end -= 1;
                }
                if end == last {
                    return Some(newest);
                }
                group = end..last + 1;
            }
        })
    }

    fn iter_newest_first(&self) -> impl Iterator<Item = (usize, &UsageRecord)> {
        Self::newest_first(self.slots.len(), |idx| self.get(idx).map(|r| (idx, r)))
    }

    fn bucket_newest_first<'a>(
        &'a self,
        indices: &'a VecDeque<usize>,
    ) -> impl Iterator<Item = &'a UsageRecord> {
        Self::newest_first(indices.len(), |pos| {
            let idx = indices[pos];
            self.get(idx).map(|r| (idx, r))
        })
        .map(|(_, r)| r)
    }

    /// 写入一条记录（不触发自动裁剪，供测试构造或内部调用）
    pub(crate) fn push(&mut self, record: UsageRecord) {
        if let Some(prev) = self.last_ts
            && record.created_at < prev
        {
            self.monotonic_time = false;
        }
        self.last_ts = Some(record.created_at);

        let idx = self.slots.len();
        let api_key_id = record.api_key_id;
        let credential_id = record.credential_id;

        self.slots.push(Some(record));
        self.live_count += 1;

        self.key_indices
            .entry(api_key_id)
            .or_default()
            .push_back(idx);
        *self.key_live.entry(api_key_id).or_insert(0) += 1;

        if let Some(cid) = credential_id {
            self.cred_indices.entry(cid).or_default().push_back(idx);
            *self.cred_live.entry(cid).or_insert(0) += 1;
        }
    }

    #[cfg(test)]
    pub(crate) fn extend(&mut self, iter: impl IntoIterator<Item = UsageRecord>) {
        for r in iter {
            self.push(r);
        }
    }

    /// 摊还 O(1) 写入并精确按 `api_key_id` 与 `credential_id` 上限裁剪最老记录
    pub(crate) fn push_and_prune(&mut self, record: UsageRecord, max_per_bucket: usize) {
        let api_key_id = record.api_key_id;
        let credential_id = record.credential_id;
        self.push(record);

        // 1. 按 api_key_id 裁剪超出上限的最老活记录
        while self.key_live.get(&api_key_id).copied().unwrap_or(0) > max_per_bucket {
            let Some(old_idx) = self
                .key_indices
                .get_mut(&api_key_id)
                .and_then(VecDeque::pop_front)
            else {
                break;
            };
            self.evict_slot(old_idx);
        }

        // 2. 按 credential_id 裁剪超出上限的最老活记录
        if let Some(cid) = credential_id {
            while self.cred_live.get(&cid).copied().unwrap_or(0) > max_per_bucket {
                let Some(old_idx) = self
                    .cred_indices
                    .get_mut(&cid)
                    .and_then(VecDeque::pop_front)
                else {
                    break;
                };
                self.evict_slot(old_idx);
            }
        }

        // 3. 惰性压缩：仅当墓碑占比 > 50% 且绝对墓碑数 >= 阈值时执行一次 O(N) 压缩，摊还 O(1)
        let tombstones = self.slots.len().saturating_sub(self.live_count);
        let compact_threshold = max_per_bucket.max(2048);
        if tombstones >= compact_threshold && tombstones >= self.live_count {
            self.compact();
        }
    }

    #[inline]
    fn evict_slot(&mut self, idx: usize) {
        if let Some(Some(removed)) = self.slots.get_mut(idx).map(Option::take) {
            self.live_count = self.live_count.saturating_sub(1);
            if let Some(cnt) = self.key_live.get_mut(&removed.api_key_id) {
                *cnt = cnt.saturating_sub(1);
            }
            if let Some(cid) = removed.credential_id
                && let Some(cnt) = self.cred_live.get_mut(&cid)
            {
                *cnt = cnt.saturating_sub(1);
            }
        }
    }

    fn compact(&mut self) {
        let mut new_slots = Vec::with_capacity(self.live_count);
        let mut new_key_indices: HashMap<u32, VecDeque<usize>> = HashMap::new();
        let mut new_key_live: HashMap<u32, usize> = HashMap::new();
        let mut new_cred_indices: HashMap<u64, VecDeque<usize>> = HashMap::new();
        let mut new_cred_live: HashMap<u64, usize> = HashMap::new();
        let mut monotonic = true;
        let mut last_ts: Option<DateTime<Utc>> = None;

        for rec in self.slots.drain(..).flatten() {
            if let Some(prev) = last_ts
                && rec.created_at < prev
            {
                monotonic = false;
            }
            last_ts = Some(rec.created_at);
            let idx = new_slots.len();
            new_key_indices
                .entry(rec.api_key_id)
                .or_default()
                .push_back(idx);
            *new_key_live.entry(rec.api_key_id).or_insert(0) += 1;
            if let Some(cid) = rec.credential_id {
                new_cred_indices.entry(cid).or_default().push_back(idx);
                *new_cred_live.entry(cid).or_insert(0) += 1;
            }
            new_slots.push(Some(rec));
        }

        self.live_count = new_slots.len();
        self.slots = new_slots;
        self.key_indices = new_key_indices;
        self.key_live = new_key_live;
        self.cred_indices = new_cred_indices;
        self.cred_live = new_cred_live;
        self.monotonic_time = monotonic;
        self.last_ts = last_ts;
    }

    /// 移除指定 `api_key_id` 的全部明细
    pub(crate) fn remove_key(&mut self, api_key_id: u32) {
        if let Some(indices) = self.key_indices.remove(&api_key_id) {
            for idx in indices {
                self.evict_slot(idx);
            }
        }
        self.key_live.remove(&api_key_id);
        let tombstones = self.slots.len().saturating_sub(self.live_count);
        if tombstones >= 2048 && tombstones >= self.live_count {
            self.compact();
        }
    }

    /// O(page_size) 按 API Key 分页查询（单调快路径仅克隆当前页）
    pub(crate) fn paginate_by_key(
        &self,
        api_key_id: u32,
        page: usize,
        page_size: usize,
    ) -> (usize, usize, Vec<UsageRecord>) {
        let Some(indices) = self.key_indices.get(&api_key_id) else {
            return (0, 1, Vec::new());
        };
        let total = self.key_live.get(&api_key_id).copied().unwrap_or(0);
        if total == 0 {
            return (0, 1, Vec::new());
        }
        let total_pages = total.div_ceil(page_size);
        let p = page.max(1).min(total_pages);
        let start = (p - 1) * page_size;

        if self.monotonic_time {
            let recs = self
                .bucket_newest_first(indices)
                .skip(start)
                .take(page_size)
                .cloned()
                .collect();
            (total, p, recs)
        } else {
            let mut pairs: Vec<(usize, DateTime<Utc>)> = indices
                .iter()
                .filter_map(|&idx| self.get(idx).map(|r| (idx, r.created_at)))
                .collect();
            pairs.sort_unstable_by_key(|&(idx, ts)| (std::cmp::Reverse(ts), idx));
            let recs = pairs
                .into_iter()
                .skip(start)
                .take(page_size)
                .filter_map(|(idx, _)| self.get(idx).cloned())
                .collect();
            (total, p, recs)
        }
    }

    /// 无模型过滤：O(start + page_size)，直接按存活计数取页；
    /// 有模型过滤：O(n) 收集匹配引用后仅克隆当前页
    pub(crate) fn paginate_by_credential_filtered(
        &self,
        credential_id: u64,
        page: usize,
        page_size: usize,
        filter: &UsageFilter,
    ) -> (usize, usize, Vec<UsageRecord>) {
        let Some(indices) = self.cred_indices.get(&credential_id) else {
            return (0, 1, Vec::new());
        };
        if indices.is_empty() {
            return (0, 1, Vec::new());
        }
        if self.monotonic_time {
            if filter.model.is_none() {
                let total = self.cred_live.get(&credential_id).copied().unwrap_or(0);
                if total == 0 {
                    return (0, 1, Vec::new());
                }
                let total_pages = total.div_ceil(page_size);
                let p = page.max(1).min(total_pages);
                let recs = self
                    .bucket_newest_first(indices)
                    .skip((p - 1) * page_size)
                    .take(page_size)
                    .cloned()
                    .collect();
                return (total, p, recs);
            }
            let matched: Vec<&UsageRecord> = self
                .bucket_newest_first(indices)
                .filter(|r| filter.matches_model(&r.model))
                .collect();
            let total = matched.len();
            if total == 0 {
                return (0, 1, Vec::new());
            }
            let total_pages = total.div_ceil(page_size);
            let p = page.max(1).min(total_pages);
            let recs = matched
                .into_iter()
                .skip((p - 1) * page_size)
                .take(page_size)
                .cloned()
                .collect();
            (total, p, recs)
        } else {
            let mut pairs: Vec<(usize, DateTime<Utc>)> = indices
                .iter()
                .filter_map(|&idx| self.get(idx).map(|r| (idx, r)))
                .filter(|(_, r)| filter.matches_model(&r.model))
                .map(|(idx, r)| (idx, r.created_at))
                .collect();
            let total = pairs.len();
            if total == 0 {
                return (0, 1, Vec::new());
            }
            pairs.sort_unstable_by_key(|&(idx, ts)| (std::cmp::Reverse(ts), idx));
            let total_pages = total.div_ceil(page_size);
            let p = page.max(1).min(total_pages);
            let start = (p - 1) * page_size;
            let recs = pairs
                .into_iter()
                .skip(start)
                .take(page_size)
                .filter_map(|(idx, _)| self.get(idx).cloned())
                .collect();
            (total, p, recs)
        }
    }

    pub(crate) fn collect_by_key_newest_first(&self, api_key_id: u32) -> Vec<UsageRecord> {
        self.key_indices
            .get(&api_key_id)
            .map(|indices| self.bucket_newest_first(indices).cloned().collect())
            .unwrap_or_default()
    }

    pub(crate) fn collect_by_credential_newest_first(
        &self,
        credential_id: u64,
        filter: &UsageFilter,
    ) -> Vec<UsageRecord> {
        self.cred_indices
            .get(&credential_id)
            .map(|indices| {
                self.bucket_newest_first(indices)
                    .filter(|r| filter.matches_model(&r.model))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 指定账号的只读明细迭代器（按索引取引用，不克隆记录；供只读聚合使用）
    pub(crate) fn iter_by_credential(
        &self,
        credential_id: u64,
    ) -> impl Iterator<Item = &UsageRecord> {
        self.cred_indices
            .get(&credential_id)
            .into_iter()
            .flat_map(|indices| indices.iter())
            .filter_map(|&idx| self.get(idx))
    }

    pub(crate) fn max_api_key_id(&self) -> u32 {
        self.key_live
            .iter()
            .filter(|(_, cnt)| **cnt > 0)
            .map(|(id, _)| *id)
            .max()
            .unwrap_or(0)
    }
}

/// 用量追踪器（线程安全）
pub struct UsageTracker {
    /// 请求明细（受 `MAX_RECORDS_PER_KEY` 裁剪，仅供使用日志分页）
    pub(crate) records: Arc<RwLock<UsageRecordStore>>,
    /// 日汇总（不裁剪，所有统计的唯一数据源）
    pub(crate) daily: Arc<RwLock<DailyStore>>,
    writer: StoreWriter,
    /// 升级前已裁剪历史的遗留基数（只读，仅 `reset` 时清除），按 api_key_id 分组
    lifetime_keys: Arc<RwLock<HashMap<u32, LifetimeTotals>>>,
    /// 遗留基数脏标记：仅 `reset` 清除基数时置位，由后台任务周期落盘
    lifetime_dirty: Arc<AtomicBool>,
}

impl UsageTracker {
    /// 从文件加载，文件不存在则创建空列表
    pub fn load<P: AsRef<Path>>(path: P) -> anyhow::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let raw_records: Vec<UsageRecord> = if path.exists() {
            let content = fs::read_to_string(&path)?;
            if content.trim().is_empty() {
                Vec::new()
            } else {
                serde_json::from_str(&content)?
            }
        } else {
            Vec::new()
        };

        let daily_path = daily_path_for(&path);
        let mut daily = match &daily_path {
            Some(p) if p.exists() => {
                let content = fs::read_to_string(p)?;
                if content.trim().is_empty() {
                    DailyStore::default()
                } else {
                    DailyStore::from_json(&content).map_err(|e| {
                        anyhow::anyhow!("解析日汇总文件 {} 失败: {}", p.display(), e)
                    })?
                }
            }
            _ => DailyStore::default(),
        };
        let backfilled = daily.is_empty() && !raw_records.is_empty();
        if backfilled {
            daily = DailyStore::from_records(&raw_records);
            tracing::info!(
                "日汇总文件缺失，已由 {} 条现存明细回填（更早已被裁剪的历史无法恢复）",
                raw_records.len()
            );
        }
        let daily = Arc::new(RwLock::new(daily));
        let records = Arc::new(RwLock::new(UsageRecordStore::from_vec(raw_records)));

        let lifetime_dirty = Arc::new(AtomicBool::new(false));

        let lifetime_path = lifetime_path_for(&path);
        let lifetime_keys = match &lifetime_path {
            Some(p) if p.exists() => {
                let content = fs::read_to_string(p)?;
                if content.trim().is_empty() {
                    HashMap::new()
                } else {
                    let raw = serde_json::from_str::<HashMap<String, LifetimeTotals>>(&content)
                        .map_err(|e| {
                            anyhow::anyhow!("解析累计基数文件 {} 失败: {}", p.display(), e)
                        })?;
                    raw.into_iter()
                        .filter_map(|(k, v)| k.parse::<u32>().ok().map(|id| (id, v)))
                        .collect()
                }
            }
            _ => HashMap::new(),
        };
        let lifetime_keys = Arc::new(RwLock::new(lifetime_keys));

        let records_to_save = Arc::clone(&records);
        let daily_to_save = Arc::clone(&daily);
        let lifetime_to_save = Arc::clone(&lifetime_keys);
        let lifetime_needs_save = Arc::clone(&lifetime_dirty);
        let writer = StoreWriter::start("usage", backfilled, move || {
            // Snapshot both files at the same record boundary, then release
            // the read locks before any filesystem I/O.
            let (usage_json, daily_json) = {
                let records = records_to_save.read();
                let daily = daily_to_save.read();
                (serde_json::to_vec(&*records)?, daily.to_json()?)
            };
            if let Some(path) = &daily_path {
                atomic_write(path, daily_json.as_bytes())?;
            }
            atomic_write(&path, &usage_json)?;
            if let Some(path) = &lifetime_path
                && lifetime_needs_save.swap(false, Ordering::AcqRel)
            {
                let result = serde_json::to_vec(&*lifetime_to_save.read())
                    .map_err(anyhow::Error::from)
                    .and_then(|json| Ok(atomic_write(path, &json)?));
                if let Err(error) = result {
                    lifetime_needs_save.store(true, Ordering::Release);
                    return Err(error);
                }
            }
            Ok(())
        });
        Ok(Self {
            records,
            daily,
            writer,
            lifetime_keys,
            lifetime_dirty,
        })
    }

    pub async fn flush(&self) -> anyhow::Result<()> {
        self.writer.flush().await
    }

    /// 记录一次请求用量（保持与 `reset()` 一致的锁序 `records → daily` 确保原子一致性）
    pub fn record(
        &self,
        api_key_id: u32,
        model: String,
        input_tokens: i32,
        output_tokens: i32,
        options: RecordOptions,
    ) {
        let RecordOptions {
            credential_id,
            codex_account_label,
            codex,
            client_ip,
            credits_used,
            cache_read_input_tokens,
            cache_creation_input_tokens,
            effort,
            first_token_ms,
            duration_ms,
            thinking_token_count,
            is_stream,
            user_agent,
            protocol,
        } = options;
        // Codex 请求按 Codex 公开价估算，不能落入 Claude 的 Sonnet 兜底价
        let cost = if codex.is_some() {
            pricing::calculate_codex_cost(
                &model,
                input_tokens,
                output_tokens,
                cache_read_input_tokens.unwrap_or(0),
            )
        } else {
            calculate_cost(&model, input_tokens, output_tokens)
        };
        let mut records = self.records.write();
        let record = UsageRecord {
            api_key_id,
            credential_id,
            codex_account_label,
            codex,
            model,
            input_tokens,
            output_tokens,
            estimated_cost: cost,
            credits_used,
            cache_read_input_tokens,
            cache_creation_input_tokens,
            cache_creation_5m_input_tokens: 0,
            cache_creation_1h_input_tokens: 0,
            created_at: Utc::now(),
            client_ip,
            effort,
            first_token_ms,
            duration_ms,
            thinking_token_count,
            is_stream,
            user_agent,
            outcome: None,
            error_message: None,
            protocol,
        };
        self.daily.write().add(&record);
        records.push_and_prune(record, MAX_RECORDS_PER_KEY);
        self.writer.mark_dirty();
    }

    /// 明细入库并按 Key / 账号 O(1) 裁剪（`record_outcome` 共用；不动日汇总）
    fn push_record(&self, mut record: UsageRecord) {
        let mut records = self.records.write();
        record.created_at = Utc::now();
        records.push_and_prune(record, MAX_RECORDS_PER_KEY);
        self.writer.mark_dirty();
    }

    /// 获取单个 API Key 的用量汇总（读日汇总，不受明细裁剪影响）
    pub fn get_summary(&self, api_key_id: u32) -> UsageSummary {
        self.summarize_key(api_key_id, None)
    }

    fn summarize_key(&self, api_key_id: u32, window: Option<(&str, &str)>) -> UsageSummary {
        let mut total = DayTotals::default();
        let mut today = DayTotals::default();
        let mut last_30_days = DayTotals::default();
        let mut by_model: HashMap<String, DayTotals> = HashMap::new();
        let mut kiro_by_model: HashMap<String, DayTotals> = HashMap::new();
        for (k, t) in self.daily.read().iter_key(api_key_id) {
            total.merge(t);
            let model = aggregate::canonical_model_name(&k.model);
            by_model.entry(model.clone()).or_default().merge(t);
            if aggregate::is_kiro_daily_key(k) {
                kiro_by_model.entry(model).or_default().merge(t);
            }
            if let Some((from, to)) = window
                && from <= k.date.as_str()
                && k.date.as_str() <= to
            {
                last_30_days.merge(t);
                if k.date == to {
                    today.merge(t);
                }
            }
        }
        let legacy = self
            .lifetime_keys
            .read()
            .get(&api_key_id)
            .cloned()
            .unwrap_or_default();

        UsageSummary {
            api_key_id,
            total_requests: legacy.pruned_requests + total.requests,
            total_input_tokens: legacy.pruned_input_tokens + total.input_tokens as i64,
            total_output_tokens: legacy.pruned_output_tokens + total.output_tokens as i64,
            total_cost: total.cost,
            total_credits: total.credits,
            total_credits_saved: total.credits_saved,
            today_credits: window.map(|_| today.credits),
            last_30_days_credits: window.map(|_| last_30_days.credits),
            by_model: by_model
                .into_iter()
                .map(|(model, t)| {
                    let kiro_credits = kiro_by_model.get(&model).map(|k| k.credits);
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
                .collect(),
        }
    }

    /// 获取所有 API Key 的用量概览
    pub fn get_all_summaries(&self) -> Vec<UsageSummary> {
        self.get_all_summaries_at(Utc::now())
    }

    fn get_all_summaries_at(&self, now: DateTime<Utc>) -> Vec<UsageSummary> {
        let mut key_ids: Vec<u32> = self.daily.read().key_ids();
        key_ids.extend(self.lifetime_keys.read().keys().copied());
        key_ids.sort();
        key_ids.dedup();

        let today = aggregate::cst_date_of(&now);
        let from = aggregate::cst_date_of(&(now - chrono::Duration::days(29)));
        key_ids
            .into_iter()
            .map(|id| self.summarize_key(id, Some((&from, &today))))
            .collect()
    }

    /// 历史用量记录中出现过的最大 API Key ID
    pub fn max_api_key_id(&self) -> u32 {
        let from_records = self.records.read().max_api_key_id();
        let from_daily = self.daily.read().max_api_key_id();
        let from_legacy = self.lifetime_keys.read().keys().copied().max().unwrap_or(0);
        from_records.max(from_daily).max(from_legacy)
    }

    /// 重置指定 API Key 的用量（明细、日汇总、遗留基数一并清除）
    pub fn reset(&self, api_key_id: u32) -> anyhow::Result<()> {
        let mut records = self.records.write();
        records.remove_key(api_key_id);
        self.daily.write().remove_key(api_key_id);
        self.lifetime_keys.write().remove(&api_key_id);
        drop(records);
        self.lifetime_dirty.store(true, Ordering::Release);
        self.writer.mark_dirty();
        Ok(())
    }

    /// 获取指定 API Key 的累计费用（O(1) 读日汇总实时累计缓存）
    pub fn get_total_cost(&self, api_key_id: u32) -> f64 {
        self.daily.read().total_cost_of(api_key_id)
    }

    /// 获取指定 API Key 的累计真实 credits 消耗（O(1) 读日汇总实时累计缓存）
    pub fn get_total_credits(&self, api_key_id: u32) -> f64 {
        self.daily.read().total_credits_of(api_key_id)
    }
}

mod aggregate;
mod credential_stats;
mod daily;
mod export;
mod outcome;
mod pagination;
mod pricing;

#[cfg(test)]
mod tests;

pub(crate) use aggregate::canonical_model_name;
pub(crate) use daily::is_valid_model_filter;
pub use daily::{UsageFilter, UsageSource};
pub use pagination::{UsageRecordItem, UsageRecordPricing};
// admin 层按名引用 CredentialUsageStats（fill_api_key_metadata 辅助函数参数类型）
pub use credential_stats::CredentialUsageStats;
pub use export::{ExportAudience, ExportScope};
pub use outcome::RequestGuard;
pub(crate) use pricing::{
    MIN_INFER_INPUT_TOKENS, calculate_cost, get_k_ref, infer_cache_read_from_credits,
    refine_prefix_cache_read,
};
#[cfg(test)]
pub(crate) use pricing::{credits_for_cache_read, get_claude_credit_rates};
