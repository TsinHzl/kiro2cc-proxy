// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 限流事件日志模块
//!
//! 记录每个 credential 收到 429 响应的事件详情，持久化到 `throttle_log.json`。
//!
//! 性能与可靠性优化：
//! - 内部改用 `HashMap<u64, VecDeque<ThrottleEvent>>` 按账号分桶，写入裁剪 O(1)、
//!   单账号查询 O(K)（上限 500）、全量批量统计 `counts_within_all` 单遍 O(E)；
//! - 序列化与原子落盘全部在 `spawn_blocking` 中执行（`atomic_write`），消除异步阻塞与裸写损坏；
//! - 定时保存与显式 `flush()` 共用单个写手，停机时等待写盘确认。

use crate::common::fs::{StoreWriter, atomic_write};
use chrono::{DateTime, Utc};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::Path;
use std::sync::Arc;

/// 单条限流事件
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThrottleEvent {
    pub credential_id: u64,
    /// "api" 或 "mcp"
    pub request_type: String,
    pub status_code: u16,
    /// 响应体摘要（截取前 200 字符）
    pub response_body: String,
    pub created_at: DateTime<Utc>,
    /// 多端点 LB：限流命中的端点名（kebab-case）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
}

/// 每个 credential 的最大限流记录数
const MAX_EVENTS_PER_CREDENTIAL: usize = 500;

/// 限流日志存储
pub struct ThrottleLogStore {
    events: Arc<RwLock<HashMap<u64, VecDeque<ThrottleEvent>>>>,
    writer: Option<StoreWriter>,
}

impl ThrottleLogStore {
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
        let flat: Vec<ThrottleEvent> = if path.exists() {
            let content = fs::read_to_string(&path)?;
            if content.trim().is_empty() {
                Vec::new()
            } else {
                serde_json::from_str(&content)?
            }
        } else {
            Vec::new()
        };

        let mut by_cred: HashMap<u64, VecDeque<ThrottleEvent>> = HashMap::new();
        for ev in flat {
            let deque = by_cred.entry(ev.credential_id).or_default();
            deque.push_back(ev);
            while deque.len() > MAX_EVENTS_PER_CREDENTIAL {
                deque.pop_front();
            }
        }

        let events = Arc::new(RwLock::new(by_cred));
        let events_to_save = Arc::clone(&events);
        let writer = StoreWriter::start("throttle log", false, move || {
            let content = {
                let map = events_to_save.read();
                let flat: Vec<&ThrottleEvent> = map.values().flatten().collect();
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

    /// 记录一次限流事件（O(1) 分桶追加与裁剪）
    pub fn record(
        &self,
        credential_id: u64,
        request_type: &str,
        status_code: u16,
        response_body: &str,
        endpoint: Option<&str>,
    ) {
        let body_summary = if response_body.len() > 200 {
            let boundary = response_body
                .char_indices()
                .take_while(|(i, _)| *i < 200)
                .last()
                .map(|(i, c)| i + c.len_utf8())
                .unwrap_or(0);
            format!("{}...", &response_body[..boundary])
        } else {
            response_body.to_string()
        };

        let event = ThrottleEvent {
            credential_id,
            request_type: request_type.to_string(),
            status_code,
            response_body: body_summary,
            created_at: Utc::now(),
            endpoint: endpoint.map(|s| s.to_string()),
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

    /// 分页查询指定 credential 的限流日志（按 created_at 降序）
    pub fn get_paged(&self, credential_id: u64, page: usize, page_size: usize) -> ThrottleLogsPage {
        if page_size == 0 {
            return ThrottleLogsPage {
                records: vec![],
                total: 0,
                page: 1,
                page_size: 0,
                total_pages: 0,
            };
        }

        let owned: Vec<ThrottleEvent> = {
            let map = self.events.read();
            map.get(&credential_id)
                .map(|d| d.iter().cloned().collect())
                .unwrap_or_default()
        };

        let total = owned.len();
        if total == 0 {
            return ThrottleLogsPage {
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

        let records: Vec<ThrottleLogItem> = sorted
            .into_iter()
            .skip(start)
            .take(page_size)
            .map(|e| ThrottleLogItem {
                credential_id: e.credential_id,
                request_type: e.request_type,
                status_code: e.status_code,
                response_body: e.response_body,
                created_at: e.created_at,
                endpoint: e.endpoint,
            })
            .collect();

        ThrottleLogsPage {
            records,
            total,
            page,
            page_size,
            total_pages,
        }
    }

    /// 统计指定 credential 在 `since` 时间点（含）之后的限流事件数（O(K)，K ≤ 500）
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn count_within(&self, credential_id: u64, since: DateTime<Utc>) -> usize {
        let map = self.events.read();
        map.get(&credential_id)
            .map(|d| d.iter().filter(|e| e.created_at >= since).count())
            .unwrap_or(0)
    }

    /// 一次性统计全部账号在 `since` 之后的限流事件数（单次加锁 O(E)，消除管理页 O(M×E) 轮询）
    pub fn counts_within_all(&self, since: DateTime<Utc>) -> HashMap<u64, usize> {
        let map = self.events.read();
        let mut out = HashMap::with_capacity(map.len());
        for (&cid, deque) in map.iter() {
            let count = deque.iter().filter(|e| e.created_at >= since).count();
            if count > 0 {
                out.insert(cid, count);
            }
        }
        out
    }

    /// 测试辅助：按 credential_id 取出对应事件集合交给闭包修改，再写回。
    #[cfg(test)]
    pub(crate) fn with_events_for_test(
        &self,
        credential_id: u64,
        mut f: impl FnMut(&mut Vec<ThrottleEvent>),
    ) {
        let mut map = self.events.write();
        let mut mine: Vec<ThrottleEvent> = map
            .remove(&credential_id)
            .map(|d| d.into_iter().collect())
            .unwrap_or_default();
        f(&mut mine);
        if !mine.is_empty() {
            map.insert(credential_id, mine.into_iter().collect());
        }
    }
}

/// 分页查询结果
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThrottleLogsPage {
    pub records: Vec<ThrottleLogItem>,
    pub total: usize,
    pub page: usize,
    pub page_size: usize,
    pub total_pages: usize,
}

/// 对外暴露的单条限流记录
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThrottleLogItem {
    pub credential_id: u64,
    pub request_type: String,
    pub status_code: u16,
    pub response_body: String,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_record_with_endpoint_serializes_field() {
        let store = ThrottleLogStore::empty("unused");
        store.record(1, "api", 429, "rate limited", Some("codewhisperer"));
        let page = store.get_paged(1, 0, 10);
        assert_eq!(page.records.len(), 1);
        assert_eq!(page.records[0].endpoint.as_deref(), Some("codewhisperer"));

        let json = serde_json::to_string(&page.records[0]).unwrap();
        assert!(json.contains("\"endpoint\":\"codewhisperer\""));
    }

    #[test]
    fn test_record_without_endpoint_omits_field_in_json() {
        let store = ThrottleLogStore::empty("unused");
        store.record(1, "mcp", 429, "rate limited", None);
        let page = store.get_paged(1, 0, 10);
        assert_eq!(page.records.len(), 1);
        assert_eq!(page.records[0].endpoint, None);

        let json = serde_json::to_string(&page.records[0]).unwrap();
        assert!(!json.contains("endpoint"));
    }

    #[test]
    fn test_throttle_event_backward_compatible_deserialization() {
        let legacy = r#"{
            "credentialId": 1,
            "requestType": "api",
            "statusCode": 429,
            "responseBody": "rate limited",
            "createdAt": "2026-07-30T00:00:00Z"
        }"#;
        let event: ThrottleEvent = serde_json::from_str(legacy).unwrap();
        assert_eq!(event.endpoint, None);
    }

    #[test]
    fn test_throttle_event_with_endpoint_roundtrip() {
        let event = ThrottleEvent {
            credential_id: 2,
            request_type: "api".to_string(),
            status_code: 429,
            response_body: "x".to_string(),
            created_at: Utc::now(),
            endpoint: Some("runtime".to_string()),
        };
        let json = serde_json::to_string(&event).unwrap();
        assert!(json.contains("\"endpoint\":\"runtime\""));
        let parsed: ThrottleEvent = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.endpoint.as_deref(), Some("runtime"));
    }

    #[test]
    fn count_within_includes_recent_only() {
        use chrono::{Duration, Utc};
        let store = ThrottleLogStore::empty("unused");
        let now = Utc::now();
        for _ in 0..5 {
            store.record(1, "api", 429, "{}", None);
        }
        store.with_events_for_test(1, |events| {
            for e in events.iter_mut() {
                e.created_at = now - Duration::days(8);
            }
        });
        for _ in 0..3 {
            store.record(1, "api", 429, "{}", None);
        }
        assert_eq!(store.count_within(1, now - Duration::days(7)), 3);
        let all = store.counts_within_all(now - Duration::days(7));
        assert_eq!(all.get(&1).copied(), Some(3));
    }

    #[test]
    fn count_within_boundary_includes_exact_seven_days() {
        use chrono::{Duration, Utc};
        let store = ThrottleLogStore::empty("unused");
        store.record(1, "api", 429, "{}", None);
        store.record(1, "api", 429, "{}", None);
        let now = Utc::now();
        store.with_events_for_test(1, |events| {
            events[0].created_at = now - Duration::days(7);
            events[1].created_at = now - Duration::days(7) - Duration::seconds(1);
        });
        assert_eq!(store.count_within(1, now - Duration::days(7)), 1);
    }
}
