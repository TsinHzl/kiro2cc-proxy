// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 内存日志捕获层 — 将 tracing 事件存入 Arc ring buffer 并通过 broadcast 广播
//!
//! 性能与内存加固：
//! - ring buffer 与 broadcast 均存 `Arc<LogEntry>`，`snapshot()` 仅做指针计数递增（0 字符串拷贝），
//!   消除全进程 tracing STW 停顿；
//! - `level` / `target` 使用 `&'static str`，消除每条日志 2 次热路径堆分配；
//! - 无订阅者时跳过 broadcast 发送；
//! - 增加总字节预算上限（`MAX_TOTAL_BYTES = 32 MiB`），与条数双重约束防 OOM。

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::Arc;

use parking_lot::Mutex;
use serde::Serialize;
use tokio::sync::broadcast;
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;

const BROADCAST_CAPACITY: usize = 256;

/// ring buffer 初始预分配条数。
const INITIAL_PREALLOC: usize = 1024;

/// 捕获层单条日志消息的字节上限。
const MAX_MESSAGE_BYTES: usize = 16 * 1024;

/// 捕获层总内存字节预算上限（32 MiB），防止高容量 + 大 DEBUG 日志触发容器 OOM
const MAX_TOTAL_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Serialize)]
pub struct LogEntry {
    pub timestamp: String,
    pub level: &'static str,
    pub target: &'static str,
    pub message: String,
}

impl LogEntry {
    #[inline]
    fn approx_bytes(&self) -> usize {
        self.timestamp.capacity() + self.message.capacity() + std::mem::size_of::<Self>()
    }
}

struct RingState {
    entries: VecDeque<Arc<LogEntry>>,
    total_bytes: usize,
}

impl RingState {
    fn new(capacity: usize) -> Self {
        Self {
            entries: VecDeque::with_capacity(capacity.min(INITIAL_PREALLOC)),
            total_bytes: 0,
        }
    }

    fn push(&mut self, entry: Arc<LogEntry>, capacity: usize) {
        if capacity == 0 {
            return;
        }
        let entry_bytes = entry.approx_bytes();
        while self.entries.len() >= capacity
            || (!self.entries.is_empty() && self.total_bytes + entry_bytes > MAX_TOTAL_BYTES)
        {
            if let Some(evicted) = self.entries.pop_front() {
                self.total_bytes = self.total_bytes.saturating_sub(evicted.approx_bytes());
            }
        }
        self.total_bytes += entry_bytes;
        self.entries.push_back(entry);
    }
}

pub struct LogCapture {
    ring_buffer: Arc<Mutex<RingState>>,
    sender: broadcast::Sender<Arc<LogEntry>>,
    capacity: usize,
}

impl LogCapture {
    pub fn new(capacity: usize) -> Self {
        let (sender, _) = broadcast::channel(BROADCAST_CAPACITY);
        Self {
            ring_buffer: Arc::new(Mutex::new(RingState::new(capacity))),
            sender,
            capacity,
        }
    }

    pub fn as_layer(&self) -> LogCaptureLayer {
        LogCaptureLayer {
            ring_buffer: self.ring_buffer.clone(),
            sender: self.sender.clone(),
            capacity: self.capacity,
        }
    }

    /// 返回当前 ring buffer 快照（按连续切片批量克隆 Arc 指针，零字符串拷贝）
    pub fn snapshot(&self) -> Vec<Arc<LogEntry>> {
        let state = self.ring_buffer.lock();
        let (a, b) = state.entries.as_slices();
        let mut out = Vec::with_capacity(a.len() + b.len());
        out.extend_from_slice(a);
        out.extend_from_slice(b);
        out
    }

    /// 返回 ring buffer 中最新的至多 `limit` 条（按时间从旧到新，仅克隆 Arc 指针）
    pub fn snapshot_tail(&self, limit: usize) -> Vec<Arc<LogEntry>> {
        if limit == 0 {
            return Vec::new();
        }
        let buf = self.ring_buffer.lock();
        let skip = buf.entries.len().saturating_sub(limit);
        buf.entries.iter().skip(skip).map(Arc::clone).collect()
    }

    /// 订阅后续新事件（返回 broadcast::Receiver）
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<LogEntry>> {
        self.sender.subscribe()
    }

    #[cfg(test)]
    pub fn push_for_test(&self, entry: LogEntry) {
        self.ring_buffer.lock().push(Arc::new(entry), self.capacity);
    }
}

pub struct LogCaptureLayer {
    ring_buffer: Arc<Mutex<RingState>>,
    sender: broadcast::Sender<Arc<LogEntry>>,
    capacity: usize,
}

impl<S: Subscriber> Layer<S> for LogCaptureLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        if self.capacity == 0 && self.sender.receiver_count() == 0 {
            return;
        }
        let metadata = event.metadata();
        let level = match *metadata.level() {
            Level::TRACE => "TRACE",
            Level::DEBUG => "DEBUG",
            Level::INFO => "INFO",
            Level::WARN => "WARN",
            Level::ERROR => "ERROR",
        };

        let mut message = String::with_capacity(128);
        event.record(&mut MessageVisitor(&mut message));
        truncate_message(&mut message);

        let entry = Arc::new(LogEntry {
            timestamp: chrono::Utc::now()
                .format("%Y-%m-%dT%H:%M:%S%.3fZ")
                .to_string(),
            level,
            target: metadata.target(),
            message,
        });

        if self.capacity > 0 {
            let mut state = self.ring_buffer.lock();
            state.push(Arc::clone(&entry), self.capacity);
        }

        if self.sender.receiver_count() > 0 {
            let _ = self.sender.send(entry);
        }
    }
}

/// 超过 `MAX_MESSAGE_BYTES` 的消息截断到最近的字符边界，并附上被截掉的字节数
fn truncate_message(message: &mut String) {
    if message.len() <= MAX_MESSAGE_BYTES {
        return;
    }
    let total = message.len();
    let mut end = MAX_MESSAGE_BYTES;
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    message.truncate(end);
    let _ = write!(message, "…[已截断 {} 字节]", total - end);
    message.shrink_to_fit();
}

struct MessageVisitor<'a>(&'a mut String);

impl<'a> tracing::field::Visit for MessageVisitor<'a> {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.0.push_str(value);
        } else {
            if !self.0.is_empty() {
                self.0.push(' ');
            }
            self.0.push_str(field.name());
            self.0.push('=');
            self.0.push_str(value);
        }
    }

    fn record_i64(&mut self, field: &tracing::field::Field, value: i64) {
        if !self.0.is_empty() {
            self.0.push(' ');
        }
        let _ = write!(self.0, "{}={value}", field.name());
    }

    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        if !self.0.is_empty() {
            self.0.push(' ');
        }
        let _ = write!(self.0, "{}={value}", field.name());
    }

    fn record_bool(&mut self, field: &tracing::field::Field, value: bool) {
        if !self.0.is_empty() {
            self.0.push(' ');
        }
        let _ = write!(self.0, "{}={value}", field.name());
    }

    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let start = self.0.len();
            let _ = write!(self.0, "{value:?}");
            // 去掉 Debug 输出的外层引号（字符串类型会被加引号）
            let added = &self.0[start..];
            if added.len() >= 2 && added.starts_with('"') && added.ends_with('"') {
                self.0.pop();
                self.0.remove(start);
            }
        } else {
            if !self.0.is_empty() {
                self.0.push(' ');
            }
            let _ = write!(self.0, "{}={value:?}", field.name());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(n: usize) -> LogEntry {
        LogEntry {
            timestamp: format!("t{n}"),
            level: "INFO",
            target: "t",
            message: format!("m{n}"),
        }
    }

    fn filled(capacity: usize, count: usize) -> LogCapture {
        let cap = LogCapture::new(capacity);
        for n in 0..count {
            cap.push_for_test(entry(n));
        }
        cap
    }

    #[test]
    fn ring_charges_retained_string_capacity() {
        let mut log = entry(0);
        log.timestamp.reserve(250);
        log.message.reserve(8000);
        let expected =
            std::mem::size_of::<LogEntry>() + log.timestamp.capacity() + log.message.capacity();
        let mut ring = RingState::new(1);
        ring.push(Arc::new(log), 1);
        assert_eq!(ring.total_bytes, expected);
    }

    #[test]
    fn snapshot_tail_returns_latest_in_order() {
        let cap = filled(100, 10);
        let tail = cap.snapshot_tail(3);
        let msgs: Vec<_> = tail.iter().map(|e| e.message.as_str()).collect();
        assert_eq!(msgs, ["m7", "m8", "m9"]);
    }

    #[test]
    fn zero_capacity_stores_nothing() {
        let cap = filled(0, 5);
        assert!(cap.snapshot().is_empty());
    }

    #[test]
    fn truncate_message_keeps_short_and_cuts_long_on_char_boundary() {
        let mut short = "abc".to_string();
        truncate_message(&mut short);
        assert_eq!(short, "abc");

        // 多字节字符横跨上限：不能切在字符中间，也不能 panic
        let mut long = "日".repeat(MAX_MESSAGE_BYTES);
        let total = long.len();
        truncate_message(&mut long);
        assert_eq!(long.capacity(), long.len());
        let kept = long.split('…').next().unwrap();
        assert!(kept.len() <= MAX_MESSAGE_BYTES);
        assert!(kept.chars().all(|c| c == '日'));
        assert!(long.ends_with(&format!("…[已截断 {} 字节]", total - kept.len())));
    }

    #[test]
    fn new_does_not_preallocate_full_capacity() {
        let cap = LogCapture::new(100_000);
        assert!(cap.ring_buffer.lock().entries.capacity() < 100_000);
    }

    #[test]
    fn snapshot_tail_limit_larger_than_len_returns_all() {
        let cap = filled(100, 4);
        assert_eq!(cap.snapshot_tail(1000).len(), 4);
        assert_eq!(cap.snapshot_tail(0).len(), 0);
        assert_eq!(cap.snapshot().len(), 4);
    }
}
