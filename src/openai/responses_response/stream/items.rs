//! Responses 流 output item 生命周期：文本 / 推理 / 工具调用 item 的打开与收尾事件（自 stream.rs 拆出，纯代码搬移）。
use serde_json::{Value, json};

use super::super::nonstream::{custom_input_from_json_text, new_id};
use super::{OpenItem, OpenKind, ResponsesStreamConverter, SINGLE_PART_INDEX};

impl ResponsesStreamConverter {
    pub(super) fn open_text(&mut self, index: i64) -> Vec<String> {
        let mut frames = self.ensure_created();
        let item_id = new_id("msg");
        let output_index = self.take_output_index();
        self.open.insert(
            index,
            OpenItem {
                output_index,
                item_id: item_id.clone(),
                kind: OpenKind::Text,
                buffer: String::new(),
            },
        );

        frames.push(self.event(
            "response.output_item.added",
            json!({
                "output_index": output_index,
                "item": {
                    "type": "message",
                    "id": item_id,
                    "status": "in_progress",
                    "role": "assistant",
                    "content": [],
                },
            }),
        ));
        frames.push(self.event(
            "response.content_part.added",
            json!({
                "item_id": item_id,
                "output_index": output_index,
                "content_index": SINGLE_PART_INDEX,
                "part": {"type": "output_text", "text": "", "annotations": []},
            }),
        ));
        frames
    }

    pub(super) fn open_reasoning(&mut self, index: i64) -> Vec<String> {
        let mut frames = self.ensure_created();
        let item_id = new_id("rs");
        let output_index = self.take_output_index();
        self.open.insert(
            index,
            OpenItem {
                output_index,
                item_id: item_id.clone(),
                kind: OpenKind::Reasoning,
                buffer: String::new(),
            },
        );

        frames.push(self.event(
            "response.output_item.added",
            json!({
                "output_index": output_index,
                "item": {"type": "reasoning", "id": item_id, "summary": []},
            }),
        ));
        frames.push(self.event(
            "response.reasoning_summary_part.added",
            json!({
                "item_id": item_id,
                "output_index": output_index,
                "summary_index": SINGLE_PART_INDEX,
                "part": {"type": "summary_text", "text": ""},
            }),
        ));
        frames
    }

    pub(super) fn open_tool_call(
        &mut self,
        index: i64,
        call_id: String,
        name: String,
    ) -> Vec<String> {
        let mut frames = self.ensure_created();
        let custom = self.custom_tools.contains(&name);
        let (name, namespace) = match self.namespaced.get(&name) {
            Some((ns, leaf)) => (leaf.clone(), Some(ns.clone())),
            None => (name, None),
        };
        let item_id = new_id(if custom { "ctc" } else { "fc" });
        let output_index = self.take_output_index();
        self.open.insert(
            index,
            OpenItem {
                output_index,
                item_id: item_id.clone(),
                kind: OpenKind::ToolCall {
                    call_id: call_id.clone(),
                    name: name.clone(),
                    namespace: namespace.clone(),
                    custom,
                },
                buffer: String::new(),
            },
        );

        let item = if custom {
            json!({
                "type": "custom_tool_call",
                "id": item_id,
                "call_id": call_id,
                "name": name,
                "input": "",
                "status": "in_progress",
            })
        } else {
            let mut item = json!({
                "type": "function_call",
                "id": item_id,
                "call_id": call_id,
                "name": name,
                "arguments": "",
                "status": "in_progress",
            });
            if let Some(ns) = &namespace {
                item["namespace"] = Value::String(ns.clone());
            }
            item
        };
        frames.push(self.event(
            "response.output_item.added",
            json!({"output_index": output_index, "item": item}),
        ));
        frames
    }

    /// 闭合某个上游 block 对应的 output item，下发其收尾事件
    pub(super) fn close_item(&mut self, index: i64) -> Vec<String> {
        let Some(item) = self.open.remove(&index) else {
            return Vec::new();
        };
        let OpenItem {
            output_index,
            item_id,
            kind,
            buffer,
        } = item;

        match kind {
            OpenKind::Text => {
                let done_item = json!({
                    "type": "message",
                    "id": item_id,
                    "status": "completed",
                    "role": "assistant",
                    "content": [{"type": "output_text", "text": buffer, "annotations": []}],
                });
                self.completed_items.push(done_item.clone());
                vec![
                    self.event(
                        "response.output_text.done",
                        json!({
                            "item_id": item_id,
                            "output_index": output_index,
                            "content_index": SINGLE_PART_INDEX,
                            "text": buffer,
                        }),
                    ),
                    self.event(
                        "response.content_part.done",
                        json!({
                            "item_id": item_id,
                            "output_index": output_index,
                            "content_index": SINGLE_PART_INDEX,
                            "part": {"type": "output_text", "text": buffer, "annotations": []},
                        }),
                    ),
                    self.event(
                        "response.output_item.done",
                        json!({"output_index": output_index, "item": done_item}),
                    ),
                ]
            }
            OpenKind::Reasoning => {
                let done_item = json!({
                    "type": "reasoning",
                    "id": item_id,
                    "summary": [{"type": "summary_text", "text": buffer}],
                });
                self.completed_items.push(done_item.clone());
                vec![
                    self.event(
                        "response.reasoning_summary_text.done",
                        json!({
                            "item_id": item_id,
                            "output_index": output_index,
                            "summary_index": SINGLE_PART_INDEX,
                            "text": buffer,
                        }),
                    ),
                    self.event(
                        "response.reasoning_summary_part.done",
                        json!({
                            "item_id": item_id,
                            "output_index": output_index,
                            "summary_index": SINGLE_PART_INDEX,
                            "part": {"type": "summary_text", "text": buffer},
                        }),
                    ),
                    self.event(
                        "response.output_item.done",
                        json!({"output_index": output_index, "item": done_item}),
                    ),
                ]
            }
            OpenKind::ToolCall {
                call_id,
                name,
                custom: true,
                ..
            } => {
                let input = custom_input_from_json_text(&buffer);
                let done_item = json!({
                    "type": "custom_tool_call",
                    "id": item_id,
                    "call_id": call_id,
                    "name": name,
                    "input": input,
                    "status": "completed",
                });
                self.completed_items.push(done_item.clone());
                let mut frames = Vec::new();
                // 客户端只在 done 时用完整 input，delta 仅供界面回显；空 input 不必发
                if !input.is_empty() {
                    frames.push(self.event(
                        "response.custom_tool_call_input.delta",
                        json!({
                            "item_id": item_id,
                            "output_index": output_index,
                            "delta": input,
                        }),
                    ));
                }
                frames.push(self.event(
                    "response.custom_tool_call_input.done",
                    json!({
                        "item_id": item_id,
                        "output_index": output_index,
                        "input": input,
                    }),
                ));
                frames.push(self.event(
                    "response.output_item.done",
                    json!({"output_index": output_index, "item": done_item}),
                ));
                frames
            }
            OpenKind::ToolCall {
                call_id,
                name,
                namespace,
                custom: false,
            } => {
                // 无参工具的 arguments 必须是合法 JSON，空串会让客户端解析失败
                let arguments = if buffer.trim().is_empty() {
                    "{}".to_string()
                } else {
                    buffer
                };
                let mut done_item = json!({
                    "type": "function_call",
                    "id": item_id,
                    "call_id": call_id,
                    "name": name,
                    "arguments": arguments,
                    "status": "completed",
                });
                if let Some(ns) = namespace {
                    done_item["namespace"] = Value::String(ns);
                }
                self.completed_items.push(done_item.clone());
                vec![
                    self.event(
                        "response.function_call_arguments.done",
                        json!({
                            "item_id": item_id,
                            "output_index": output_index,
                            "arguments": arguments,
                        }),
                    ),
                    self.event(
                        "response.output_item.done",
                        json!({"output_index": output_index, "item": done_item}),
                    ),
                ]
            }
        }
    }
}
