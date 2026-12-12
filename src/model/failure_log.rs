// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 账号失败事件日志模块
//!
//! 记录每个 credential 收到 401/403 响应的事件详情，持久化到 `failure_log.json`。
//! 采用按账号分桶 `HashMap<u64, VecDeque<FailureEvent>>`（O(1) 裁剪）与 `spawn_blocking` 原子落盘。

use crate::common::fs::{StoreWriter, atomic_write};
use chrono::{DateTime, Utc};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::Path;
use std::sync::Arc;

/// 单条失败事件
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailureEvent {
    pub credential_id: u64,
    /// "api" 或 "mcp"
    pub request_type: String,
    pub status_code: u16,
    /// 响应体（截取前 2000 字符）
    pub response_body: String,
    pub created_at: DateTime<Utc>,
}

/// 每个 credential 的最大失败记录数
const MAX_EVENTS_PER_CREDENTIAL: usize = 500;

/// 失败日志存储
pub struct FailureLogStore {
    events: Arc<RwLock<HashMap<u64, VecDeque<FailureEvent>>>>,
    writer: Option<StoreWriter>,
}

impl FailureLogStore {
    /// 创建空的 store（用于加载失败时降级）
    pub fn empty<P: AsRef<Path>>(_path: P) -> Self {
        Self {
            events: Arc::new(RwLock::new(HashMap::new())),
            writer: None,
        }
    }

    /// 从文件加载，文件不存在则创建空列表
    pub fn load<P: AsRef<Path>>(path: P) -> anyhow::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let flat: Vec<FailureEvent> = if path.exists() {
            let content = fs::read_to_string(&path)?;
            if content.trim().is_empty() {
                Vec::new()
            } else {
                serde_json::from_str(&content)?
            }
        } else {
            Vec::new()
        };

        let mut by_cred: HashMap<u64, VecDeque<FailureEvent>> = HashMap::new();
        for ev in flat {
            let deque = by_cred.entry(ev.credential_id).or_default();
            deque.push_back(ev);
            while deque.len() > MAX_EVENTS_PER_CREDENTIAL {
                deque.pop_front();
            }
        }

        let events = Arc::new(RwLock::new(by_cred));
        let events_to_save = Arc::clone(&events);
        let writer = StoreWriter::start("failure log", false, move || {
            let content = {
                let map = events_to_save.read();
                let flat: Vec<&FailureEvent> = map.values().flatten().collect();
                serde_json::to_vec(&flat)?
            };
            atomic_write(&path, &content)?;
            Ok(())
        });
        Ok(Self {
            events,
            writer: Some(writer),
        })
    }

    pub async fn flush(&self) -> anyhow::Result<()> {
        // `empty()` 降级实例没有 writer（加载失败后仅内存运行），无可刷盘内容，视为成功，
        // 否则每次正常停机都会被判定为持久化失败并以退出码 1 结束。
        match self.writer.as_ref() {
            Some(writer) => writer.flush().await,
            None => Ok(()),
        }
    }

    /// 记录一次失败事件（O(1) 分桶追加与裁剪）
    pub fn record(
        &self,
        credential_id: u64,
        request_type: &str,
        status_code: u16,
        response_body: &str,
    ) {
        let body_summary = if response_body.len() > 2000 {
            let boundary = response_body
                .char_indices()
                .take_while(|(i, _)| *i < 2000)
                .last()
                .map(|(i, c)| i + c.len_utf8())
                .unwrap_or(0);
            format!("{}...", &response_body[..boundary])
        } else {
            response_body.to_string()
        };

        let event = FailureEvent {
            credential_id,
            request_type: request_type.to_string(),
            status_code,
            response_body: body_summary,
            created_at: Utc::now(),
        };

        {
            let mut map = self.events.write();
            let deque = map.entry(credential_id).or_default();
            deque.push_back(event);
            while deque.len() > MAX_EVENTS_PER_CREDENTIAL {
                deque.pop_front();
            }
        }

        if let Some(writer) = &self.writer {
            writer.mark_dirty();
        }
    }

    /// 分页查询指定 credential 的失败日志（按 created_at 降序）
    pub fn get_paged(&self, credential_id: u64, page: usize, page_size: usize) -> FailureLogsPage {
        if page_size == 0 {
            return FailureLogsPage {
                records: vec![],
                total: 0,
                page: 1,
                page_size: 0,
                total_pages: 0,
            };
        }

        let owned: Vec<FailureEvent> = {
            let map = self.events.read();
            map.get(&credential_id)
                .map(|d| d.iter().cloned().collect())
                .unwrap_or_default()
        };

        let total = owned.len();
        if total == 0 {
            return FailureLogsPage {
                records: vec![],
                total: 0,
                page: 1,
                page_size,
                total_pages: 0,
            };
        }

        let mut sorted = owned;
        sorted.sort_by_key(|b| std::cmp::Reverse(b.created_at));

        let total_pages = total.div_ceil(page_size);
        let page = page.max(1).min(total_pages);
        let start = (page - 1) * page_size;

        let records: Vec<FailureLogItem> = sorted
            .into_iter()
            .skip(start)
            .take(page_size)
            .map(|e| FailureLogItem {
                credential_id: e.credential_id,
                request_type: e.request_type,
                status_code: e.status_code,
                response_body: e.response_body,
                created_at: e.created_at,
            })
            .collect();

        FailureLogsPage {
            records,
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
pub struct FailureLogsPage {
    pub records: Vec<FailureLogItem>,
    pub total: usize,
    pub page: usize,
    pub page_size: usize,
    pub total_pages: usize,
}

/// 对外暴露的单条失败记录
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FailureLogItem {
    pub credential_id: u64,
    pub request_type: String,
    pub status_code: u16,
    pub response_body: String,
    pub created_at: DateTime<Utc>,
}
