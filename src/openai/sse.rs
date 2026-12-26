// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Anthropic SSE 增量解析器
//!
//! 把 [`crate::anthropic::stream`] 产出的字节流（格式为 `event: <name>\ndata: <json>\n\n`）
//! 重新解析为结构化事件，供 OpenAI 协议转换器消费。
//!
//! 之所以要"解析自己刚序列化的东西"：本模块是外挂适配器，不改动下游 handler 的实现，
//! 只能从其返回的 `Response` body 流入手。详见 design.md 决策 1。
//!
//! # 分帧要点
//!
//! - 以空行（`\n\n` 或 `\r\n\r\n`）为帧边界，跨 chunk 的半帧留在缓冲区等待后续字节
//! - 缓冲区按字节而非字符串维护，避免上游在 UTF-8 多字节序列中间切断 chunk 时 panic
//! - `event: ping` 是现有实现每 25s 注入的保活帧（`handlers.rs` 的 `create_ping_sse`），
//!   属常规行为，静默丢弃且**不记录日志**，否则长连接会话会持续产生噪声

use serde_json::Value;

/// 静默丢弃的事件名（不下发给客户端、不记录 WARN、不计入未识别事件）
const SILENT_EVENTS: &[&str] = &["ping"];

/// 缓冲区上限：超过即判定上游未按协议分帧，丢弃残余以防内存无界增长
///
/// 正常单帧远小于此值（最大的 `message_start` 也只有几 KB）。仅当下游 SSE 序列化出现
/// 缺失 `\n\n` 边界的 bug、或响应体被截断成一整块超长数据时才会触发。
const MAX_BUFFERED_BYTES: usize = 8 * 1024 * 1024;

/// 解析出的一个 SSE 单元
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SseItem {
    /// 一个具名事件及其 JSON 数据
    Event { name: String, data: Value },
    /// `data: [DONE]` 终止标记（Anthropic 侧一般不发，容错保留）
    Done,
}

/// Anthropic SSE 增量解析器
///
/// 用法：对每个到达的 body chunk 调用 [`SseParser::push`]，流结束后调用
/// [`SseParser::finish`] 收尾（处理缺少尾随空行的最后一帧）。
#[derive(Debug)]
pub(crate) struct SseParser {
    buf: Vec<u8>,
    /// 已发生的缓冲区溢出次数，用于让重复溢出仍可被追踪，而非发生一次后永久静默
    overflow_count: u64,
    /// 上个半帧超限，直到其空行边界之前均不得解析。
    discarding: bool,
    /// 本次/近期 push 是否遇到过 ping 保活帧（供 OpenAI SSE 层透传 `: keep-alive\n\n` 防止反代断连）
    saw_ping: bool,
    /// 单个未闭合帧的最大缓冲字节数
    max_buffered_bytes: usize,
}

impl Default for SseParser {
    fn default() -> Self {
        Self {
            buf: Vec::new(),
            overflow_count: 0,
            discarding: false,
            saw_ping: false,
            max_buffered_bytes: MAX_BUFFERED_BYTES,
        }
    }
}

impl SseParser {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 自定义单帧缓冲上限（用于图片 base64 等大帧场景），其余解析行为与 [`Self::new`] 完全一致。
    pub(crate) fn new_with_max_buffer(max_buffered_bytes: usize) -> Self {
        Self {
            max_buffered_bytes,
            ..Self::default()
        }
    }

    /// 消费并返回自上次调用以来是否观察到 ping 保活帧
    pub(crate) fn take_ping_seen(&mut self) -> bool {
        std::mem::replace(&mut self.saw_ping, false)
    }

    /// 喂入一段字节，返回本次可完整解析出的所有事件（可能为空）
    ///
    /// 采用单遍游标扫描（O(N)）：
    /// - 当残余缓冲为空时直接在 `chunk` 切片上零拷贝解析，仅把末尾未完半帧拷入 `self.buf`；
    /// - 当残余缓冲非空时整体 `extend_from_slice` 后用游标前进，循环末尾最多 `drain` 一次，
    ///   消除每帧一次双遍扫描 + `to_vec()` + `drain()` 的 O(K*N) 开销。
    pub(crate) fn push(&mut self, chunk: &[u8]) -> Vec<SseItem> {
        let mut items = Vec::new();
        // 上次 push 已经扫描完整个 buf，只有末尾至多 3 字节可能与新数据拼成分隔符。
        let mut scan = self.buf.len().saturating_sub(3);
        let mut consumed = 0;
        let borrowed_chunk = self.buf.is_empty();
        let input = if borrowed_chunk {
            chunk
        } else {
            self.buf.extend_from_slice(chunk);
            &self.buf[..]
        };

        while let Some((end, next)) = find_frame_boundary(&input[scan..]) {
            let block = &input[consumed..scan + end];
            if !self.discarding {
                match parse_block(block) {
                    ParsedBlock::Item(item) => items.push(item),
                    ParsedBlock::Ping => self.saw_ping = true,
                    ParsedBlock::Ignore => {}
                }
            }
            self.discarding = false;
            consumed = scan + next;
            scan = consumed;
        }

        let tail = &input[consumed..];
        if !self.discarding && tail.len() > self.max_buffered_bytes {
            self.discarding = true;
            self.overflow_count += 1;
            if is_power_of_ten(self.overflow_count) {
                tracing::error!(
                    buffered = tail.len(),
                    limit = self.max_buffered_bytes,
                    overflow_count = self.overflow_count,
                    "SSE 缓冲区超限，跳过该帧直到下一个边界"
                );
            }
        }

        if self.discarding {
            // 保留可能跨 push 的 LF/CRLF 分隔符前缀。
            let suffix = [b"\r\n\r".as_slice(), b"\r\n", b"\r", b"\n"]
                .into_iter()
                .find(|prefix| tail.ends_with(prefix))
                .unwrap_or_default();
            self.buf.clear();
            self.buf.extend_from_slice(suffix);
        } else if borrowed_chunk {
            self.buf.extend_from_slice(&chunk[consumed..]);
        } else if consumed > 0 {
            self.buf.drain(..consumed);
        }
        items
    }

    /// 流结束时调用：把缓冲区里没有尾随空行的残余内容当作最后一帧处理
    pub(crate) fn finish(&mut self) -> Vec<SseItem> {
        let block = std::mem::take(&mut self.buf);
        if std::mem::take(&mut self.discarding) || block.is_empty() {
            return Vec::new();
        }
        match parse_block(&block) {
            ParsedBlock::Item(item) => vec![item],
            ParsedBlock::Ping => {
                self.saw_ping = true;
                Vec::new()
            }
            ParsedBlock::Ignore => Vec::new(),
        }
    }
}

/// 单遍定位下一个帧边界（`\n\n` 或 `\r\n\r\n`），遇首个命中立即返回 `(block_end, consumed)`
#[inline]
fn find_frame_boundary(buf: &[u8]) -> Option<(usize, usize)> {
    let len = buf.len();
    let mut pos = 0usize;
    while pos < len {
        let rel = buf[pos..].iter().position(|&b| b == b'\n')?;
        let i = pos + rel;
        // 命中 `\n\n`
        if i + 1 < len && buf[i + 1] == b'\n' {
            return Some((i, i + 2));
        }
        // 命中 `\r\n\r\n`（当前 `\n` 位于索引 i，前一个为 `\r`，后两个为 `\r\n`）
        if i >= 1
            && buf[i - 1] == b'\r'
            && i + 2 < len
            && buf[i + 1] == b'\r'
            && buf[i + 2] == b'\n'
        {
            return Some((i - 1, i + 3));
        }
        pos = i + 1;
    }
    None
}

enum ParsedBlock {
    Item(SseItem),
    Ping,
    Ignore,
}

/// 判断 n 是否为 10 的幂（1, 10, 100, 1000...），用于溢出日志限流
fn is_power_of_ten(n: u64) -> bool {
    if n == 0 {
        return false;
    }
    let mut n = n;
    while n.is_multiple_of(10) {
        n /= 10;
    }
    n == 1
}

/// 解析单帧文本为 [`ParsedBlock`]（单 `data:` 行零额外堆分配）
fn parse_block(block: &[u8]) -> ParsedBlock {
    let text = match std::str::from_utf8(block) {
        Ok(t) => t,
        Err(e) => {
            tracing::warn!(error = %e, "SSE 帧不是合法 UTF-8，已跳过");
            return ParsedBlock::Ignore;
        }
    };

    let mut event_name: &str = "";
    // 绝大多数 SSE 帧只有一行 data:，优先借用切片，遇到第二行才拼 String
    let mut first_data: Option<&str> = None;
    let mut multi_data: Option<String> = None;

    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with(':') {
            // 空行与注释行（`: comment`）忽略
            continue;
        }
        if let Some(rest) = line.strip_prefix("event:") {
            event_name = rest.trim();
        } else if let Some(rest) = line.strip_prefix("data:") {
            let payload = rest.strip_prefix(' ').unwrap_or(rest);
            if let Some(ref mut buf) = multi_data {
                buf.push('\n');
                buf.push_str(payload);
            } else if let Some(first) = first_data {
                let mut buf = String::with_capacity(first.len() + 1 + payload.len());
                buf.push_str(first);
                buf.push('\n');
                buf.push_str(payload);
                multi_data = Some(buf);
            } else {
                first_data = Some(payload);
            }
        }
        // id: / retry: 等其他字段当前链路不产生，忽略
    }

    if SILENT_EVENTS.contains(&event_name) {
        // ping 等保活帧：静默标记并丢弃，不记录日志
        return if event_name == "ping" {
            ParsedBlock::Ping
        } else {
            ParsedBlock::Ignore
        };
    }

    let data_text: &str = match (&multi_data, first_data) {
        (Some(s), _) => s.as_str(),
        (None, Some(s)) => s,
        (None, None) => {
            if !event_name.is_empty() {
                tracing::warn!(event = %event_name, "SSE 帧缺少 data 字段，已跳过");
            }
            return ParsedBlock::Ignore;
        }
    };

    if data_text.trim() == "[DONE]" {
        return ParsedBlock::Item(SseItem::Done);
    }

    match serde_json::from_str::<Value>(data_text) {
        Ok(data) => {
            // 无 event: 行时回退用 data.type 作为事件名（Anthropic 的 data 一律带 type）
            let name_str: &str = if event_name.is_empty() {
                data.get("type").and_then(Value::as_str).unwrap_or_default()
            } else {
                event_name
            };
            if SILENT_EVENTS.contains(&name_str) {
                return if name_str == "ping" {
                    ParsedBlock::Ping
                } else {
                    ParsedBlock::Ignore
                };
            }
            let name = name_str.to_string();
            ParsedBlock::Item(SseItem::Event { name, data })
        }
        Err(e) => {
            tracing::warn!(event = %event_name, error = %e, "SSE data 不是合法 JSON，已跳过");
            ParsedBlock::Ignore
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ev(name: &str, data: Value) -> SseItem {
        SseItem::Event {
            name: name.to_string(),
            data,
        }
    }

    #[test]
    fn parses_single_frame() {
        let mut p = SseParser::new();
        let items = p.push(b"event: message_start\ndata: {\"type\":\"message_start\"}\n\n");
        assert_eq!(
            items,
            vec![ev("message_start", json!({"type":"message_start"}))]
        );
    }

    #[test]
    fn parses_multiple_frames_in_one_chunk() {
        let mut p = SseParser::new();
        let items =
            p.push(b"event: a\ndata: {\"type\":\"a\"}\n\nevent: b\ndata: {\"type\":\"b\"}\n\n");
        assert_eq!(
            items,
            vec![ev("a", json!({"type":"a"})), ev("b", json!({"type":"b"}))]
        );
    }

    #[test]
    fn buffers_partial_frame_across_chunks() {
        let mut p = SseParser::new();
        // 第一段只到一半，不应产出任何事件
        assert!(p.push(b"event: message_start\ndata: {\"ty").is_empty());
        // 补齐后才产出
        let items = p.push(b"pe\":\"message_start\"}\n\n");
        assert_eq!(
            items,
            vec![ev("message_start", json!({"type":"message_start"}))]
        );
    }

    #[test]
    fn handles_utf8_split_across_chunks() {
        // "你好" 的 UTF-8 是 6 字节，在第 3 字节处切断
        let full = "event: x\ndata: {\"t\":\"你好\"}\n\n".as_bytes().to_vec();
        let cut = full.len() - 12;
        let mut p = SseParser::new();
        assert!(p.push(&full[..cut]).is_empty());
        let items = p.push(&full[cut..]);
        assert_eq!(items, vec![ev("x", json!({"t":"你好"}))]);
    }

    #[test]
    fn mixed_frames_and_ping_survive_every_cut() {
        let input =
            "event: a\ndata: \"你好\"\n\nevent: ping\r\ndata: {}\r\n\r\nevent: b\ndata: 2\n\n"
                .as_bytes();
        let expected = vec![ev("a", json!("你好")), ev("b", json!(2))];
        let mut p = SseParser::new();
        let items: Vec<_> = input.chunks(1).flat_map(|c| p.push(c)).collect();
        assert_eq!(items, expected);
        assert!(p.take_ping_seen());
        for cut in 0..=input.len() {
            let mut p = SseParser::new();
            let mut items = p.push(&input[..cut]);
            items.extend(p.push(&input[cut..]));
            assert_eq!(items, expected, "cut={cut}");
            assert!(p.take_ping_seen());
        }
    }

    #[test]
    fn custom_max_buffer_allows_larger_frame() {
        let payload = "A".repeat(9 * 1024 * 1024);
        let raw = format!("data: {{\"img\":\"{payload}\"}}\r\n\r\n");
        let raw = raw.as_bytes();

        // 模拟网络分块到达（每块 64KB）：9MB 帧的未闭合尾部会超过默认 8MB 上限触发丢弃
        let mut small = SseParser::new();
        let mut small_items = Vec::new();
        for chunk in raw.chunks(65_536) {
            small_items.extend(small.push(chunk));
        }
        small_items.extend(small.finish());
        assert!(small_items.is_empty());

        let mut large = SseParser::new_with_max_buffer(32 * 1024 * 1024);
        let mut items = Vec::new();
        for cut in raw.chunks(65_537) {
            items.extend(large.push(cut));
        }
        assert_eq!(items.len(), 1);
        match &items[0] {
            SseItem::Event { data, .. } => {
                assert_eq!(data["img"].as_str().map(str::len), Some(9 * 1024 * 1024));
            }
            SseItem::Done => panic!("expected Event"),
        }
    }

    #[test]
    fn oversized_partial_frame_resumes_only_after_actual_boundary() {
        let mut p = SseParser::new();
        assert!(p.push(&vec![b'x'; MAX_BUFFERED_BYTES + 1]).is_empty());
        assert!(p.push(b"event: fake\ndata: 1\r\n\r").is_empty());
        assert_eq!(
            p.push(b"\nevent: real\ndata: 2\n\n"),
            vec![ev("real", json!(2))]
        );
    }

    #[test]
    fn ping_is_dropped_silently() {
        let mut p = SseParser::new();
        let items = p.push(b"event: ping\ndata: {\"type\": \"ping\"}\n\n");
        assert!(items.is_empty(), "ping 必须被静默丢弃");
    }

    #[test]
    fn ping_between_real_frames_does_not_break_stream() {
        let mut p = SseParser::new();
        let items = p.push(
            b"event: a\ndata: {\"type\":\"a\"}\n\nevent: ping\ndata: {\"type\": \"ping\"}\n\nevent: b\ndata: {\"type\":\"b\"}\n\n",
        );
        assert_eq!(
            items,
            vec![ev("a", json!({"type":"a"})), ev("b", json!({"type":"b"}))]
        );
    }

    #[test]
    fn recognizes_done_marker() {
        let mut p = SseParser::new();
        assert_eq!(p.push(b"data: [DONE]\n\n"), vec![SseItem::Done]);
    }

    #[test]
    fn falls_back_to_data_type_when_event_line_missing() {
        let mut p = SseParser::new();
        let items = p.push(b"data: {\"type\":\"content_block_delta\"}\n\n");
        assert_eq!(
            items,
            vec![ev(
                "content_block_delta",
                json!({"type":"content_block_delta"})
            )]
        );
    }

    #[test]
    fn skips_malformed_json_without_breaking_stream() {
        let mut p = SseParser::new();
        let items =
            p.push(b"event: bad\ndata: {not json}\n\nevent: ok\ndata: {\"type\":\"ok\"}\n\n");
        assert_eq!(items, vec![ev("ok", json!({"type":"ok"}))]);
    }

    #[test]
    fn accepts_crlf_frame_boundary() {
        let mut p = SseParser::new();
        let items = p.push(b"event: a\r\ndata: {\"type\":\"a\"}\r\n\r\n");
        assert_eq!(items, vec![ev("a", json!({"type":"a"}))]);
    }

    #[test]
    fn finish_flushes_trailing_frame_without_blank_line() {
        let mut p = SseParser::new();
        assert!(p.push(b"event: a\ndata: {\"type\":\"a\"}").is_empty());
        assert_eq!(p.finish(), vec![ev("a", json!({"type":"a"}))]);
    }

    #[test]
    fn finish_on_empty_buffer_yields_nothing() {
        let mut p = SseParser::new();
        assert!(p.finish().is_empty());
    }

    #[test]
    fn unbounded_frameless_input_does_not_grow_buffer() {
        let mut p = SseParser::new();
        // 持续喂入不含帧边界的数据，缓冲区不得无界增长
        let chunk = vec![b'x'; 1024 * 1024];
        for _ in 0..20 {
            assert!(p.push(&chunk).is_empty());
            // 每次 push 返回时缓冲区必已收敛到上限内（超限即在本次调用中清空）
            assert!(
                p.buf.len() <= MAX_BUFFERED_BYTES,
                "缓冲区超出上限：{}",
                p.buf.len()
            );
        }
        // 丢弃残余后仍能解析后续正常分帧的数据
        let items = p.push(b"\n\nevent: a\ndata: {\"type\":\"a\"}\n\n");
        assert_eq!(items, vec![ev("a", json!({"type":"a"}))]);
    }

    #[test]
    fn oversized_tail_after_valid_frame_is_dropped() {
        let mut p = SseParser::new();
        // 单次喂入：合法帧 + 超限的无边界尾部。合法帧要正常产出，尾部要被丢弃
        let mut chunk = b"event: a\ndata: {\"type\":\"a\"}\n\n".to_vec();
        chunk.extend(std::iter::repeat_n(b'x', MAX_BUFFERED_BYTES + 1));
        let items = p.push(&chunk);
        assert_eq!(items, vec![ev("a", json!({"type":"a"}))]);
        assert!(p.buf.is_empty(), "超限尾部应在本次 push 内即被丢弃");
    }
}
