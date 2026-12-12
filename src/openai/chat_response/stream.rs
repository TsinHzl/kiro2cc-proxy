// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 流式部分：Anthropic SSE → OpenAI `chat.completion.chunk` SSE 转换状态机

use serde::Serialize;
use serde_json::{Map, Value};

use super::nonstream::{convert_usage, map_finish_reason, new_completion_id, unix_now};

/// Anthropic `content_block_delta` 中允许透传的 `delta.type` 白名单
///
/// **必须按 `delta.type` 过滤，而不是"落在 thinking 块上的 delta 都算推理增量"**：
/// `src/anthropic/stream.rs` 会在 thinking 块的 `content_block_stop` 之前注入一个
/// `signature_delta`，其内容是为通过下游检测伪造的 ≥100 字符无语义串。若按块类型
/// 归类，这串签名会被拼进 `reasoning_content` 变成乱码。
pub(crate) const TEXT_DELTA: &str = "text_delta";
pub(crate) const THINKING_DELTA: &str = "thinking_delta";
pub(crate) const INPUT_JSON_DELTA: &str = "input_json_delta";
/// 常规注入、无需留痕的 delta 类型（丢弃且不记 WARN，避免每轮 thinking 产生噪声）
pub(crate) const SIGNATURE_DELTA: &str = "signature_delta";

/// 打开中的工具调用块状态：追踪是否收到过参数增量，无参工具在闭合时补发 `"{}"`
struct ToolBlockState {
    tool_index: usize,
    has_args: bool,
}

///
/// 逐事件喂入 [`ChatStreamConverter::on_event`]，返回若干条待下发的 SSE 帧文本
/// （已含 `data: ` 前缀与结尾空行）。上游流结束后调用 [`ChatStreamConverter::finish`]
/// 补齐收尾帧，保证即使上游中途断开也不会缺 `[DONE]`。
pub(crate) struct ChatStreamConverter {
    id: String,
    created: i64,
    /// 客户端请求的原始模型名
    model: String,
    include_usage: bool,
    role_sent: bool,
    interrupted_tool: bool,
    done_sent: bool,
    /// Anthropic block index → OpenAI tool_calls 状态
    tool_blocks: std::collections::HashMap<i64, ToolBlockState>,
    next_tool_index: usize,
    finish_reason: &'static str,
    /// 合并 `message_start.message.usage` 与 `message_delta.usage` 后的原始 Anthropic usage
    raw_usage: Option<Map<String, Value>>,
    usage: Option<Value>,
}

impl ChatStreamConverter {
    pub(crate) fn new(client_model: &str, include_usage: bool) -> Self {
        Self {
            id: new_completion_id(),
            created: unix_now(),
            model: client_model.to_string(),
            include_usage,
            role_sent: false,
            interrupted_tool: false,
            done_sent: false,
            tool_blocks: std::collections::HashMap::new(),
            next_tool_index: 0,
            finish_reason: "stop",
            raw_usage: None,
            usage: None,
        }
    }

    /// 合并 Anthropic `usage` 字段（`message_start` 提供 input/cache，`message_delta` 更新 output）
    fn merge_usage(&mut self, incoming: &Value) {
        let Some(obj) = incoming.as_object() else {
            return;
        };
        let acc = self.raw_usage.get_or_insert_with(Map::new);
        for (k, v) in obj {
            acc.insert(k.clone(), v.clone());
        }
        let merged = Value::Object(acc.clone());
        self.usage = Some(convert_usage(Some(&merged)));
    }

    /// 处理一个上游事件，返回待下发的 SSE 帧
    pub(crate) fn on_event(&mut self, name: &str, data: &Value) -> Vec<String> {
        if self.done_sent {
            return Vec::new();
        }
        match name {
            "message_start" => {
                if let Some(usage) = data.get("message").and_then(|m| m.get("usage")) {
                    self.merge_usage(usage);
                }
                self.ensure_role_frame()
            }
            "content_block_start" => self.on_block_start(data),
            "content_block_delta" => self.on_block_delta(data),
            "content_block_stop" => self.on_block_stop(data),
            "message_delta" => {
                if let Some(reason) = data
                    .get("delta")
                    .and_then(|d| d.get("stop_reason"))
                    .and_then(Value::as_str)
                {
                    self.finish_reason = map_finish_reason(Some(reason));
                }
                if let Some(usage) = data.get("usage") {
                    self.merge_usage(usage);
                }
                Vec::new()
            }
            "message_stop" => self.finish(),
            "error" => self.on_error(data),
            other => {
                tracing::warn!(event = %other, "未识别的上游 SSE 事件，已跳过");
                Vec::new()
            }
        }
    }

    /// 闭合工具调用块：若整个块未收到任何 `input_json_delta`（无参工具），补发 `"{}"`
    /// 避免 OpenAI 客户端拼接出空串 `""` 后 `JSON.parse("")` 报错。
    fn on_block_stop(&mut self, data: &Value) -> Vec<String> {
        let block_index = data.get("index").and_then(Value::as_i64).unwrap_or(0);
        if let Some(state) = self.tool_blocks.remove(&block_index)
            && !state.has_args
        {
            return vec![self.frame_tool_args_delta(state.tool_index, "{}")];
        }
        Vec::new()
    }

    /// 上游流结束时收尾：发送 finish_reason 帧、可选 usage 帧与 `[DONE]`
    pub(crate) fn finish(&mut self) -> Vec<String> {
        let mut frames = Vec::new();
        if self.done_sent {
            return frames;
        }
        // 极端情况下上游一个内容块都没给，仍要让客户端看到合法的 chunk 序列
        frames.extend(self.ensure_role_frame());

        if self.interrupted_tool || !self.tool_blocks.is_empty() {
            frames.extend(self.on_error(&serde_json::json!({"error": {
                "type": "overloaded_error",
                "message": "Upstream ended a tool call before completion. Please retry."
            }})));
            return frames;
        }
        frames.push(self.frame_finish(self.finish_reason));

        if self.include_usage {
            let usage = self.usage.clone().unwrap_or_else(|| convert_usage(None));
            frames.push(self.frame_with_usage(&usage));
        }

        self.done_sent = true;
        frames.push("data: [DONE]\n\n".to_string());
        frames
    }

    /// 流式过程中上游报错：下发一个错误帧后终止，不静默结束
    fn on_error(&mut self, data: &Value) -> Vec<String> {
        // 已收尾过就不再补帧：否则会下发第二个 `[DONE]`
        if self.done_sent {
            return Vec::new();
        }
        let (message, error_type, code) = crate::openai::error::extract_stream_error(data);
        tracing::warn!(error_type = %error_type, "上游流式响应报错，已下发错误帧并终止");

        let mut frames = vec![format!(
            "data: {}\n\n",
            crate::openai::error::error_body(error_type, message, code)
        )];
        self.done_sent = true;
        frames.push("data: [DONE]\n\n".to_string());
        frames
    }

    /// 首帧必须携带 `delta.role`
    fn ensure_role_frame(&mut self) -> Vec<String> {
        if self.role_sent {
            return Vec::new();
        }
        self.role_sent = true;
        #[derive(Serialize)]
        struct RoleDelta {
            role: &'static str,
            content: &'static str,
        }
        vec![self.serialize_single_choice(
            &RoleDelta {
                role: "assistant",
                content: "",
            },
            None,
        )]
    }

    fn on_block_start(&mut self, data: &Value) -> Vec<String> {
        let block_index = data.get("index").and_then(Value::as_i64).unwrap_or(0);
        if self.tool_blocks.remove(&block_index).is_some() {
            // 已经下发的工具首帧无法撤回，禁止客户端执行这轮未完整闭合的调用。
            self.interrupted_tool = true;
        }
        let block = match data.get("content_block") {
            Some(b) => b,
            None => return Vec::new(),
        };
        if block.get("type").and_then(Value::as_str) != Some("tool_use") {
            // text / thinking 块的开始不产生 OpenAI 帧，增量到来时再下发
            return Vec::new();
        }

        let (Some(id), Some(name)) = (
            block
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty()),
            block
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty()),
        ) else {
            tracing::warn!("流式 tool_use 块缺少 id 或 name，已跳过");
            return Vec::new();
        };

        let tool_index = self.next_tool_index;
        self.next_tool_index += 1;
        self.tool_blocks.insert(
            block_index,
            ToolBlockState {
                tool_index,
                has_args: false,
            },
        );

        let mut frames = self.ensure_role_frame();
        #[derive(Serialize)]
        struct ToolStartFn<'a> {
            name: &'a str,
            arguments: &'static str,
        }
        #[derive(Serialize)]
        struct ToolStartItem<'a> {
            index: usize,
            id: &'a str,
            #[serde(rename = "type")]
            kind: &'static str,
            function: ToolStartFn<'a>,
        }
        #[derive(Serialize)]
        struct ToolStartDelta<'a> {
            tool_calls: [ToolStartItem<'a>; 1],
        }
        frames.push(self.serialize_single_choice(
            &ToolStartDelta {
                tool_calls: [ToolStartItem {
                    index: tool_index,
                    id,
                    kind: "function",
                    function: ToolStartFn {
                        name,
                        arguments: "",
                    },
                }],
            },
            None,
        ));
        frames
    }

    fn on_block_delta(&mut self, data: &Value) -> Vec<String> {
        let delta = match data.get("delta") {
            Some(d) => d,
            None => return Vec::new(),
        };
        let delta_type = delta
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();

        match delta_type {
            TEXT_DELTA => {
                let text = delta
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if text.is_empty() {
                    return Vec::new();
                }
                let mut frames = self.ensure_role_frame();
                #[derive(Serialize)]
                struct ContentDelta<'a> {
                    content: &'a str,
                }
                frames.push(self.serialize_single_choice(&ContentDelta { content: text }, None));
                frames
            }
            THINKING_DELTA => {
                let text = delta
                    .get("thinking")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if text.is_empty() {
                    return Vec::new();
                }
                let mut frames = self.ensure_role_frame();
                #[derive(Serialize)]
                struct ReasoningDelta<'a> {
                    reasoning_content: &'a str,
                }
                frames.push(self.serialize_single_choice(
                    &ReasoningDelta {
                        reasoning_content: text,
                    },
                    None,
                ));
                frames
            }
            INPUT_JSON_DELTA => {
                let partial = delta
                    .get("partial_json")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if partial.is_empty() {
                    return Vec::new();
                }
                let block_index = data.get("index").and_then(Value::as_i64).unwrap_or(0);
                // 对应 tool_use 块的 start 因缺 id/name 被跳过时不会注册 index，这里也跳过，
                // 避免下发一条客户端从未见过 id/name 的孤儿 tool_call delta
                let Some(state) = self.tool_blocks.get_mut(&block_index) else {
                    return Vec::new();
                };
                state.has_args = true;
                let tool_index = state.tool_index;
                let mut frames = self.ensure_role_frame();
                frames.push(self.frame_tool_args_delta(tool_index, partial));
                frames
            }
            // 伪造签名：丢弃且不留痕（每个 thinking 块都会注入一次）
            SIGNATURE_DELTA => Vec::new(),
            other => {
                tracing::warn!(delta_type = %other, "未识别的 content_block_delta 类型，已跳过");
                Vec::new()
            }
        }
    }

    fn frame_tool_args_delta(&self, tool_index: usize, partial: &str) -> String {
        #[derive(Serialize)]
        struct ToolArgsFn<'a> {
            arguments: &'a str,
        }
        #[derive(Serialize)]
        struct ToolArgsItem<'a> {
            index: usize,
            function: ToolArgsFn<'a>,
        }
        #[derive(Serialize)]
        struct ToolArgsDelta<'a> {
            tool_calls: [ToolArgsItem<'a>; 1],
        }
        self.serialize_single_choice(
            &ToolArgsDelta {
                tool_calls: [ToolArgsItem {
                    index: tool_index,
                    function: ToolArgsFn { arguments: partial },
                }],
            },
            None,
        )
    }

    fn frame_finish(&self, finish_reason: &'static str) -> String {
        #[derive(Serialize)]
        struct EmptyDelta {}
        self.serialize_single_choice(&EmptyDelta {}, Some(finish_reason))
    }

    /// 强类型零中间 DOM 序列化单 choice chunk，消除每 token 的 `json!({})` BTreeMap 分配
    fn serialize_single_choice<D: Serialize>(
        &self,
        delta: &D,
        finish_reason: Option<&'static str>,
    ) -> String {
        #[derive(Serialize)]
        struct Choice<'a, D: Serialize> {
            index: u8,
            delta: &'a D,
            finish_reason: Option<&'static str>,
        }
        #[derive(Serialize)]
        struct Chunk<'a, D: Serialize> {
            id: &'a str,
            object: &'static str,
            created: i64,
            model: &'a str,
            choices: [Choice<'a, D>; 1],
        }
        let chunk = Chunk {
            id: &self.id,
            object: "chat.completion.chunk",
            created: self.created,
            model: &self.model,
            choices: [Choice {
                index: 0,
                delta,
                finish_reason,
            }],
        };
        let mut buf = Vec::with_capacity(192);
        buf.extend_from_slice(b"data: ");
        let _ = serde_json::to_writer(&mut buf, &chunk);
        buf.extend_from_slice(b"\n\n");
        // serde_json 输出必然是合法 UTF-8
        String::from_utf8(buf).unwrap_or_default()
    }

    fn frame_with_usage(&self, usage: &Value) -> String {
        #[derive(Serialize)]
        struct UsageChunk<'a> {
            id: &'a str,
            object: &'static str,
            created: i64,
            model: &'a str,
            choices: [(); 0],
            usage: &'a Value,
        }
        let chunk = UsageChunk {
            id: &self.id,
            object: "chat.completion.chunk",
            created: self.created,
            model: &self.model,
            choices: [],
            usage,
        };
        let mut buf = Vec::with_capacity(256);
        buf.extend_from_slice(b"data: ");
        let _ = serde_json::to_writer(&mut buf, &chunk);
        buf.extend_from_slice(b"\n\n");
        String::from_utf8(buf).unwrap_or_default()
    }
}
