//! 流式还原：占位符可能被切在相邻 delta 之间，按 content block 缓冲「可能是占位符开头」的尾部。
//! 覆盖 text_delta / thinking_delta / input_json_delta；block 结束时冲刷剩余缓冲。

use std::collections::HashMap;

use serde_json::{Value, json};

use super::{Engine, MAX_PLACEHOLDER_LEN, engine};
use crate::anthropic::SseEvent;

struct Held {
    kind: &'static str,
    field: &'static str,
    tail: String,
}

pub(crate) struct StreamRestorer<'e> {
    engine: &'e Engine,
    held: HashMap<i64, Held>,
}

fn delta_kind(t: &str) -> Option<(&'static str, &'static str)> {
    match t {
        "text_delta" => Some(("text_delta", "text")),
        "thinking_delta" => Some(("thinking_delta", "thinking")),
        "input_json_delta" => Some(("input_json_delta", "partial_json")),
        _ => None,
    }
}

/// 末尾可能是占位符开头的字节数；调用方据此把这段留到下一个 delta
fn held_tail_len(s: &str) -> usize {
    if let Some(p) = s.rfind("{{") {
        let tail = &s[p..];
        if tail.len() < MAX_PLACEHOLDER_LEN && !tail[2..].contains("}}") {
            return tail.len();
        }
    }
    usize::from(s.ends_with('{'))
}

impl<'e> StreamRestorer<'e> {
    pub(crate) fn new(engine: &'e Engine) -> Self {
        Self {
            engine,
            held: HashMap::new(),
        }
    }

    fn restore(&self, kind: &str, text: &str) -> String {
        let out = if kind == "input_json_delta" {
            self.engine.restore_json_fragment(text)
        } else {
            self.engine.restore_text(text)
        };
        out.into_owned()
    }

    pub(crate) fn process(&mut self, events: Vec<SseEvent>) -> Vec<SseEvent> {
        let mut out = Vec::with_capacity(events.len());
        for mut ev in events {
            let index = ev.data["index"].as_i64();
            match (ev.event.as_str(), index) {
                ("content_block_delta", Some(i)) => {
                    if self.restore_delta(i, &mut ev.data) {
                        out.push(ev);
                    }
                }
                ("content_block_stop", Some(i)) => {
                    if let Some(h) = self.held.remove(&i) {
                        out.push(self.delta_event(i, &h, &h.tail));
                    }
                    out.push(ev);
                }
                _ => out.push(ev),
            }
        }
        out
    }

    /// 返回 false 表示本 delta 全部被缓冲，应丢弃该事件
    fn restore_delta(&mut self, index: i64, data: &mut Value) -> bool {
        let Some((kind, field)) = data["delta"]["type"].as_str().and_then(delta_kind) else {
            return true;
        };
        let incoming = data["delta"][field].as_str().unwrap_or("");
        let mut combined = self.held.remove(&index).map(|h| h.tail).unwrap_or_default();
        combined.push_str(incoming);
        let keep = held_tail_len(&combined);
        let tail = combined.split_off(combined.len() - keep);
        if !tail.is_empty() {
            self.held.insert(index, Held { kind, field, tail });
        }
        if combined.is_empty() {
            return false;
        }
        data["delta"][field] = Value::String(self.restore(kind, &combined));
        true
    }

    fn delta_event(&self, index: i64, h: &Held, text: &str) -> SseEvent {
        SseEvent::new(
            "content_block_delta",
            json!({
                "type": "content_block_delta",
                "index": index,
                "delta": {"type": h.kind, (h.field): self.restore(h.kind, text)}
            }),
        )
    }
}

impl StreamRestorer<'static> {
    /// 由请求入口脱敏时的 Scope 快照决定，而非流构造时再读全局开关
    pub(crate) fn from_scope(scope: crate::redact::Scope) -> Option<Self> {
        scope.any().then(engine).flatten().map(Self::new)
    }
}
