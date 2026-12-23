//! 分页查询：API Key / 账号维度的原始请求记录分页。
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::HashMap;

use super::{UsageFilter, UsageRecord, UsageTracker, get_k_ref};

impl UsageTracker {
    /// 分页查询指定 API Key 的原始请求记录（按 created_at 降序）
    /// page 从 1 开始，小于 1 的值视为 1
    /// credential_labels: 账号 ID -> 显示标签（email 或 nickname）
    pub fn get_records_paged(
        &self,
        api_key_id: u32,
        page: usize,
        page_size: usize,
        credential_labels: &HashMap<u64, String>,
    ) -> UsageRecordsPage {
        if page_size == 0 {
            return UsageRecordsPage {
                records: vec![],
                total: 0,
                page: 1,
                page_size: 0,
                total_pages: 0,
            };
        }

        let (total, page, page_records): (usize, usize, Vec<UsageRecord>) = {
            let store = self.records.read();
            store.paginate_by_key(api_key_id, page, page_size)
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

/// 分页查询结果
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageRecordsPage {
    pub records: Vec<UsageRecordItem>,
    pub total: usize,
    pub page: usize,
    pub page_size: usize,
    pub total_pages: usize,
}

/// 模型公开定价快照（美元 / 百万 tokens），仅管理端补齐供详情弹窗费用拆分
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageRecordPricing {
    pub input: f64,
    pub cache_read: f64,
    pub output: f64,
}

/// 对外暴露的单条记录
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageRecordItem {
    /// API Key ID（0 表示主密钥）
    pub api_key_id: u32,
    /// API Key 名称与脱敏串（仅管理端补齐）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key_masked: Option<String>,
    pub model: String,
    pub input_tokens: i32,
    pub output_tokens: i32,
    pub estimated_cost: f64,
    /// 真实 credits 消耗（来自 meteringEvent，None 表示旧数据）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credits_used: Option<f64>,
    /// 缓存命中的输入 token 数
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_read_input_tokens: Option<i32>,
    /// 缓存创建的输入 token 数
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_creation_input_tokens: Option<i32>,
    /// 节省的 credits（与无缓存对比）= estimated_cost * get_k_ref(model) - credits_used
    /// 仅当 credits_used 有值时才有值
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credits_saved: Option<f64>,
    pub created_at: DateTime<Utc>,
    /// 使用的账号 ID（None 表示旧数据或主密钥请求）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential_id: Option<u64>,
    /// 账号账号（email 或 nickname，用于前端显示）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential_label: Option<String>,
    /// 客户端 IP（None 表示旧数据或未知）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_ip: Option<String>,
    /// 请求的 effort 级别（None 表示旧数据或客户端未传 output_config）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// 首 token 延迟（毫秒，None 表示旧数据或非流式请求）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_token_ms: Option<u64>,
    /// 服务端处理总耗时（毫秒，None 表示旧数据）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// 深度思考文案 token 数（None 表示旧数据）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_token_count: Option<i32>,
    /// 请求类型（true = 流式 SSE，false = 非流式；None 表示旧数据）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_stream: Option<bool>,
    /// 客户端 User-Agent（截断至 256 字符、最坏 1024 字节；None 表示旧数据或客户端未携带）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    /// 请求结果：`failed` / `client_aborted`；None 表示正常完成（含旧数据）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    /// 失败原因（仅 `failed` 记录）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    /// 入口协议：`anthropic` / `openai`（None 表示旧数据）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
    /// 模型公开定价（仅管理端补齐，未收录模型为 None）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pricing: Option<UsageRecordPricing>,
    /// 是否由 Codex 账号池处理：这类记录没有 Kiro credits，前端不展示 credits
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub is_codex: bool,
}

impl UsageTracker {
    /// 分页查询指定账号的原始请求记录（按 created_at 降序）
    #[cfg(test)]
    pub fn get_records_paged_by_credential(
        &self,
        credential_id: u64,
        page: usize,
        page_size: usize,
        credential_labels: &HashMap<u64, String>,
    ) -> UsageRecordsPage {
        self.get_records_paged_by_credential_filtered(
            credential_id,
            page,
            page_size,
            credential_labels,
            &UsageFilter::default(),
        )
    }

    /// 分页查询指定账号且满足 `filter.model` 的原始请求记录（按 created_at 降序）
    pub fn get_records_paged_by_credential_filtered(
        &self,
        credential_id: u64,
        page: usize,
        page_size: usize,
        credential_labels: &HashMap<u64, String>,
        filter: &UsageFilter,
    ) -> UsageRecordsPage {
        if page_size == 0 {
            return UsageRecordsPage {
                records: vec![],
                total: 0,
                page: 1,
                page_size: 0,
                total_pages: 0,
            };
        }

        let (total, page, page_records): (usize, usize, Vec<UsageRecord>) = {
            let store = self.records.read();
            store.paginate_by_credential_filtered(credential_id, page, page_size, filter)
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
