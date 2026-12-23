// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Anthropic Messages ⇄ Codex Responses 翻译：请求转换、流式事件翻译器、非流式响应构建。

use std::collections::HashSet;

use axum::http::HeaderMap;
use serde_json::{Value, json};

use crate::anthropic::stream::{
    SseEvent, ThinkingTextRewriter, ThinkingTextStyle, strip_dim_markers, strip_rendered_thinking,
};

use super::convert::{
    data_uri, from_call_id, function_parameters, strip_billing_header, to_call_id,
};
use super::sse::{Translator, failure_message};
use super::upstream::{MAX_TOOLS, TokenUsage, normalize_effort};

/// 转换结果：上游请求体与回写客户端所需的上下文
pub struct Converted {
    pub body: Value,
    pub model: String,
    pub stream: bool,
    /// 客户端声明的会话标识（`metadata.user_id`）
    pub session_hint: Option<String>,
    /// 首条用户消息文本，用于没有会话标识时派生缓存键
    pub first_user_text: String,
}

fn text_of(block: &Value) -> &str {
    block["text"].as_str().unwrap_or_default()
}

fn content_blocks(content: &Value) -> Vec<Value> {
    match content {
        Value::String(text) => vec![json!({"type": "text", "text": text})],
        Value::Array(blocks) => blocks.clone(),
        _ => Vec::new(),
    }
}

/// 图片块 → data URI / URL
fn image_url(block: &Value) -> Option<String> {
    let source = &block["source"];
    match source["type"].as_str()? {
        "base64" => Some(data_uri(
            source["media_type"].as_str()?,
            source["data"].as_str()?,
        )),
        "url" => source["url"].as_str().map(str::to_string),
        _ => None,
    }
}

/// document 块（文本源）→ 文本
fn document_text(block: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(title) = block["title"].as_str().filter(|t| !t.is_empty()) {
        parts.push(format!("Document title: {title}"));
    }
    if let Some(context) = block["context"].as_str().filter(|t| !t.is_empty()) {
        parts.push(format!("Document context: {context}"));
    }
    if let Some(data) = block["source"]["data"].as_str() {
        parts.push(data.to_string());
    }
    parts.join("\n\n")
}

/// tool_result 的文本输出与其中的图片
fn tool_result_parts(block: &Value) -> (String, Vec<String>) {
    match &block["content"] {
        Value::String(text) => (text.clone(), Vec::new()),
        Value::Array(parts) => {
            let mut texts = Vec::new();
            let mut images = Vec::new();
            for part in parts {
                match part["type"].as_str() {
                    Some("text") if !text_of(part).is_empty() => {
                        texts.push(text_of(part).to_string())
                    }
                    Some("document") => texts.push(document_text(part)),
                    Some("image") => images.extend(image_url(part)),
                    _ => {}
                }
            }
            (texts.join("\n"), images)
        }
        _ => (String::new(), Vec::new()),
    }
}

const IMAGE_MOVED_MARKER: &str = "[Tool output image moved to the following user message]";

fn user_items(blocks: &[Value], input: &mut Vec<Value>) {
    let mut parts = Vec::new();
    for block in blocks {
        match block["type"].as_str() {
            Some("text") => parts.push(json!({"type": "input_text", "text": text_of(block)})),
            Some("document") => {
                parts.push(json!({"type": "input_text", "text": document_text(block)}))
            }
            Some("image") => {
                if let Some(url) = image_url(block) {
                    parts.push(json!({"type": "input_image", "image_url": url}));
                }
            }
            Some("tool_result") => {
                let (mut output, images) = tool_result_parts(block);
                if output.is_empty() && !images.is_empty() {
                    output = IMAGE_MOVED_MARKER.to_string();
                }
                let call_id = to_call_id(block["tool_use_id"].as_str().unwrap_or_default());
                input.push(
                    json!({"type": "function_call_output", "call_id": call_id, "output": output}),
                );
                if !images.is_empty() {
                    let mut media = vec![json!({
                        "type": "input_text",
                        "text": format!("[Tool output image for call {call_id}]"),
                    })];
                    media.extend(
                        images
                            .into_iter()
                            .map(|url| json!({"type": "input_image", "image_url": url})),
                    );
                    input.push(json!({"type": "message", "role": "user", "content": media}));
                }
            }
            _ => {}
        }
    }
    if !parts.is_empty() {
        input.push(json!({"type": "message", "role": "user", "content": parts}));
    }
}

fn assistant_items(blocks: &[Value], input: &mut Vec<Value>) {
    let mut parts = Vec::new();
    let flush = |parts: &mut Vec<Value>, input: &mut Vec<Value>| {
        if !parts.is_empty() {
            input.push(
                json!({"type": "message", "role": "assistant", "content": std::mem::take(parts)}),
            );
        }
    };
    for block in blocks {
        match block["type"].as_str() {
            Some("text") => {
                // 思考文本化渲染出的思考块只给客户端看，不回传上游
                let text = text_of(block);
                let stripped = strip_rendered_thinking(text);
                let text = strip_dim_markers(&stripped);
                if !text.is_empty() {
                    parts.push(json!({"type": "output_text", "text": text}));
                }
            }
            Some("tool_use") => {
                flush(&mut parts, input);
                let arguments = if block["input"].is_null() {
                    "{}".to_string()
                } else {
                    block["input"].to_string()
                };
                input.push(json!({
                    "type": "function_call",
                    "call_id": to_call_id(block["id"].as_str().unwrap_or_default()),
                    "name": block["name"],
                    "arguments": arguments,
                }));
            }
            _ => {}
        }
    }
    flush(&mut parts, input);
}

/// Anthropic 服务端工具类型 → Codex hosted 工具
fn hosted_tool(tool: &Value) -> Option<Value> {
    let kind = tool["type"].as_str().unwrap_or_default();
    let is_search = kind.starts_with("web_search")
        || (kind.is_empty() && tool["name"] == "web_search" && tool.get("input_schema").is_none());
    if !is_search {
        return None;
    }
    let mut out = json!({"type": "web_search"});
    if let Some(location) = tool.get("user_location").filter(|v| !v.is_null()) {
        out["user_location"] = location.clone();
    }
    let mut filters = json!({});
    for key in ["allowed_domains", "blocked_domains"] {
        if let Some(domains) = tool
            .get(key)
            .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
        {
            filters[key] = domains.clone();
        }
    }
    if filters.as_object().is_some_and(|f| !f.is_empty()) {
        out["filters"] = filters;
    }
    Some(out)
}

/// 无上游等价物的服务端工具（代码执行、网页抓取等）
fn unsupported_server_tool(tool: &Value) -> bool {
    let kind = tool["type"].as_str().unwrap_or_default();
    [
        "code_execution",
        "web_fetch",
        "advisor",
        "tool_search_tool_regex",
        "tool_search_tool_bm25",
    ]
    .iter()
    .any(|family| {
        kind == *family
            || kind
                .strip_prefix(&format!("{family}_"))
                .is_some_and(|d| d.len() == 8 && d.bytes().all(|b| b.is_ascii_digit()))
    })
}

fn convert_tools(tools: &[Value]) -> Vec<Value> {
    tools
        .iter()
        .filter(|t| !unsupported_server_tool(t))
        .map(|tool| {
            hosted_tool(tool).unwrap_or_else(|| {
                let mut item = json!({
                    "type": "function",
                    "name": tool["name"],
                    "strict": false,
                    "parameters": function_parameters(tool.get("input_schema")),
                });
                if let Some(description) = tool["description"].as_str().filter(|d| !d.is_empty()) {
                    item["description"] = json!(description);
                }
                item
            })
        })
        .take(MAX_TOOLS)
        .collect()
}

fn convert_tool_choice(choice: &Value, tools: &[Value]) -> Option<Value> {
    match choice["type"].as_str()? {
        "auto" => Some(json!("auto")),
        "any" => Some(json!("required")),
        "none" => Some(json!("none")),
        "tool" => {
            let name = choice["name"].as_str().filter(|n| !n.is_empty())?;
            let hosted = tools
                .iter()
                .any(|t| t["name"] == name && hosted_tool(t).is_some());
            Some(if hosted {
                json!({"type": "allowed_tools", "mode": "required", "tools": [{"type": "web_search"}]})
            } else {
                json!({"type": "function", "name": name})
            })
        }
        _ => None,
    }
}

/// Anthropic Messages 请求 → Codex Responses 请求
pub fn convert_request(req: &Value, headers: &HeaderMap) -> Result<Converted, String> {
    let model = req["model"]
        .as_str()
        .filter(|m| !m.is_empty())
        .ok_or("model is required")?
        .to_string();
    let mut input = Vec::new();

    let system = match &req["system"] {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter(|b| b["type"] == "text")
            .map(text_of)
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => String::new(),
    };
    let system = strip_billing_header(&system);
    if !system.trim().is_empty() {
        input.push(json!({
            "type": "message",
            "role": "developer",
            "content": [{"type": "input_text", "text": system}],
        }));
    }

    let mut first_user_text = String::new();
    for message in req["messages"].as_array().ok_or("messages is required")? {
        let blocks = content_blocks(&message["content"]);
        match message["role"].as_str() {
            Some("user") => {
                if first_user_text.is_empty() {
                    first_user_text = blocks
                        .iter()
                        .filter(|b| b["type"] == "text")
                        .map(text_of)
                        .collect::<Vec<_>>()
                        .join("\n");
                }
                user_items(&blocks, &mut input);
            }
            Some("assistant") => assistant_items(&blocks, &mut input),
            Some("system" | "developer") => {
                let text = blocks
                    .iter()
                    .filter(|b| b["type"] == "text")
                    .map(text_of)
                    .collect::<Vec<_>>()
                    .join("\n\n");
                if !text.trim().is_empty() {
                    input.push(json!({
                        "type": "message",
                        "role": "developer",
                        "content": [{"type": "input_text", "text": text}],
                    }));
                }
            }
            other => return Err(format!("unsupported message role: {other:?}")),
        }
    }

    let effort = req["output_config"]["effort"]
        .as_str()
        .and_then(normalize_effort)
        .unwrap_or("high");
    let mut body = json!({
        "model": model,
        "input": input,
        "reasoning": {"effort": effort, "summary": "auto"},
    });
    let tools = req["tools"].as_array().cloned().unwrap_or_default();
    let converted_tools = convert_tools(&tools);
    if converted_tools.iter().any(|t| t["type"] == "web_search") {
        body["include"] = json!(["web_search_call.action.sources"]);
        // 只强制 Claude Code 的独立搜索子请求，普通对话仍由模型选择。
        if tools.len() == 1
            && req["tool_choice"].is_null()
            && req["messages"].as_array().is_some_and(|m| m.len() == 1)
            && first_user_text
                .strip_prefix("Perform a web search for the query: ")
                .is_some_and(|q| !q.trim().is_empty())
            && crate::anthropic::stream::is_claude_code_client(headers)
            && !crate::anthropic::wants_model_driven_search(headers)
        {
            body["tool_choice"] = json!("required");
        }
    }
    if !converted_tools.is_empty() {
        body["tools"] = json!(converted_tools);
        if let Some(choice) = convert_tool_choice(&req["tool_choice"], &tools) {
            body["tool_choice"] = choice;
        }
    }
    if req["speed"] == "fast" {
        body["service_tier"] = json!("priority");
    }

    Ok(Converted {
        body,
        model,
        stream: req["stream"].as_bool().unwrap_or(false),
        session_hint: req["metadata"]["user_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        first_user_text,
    })
}

fn stop_reason(response: &Value, has_tool_use: bool) -> &'static str {
    let max_tokens = response["status"] == "incomplete"
        && response["incomplete_details"]["reason"] == "max_output_tokens";
    if max_tokens {
        "max_tokens"
    } else if has_tool_use {
        "tool_use"
    } else {
        "end_turn"
    }
}

/// Responses 的 input_tokens 含缓存命中，Anthropic 的不含；这里扣掉缓存部分
fn anthropic_usage(usage: TokenUsage, searches: usize) -> Value {
    let mut value = json!({
        "input_tokens": usage.input.saturating_sub(usage.cached),
        "output_tokens": usage.output,
        "cache_read_input_tokens": usage.cached,
    });
    if searches > 0 {
        value["server_tool_use"] = json!({"web_search_requests": searches});
    }
    value
}

fn search_blocks(
    item: &Value,
    seen: &mut HashSet<String>,
    include_api_sources: bool,
) -> Option<[Value; 2]> {
    let action = &item["action"];
    if item["type"] != "web_search_call"
        || item["status"] != "completed"
        || action["type"] != "search"
    {
        return None;
    }
    let id = item["id"].as_str().filter(|id| !id.is_empty())?;
    if !seen.insert(id.to_owned()) {
        return None;
    }
    let id = format!("srvtoolu_{id}");
    let query = action["query"]
        .as_str()
        .filter(|q| !q.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            action["queries"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n")
        });
    let mut urls = HashSet::new();
    let mut content = Vec::new();
    for source in [&item["results"], &action["sources"]]
        .into_iter()
        .filter_map(Value::as_array)
        .flatten()
    {
        let Some(url) = source["url"].as_str() else {
            continue;
        };
        if !(url.starts_with("https://") || url.starts_with("http://")) || !urls.insert(url) {
            continue;
        }
        content.push(json!({
            "type": "web_search_result", "url": url,
            "title": source["title"].as_str().filter(|s| !s.is_empty()).unwrap_or(url),
            "encrypted_content": "", "page_age": null
        }));
    }
    let mut result = json!({"type":"web_search_tool_result","tool_use_id":id,"content":content});
    if include_api_sources {
        let names = api_sources(action);
        if !names.is_empty() {
            result["api_sources"] = json!(names);
        }
    }
    Some([
        json!({"type":"server_tool_use","id":id,"name":"web_search","input":{"query":query}}),
        result,
    ])
}

// 天气等 API 来源没有网页地址，单独返回，不伪造网页结果。
fn api_sources(action: &Value) -> Vec<&str> {
    let mut seen = HashSet::new();
    action["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["type"] == "api")
        .filter_map(|s| s["name"].as_str())
        .map(str::trim)
        .filter(|name| !name.is_empty() && seen.insert(*name))
        .collect()
}

fn message_id() -> String {
    format!("msg_{}", &uuid::Uuid::new_v4().simple().to_string()[..24])
}

fn summary_text(item: &Value) -> String {
    ["summary", "content"]
        .iter()
        .filter_map(|key| item[*key].as_array())
        .flatten()
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("")
}

/// 非流式：终态 response → Anthropic message
pub fn build_message(response: &Value, model: &str, include_api_sources: bool) -> Value {
    let mut content = Vec::new();
    let mut searches = HashSet::new();
    let mut has_tool_use = false;
    for item in response["output"].as_array().into_iter().flatten() {
        match item["type"].as_str() {
            Some("web_search_call") => {
                if let Some(blocks) = search_blocks(item, &mut searches, include_api_sources) {
                    content.extend(blocks);
                }
            }
            Some("reasoning") => {
                let thinking = summary_text(item);
                let signature = item["encrypted_content"].as_str().unwrap_or_default();
                if !thinking.is_empty() || !signature.is_empty() {
                    content.push(
                        json!({"type": "thinking", "thinking": thinking, "signature": signature}),
                    );
                }
            }
            Some("message") => {
                for part in item["content"].as_array().into_iter().flatten() {
                    if matches!(part["type"].as_str(), Some("output_text" | "refusal")) {
                        let text = part["text"]
                            .as_str()
                            .or(part["refusal"].as_str())
                            .unwrap_or_default();
                        content.push(json!({"type": "text", "text": text}));
                    }
                }
            }
            Some("function_call") => {
                has_tool_use = true;
                let input =
                    serde_json::from_str::<Value>(item["arguments"].as_str().unwrap_or("{}"))
                        .unwrap_or_else(|_| json!({}));
                let call_id = item["call_id"]
                    .as_str()
                    .or(item["id"].as_str())
                    .unwrap_or_default();
                content.push(json!({
                    "type": "tool_use",
                    "id": from_call_id(call_id),
                    "name": item["name"],
                    "input": input,
                }));
            }
            _ => {}
        }
    }
    json!({
        "id": message_id(),
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": content,
        "stop_reason": stop_reason(response, has_tool_use),
        "stop_sequence": null,
        "usage": anthropic_usage(TokenUsage::from_response_usage(&response["usage"]), searches.len()),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Block {
    Text,
    Thinking,
    ToolUse,
    Search,
}

/// 流式：Responses 事件 → Anthropic SSE
pub struct AnthropicStream {
    model: String,
    started: bool,
    next_index: usize,
    open: Option<Block>,
    tool_args: String,
    searches: HashSet<String>,
    include_api_sources: bool,
    has_tool_use: bool,
    usage: TokenUsage,
    terminated: bool,
    thinking_text: Option<ThinkingTextRewriter>,
}

impl AnthropicStream {
    pub fn new(model: &str) -> Self {
        Self {
            model: model.to_string(),
            started: false,
            next_index: 0,
            open: None,
            tool_args: String::new(),
            searches: HashSet::new(),
            include_api_sources: false,
            has_tool_use: false,
            usage: TokenUsage::default(),
            terminated: false,
            thinking_text: None,
        }
    }

    /// 思考文本化：把 thinking 块改写为逐行流式的 text 块（`None` 保持原生 thinking 块）
    pub fn with_thinking_text(mut self, style: Option<ThinkingTextStyle>, collapse: bool) -> Self {
        self.thinking_text =
            style.map(|style| ThinkingTextRewriter::with_style(style).with_collapse(collapse));
        self
    }

    pub(super) fn with_api_sources(mut self, enabled: bool) -> Self {
        self.include_api_sources = enabled;
        self
    }

    fn render(&mut self, events: Vec<SseEvent>) -> Vec<String> {
        let events = match self.thinking_text.as_mut() {
            Some(rewriter) => rewriter.rewrite(events),
            None => events,
        };
        events.iter().map(SseEvent::to_sse_string).collect()
    }

    fn ensure_started(&mut self, out: &mut Vec<SseEvent>) {
        if self.started {
            return;
        }
        self.started = true;
        out.push(SseEvent::new(
            "message_start",
            json!({
                "type": "message_start",
                "message": {
                    "id": message_id(), "type": "message", "role": "assistant",
                    "model": self.model, "content": [], "stop_reason": null,
                    "stop_sequence": null,
                    "usage": {"input_tokens": 0, "output_tokens": 0},
                },
            }),
        ));
    }

    fn close(&mut self, out: &mut Vec<SseEvent>) {
        if self.open.take().is_some() {
            out.push(SseEvent::new(
                "content_block_stop",
                json!({"type": "content_block_stop", "index": self.next_index - 1}),
            ));
        }
    }

    fn open_block(&mut self, kind: Block, block: Value, out: &mut Vec<SseEvent>) {
        self.ensure_started(out);
        self.close(out);
        out.push(SseEvent::new(
            "content_block_start",
            json!({"type": "content_block_start", "index": self.next_index, "content_block": block}),
        ));
        self.next_index += 1;
        self.open = Some(kind);
    }

    fn ensure_block(&mut self, kind: Block, out: &mut Vec<SseEvent>) {
        if self.open == Some(kind) {
            return;
        }
        let block = match kind {
            Block::Text => json!({"type": "text", "text": ""}),
            Block::Thinking => json!({"type": "thinking", "thinking": "", "signature": ""}),
            Block::ToolUse | Block::Search => unreachable!("工具块由对应输出项显式打开"),
        };
        self.open_block(kind, block, out);
    }

    fn delta(&self, delta: Value, out: &mut Vec<SseEvent>) {
        out.push(SseEvent::new(
            "content_block_delta",
            json!({"type": "content_block_delta", "index": self.next_index - 1, "delta": delta}),
        ));
    }

    fn emit_search(&mut self, item: &Value, out: &mut Vec<SseEvent>) {
        let Some([mut call, result]) =
            search_blocks(item, &mut self.searches, self.include_api_sources)
        else {
            return;
        };
        let input = std::mem::replace(&mut call["input"], json!({}));
        self.open_block(Block::Search, call, out);
        self.delta(
            json!({"type":"input_json_delta","partial_json":input.to_string()}),
            out,
        );
        self.open_block(Block::Search, result, out);
        self.close(out);
    }

    fn error_event(message: &str) -> SseEvent {
        SseEvent::new(
            "error",
            json!({"type": "error", "error": {"type": "api_error", "message": message}}),
        )
    }
}

impl AnthropicStream {
    fn translate(&mut self, event: &Value) -> Vec<SseEvent> {
        let mut out = Vec::new();
        match event["type"].as_str().unwrap_or_default() {
            "response.created" => self.ensure_started(&mut out),
            "response.output_item.added" => {
                let item = &event["item"];
                match item["type"].as_str() {
                    Some("reasoning") => self.open_block(
                        Block::Thinking,
                        json!({"type": "thinking", "thinking": "", "signature": ""}),
                        &mut out,
                    ),
                    Some("function_call") => {
                        self.has_tool_use = true;
                        self.tool_args.clear();
                        let call_id = item["call_id"]
                            .as_str()
                            .or(item["id"].as_str())
                            .unwrap_or_default();
                        self.open_block(
                            Block::ToolUse,
                            json!({"type": "tool_use", "id": from_call_id(call_id), "name": item["name"], "input": {}}),
                            &mut out,
                        );
                    }
                    _ => {}
                }
            }
            "response.output_text.delta" | "response.refusal.delta" => {
                if let Some(text) = event["delta"].as_str().filter(|t| !t.is_empty()) {
                    self.ensure_started(&mut out);
                    self.ensure_block(Block::Text, &mut out);
                    self.delta(json!({"type": "text_delta", "text": text}), &mut out);
                }
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                if let Some(text) = event["delta"].as_str().filter(|t| !t.is_empty()) {
                    self.ensure_started(&mut out);
                    self.ensure_block(Block::Thinking, &mut out);
                    self.delta(
                        json!({"type": "thinking_delta", "thinking": text}),
                        &mut out,
                    );
                }
            }
            "response.function_call_arguments.delta" => {
                if self.open == Some(Block::ToolUse)
                    && let Some(partial) = event["delta"].as_str().filter(|t| !t.is_empty())
                {
                    self.tool_args.push_str(partial);
                    self.delta(
                        json!({"type": "input_json_delta", "partial_json": partial}),
                        &mut out,
                    );
                }
            }
            "response.output_text.done" if self.open == Some(Block::Text) => self.close(&mut out),
            "response.output_item.done" => {
                let item = &event["item"];
                match (item["type"].as_str(), self.open) {
                    (Some("web_search_call"), _) => self.emit_search(item, &mut out),
                    (Some("function_call"), Some(Block::ToolUse)) => {
                        // 补发流里漏掉的参数尾巴
                        if let Some(rest) = item["arguments"]
                            .as_str()
                            .and_then(|full| full.strip_prefix(self.tool_args.as_str()))
                            .filter(|rest| !rest.is_empty())
                        {
                            self.delta(
                                json!({"type": "input_json_delta", "partial_json": rest}),
                                &mut out,
                            );
                        }
                        self.close(&mut out);
                    }
                    (Some("reasoning"), Some(Block::Thinking)) => {
                        if let Some(signature) =
                            item["encrypted_content"].as_str().filter(|s| !s.is_empty())
                        {
                            self.delta(
                                json!({"type": "signature_delta", "signature": signature}),
                                &mut out,
                            );
                        }
                        self.close(&mut out);
                    }
                    (Some("message"), Some(Block::Text)) => self.close(&mut out),
                    _ => {}
                }
            }
            kind @ ("response.completed" | "response.incomplete") => {
                self.ensure_started(&mut out);
                self.close(&mut out);
                let response = &event["response"];
                for item in response["output"].as_array().into_iter().flatten() {
                    self.emit_search(item, &mut out);
                }
                self.usage = TokenUsage::from_response_usage(&response["usage"]);
                let mut message_delta = json!({
                    "type": "message_delta",
                    "delta": {
                        "stop_reason": stop_reason(response, self.has_tool_use),
                        "stop_sequence": null,
                    },
                    "usage": anthropic_usage(self.usage, self.searches.len()),
                });
                if kind == "response.incomplete"
                    && response["incomplete_details"]["reason"] != "max_output_tokens"
                {
                    message_delta["delta"]["stop_reason"] = json!("end_turn");
                }
                out.push(SseEvent::new("message_delta", message_delta));
                out.push(SseEvent::new(
                    "message_stop",
                    json!({"type": "message_stop"}),
                ));
                self.terminated = true;
            }
            "response.failed" => {
                self.ensure_started(&mut out);
                self.close(&mut out);
                out.push(Self::error_event(&failure_message(
                    &event["response"]["error"],
                )));
                self.terminated = true;
            }
            "error" => {
                self.ensure_started(&mut out);
                self.close(&mut out);
                out.push(Self::error_event(&failure_message(event)));
                self.terminated = true;
            }
            _ => {}
        }
        out
    }

    fn translate_finish(&mut self, error: Option<&str>) -> Vec<SseEvent> {
        match error {
            Some(message) if !self.terminated => {
                let mut out = Vec::new();
                self.ensure_started(&mut out);
                self.close(&mut out);
                out.push(Self::error_event(message));
                out
            }
            _ => Vec::new(),
        }
    }
}

impl Translator for AnthropicStream {
    fn on_event(&mut self, event: &Value) -> Vec<String> {
        let events = self.translate(event);
        self.render(events)
    }

    fn finish(&mut self, error: Option<&str>) -> Vec<String> {
        let events = self.translate_finish(error);
        self.render(events)
    }

    fn usage(&self) -> TokenUsage {
        self.usage
    }

    fn terminated(&self) -> bool {
        self.terminated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert_request(req: &Value) -> Result<Converted, String> {
        super::convert_request(req, &HeaderMap::new())
    }

    #[test]
    fn web_search_requires_only_standalone_cli_requests() {
        let mut req = json!({
            "model":"gpt-6.3-astra",
            "tools":[{"type":"web_search_20250305","name":"web_search"}],
            "messages":[{"role":"user","content":"Perform a web search for the query: 北京天气"}]
        });
        let mut headers = HeaderMap::new();
        headers.insert("user-agent", "claude-cli/2.1.345".parse().unwrap());
        let body = |req: &Value, h: &HeaderMap| {
            let mut body = super::convert_request(req, h).unwrap().body;
            crate::codex::upstream::prepare_body(&mut body, "session");
            body
        };
        let sent = body(&req, &headers);
        assert_eq!(sent["tool_choice"], "required");
        assert!(
            sent["include"]
                .as_array()
                .unwrap()
                .contains(&json!("web_search_call.action.sources"))
        );
        assert!(body(&req, &HeaderMap::new())["tool_choice"].is_null());
        headers.insert("x-web-search-mode", "model".parse().unwrap());
        assert!(body(&req, &headers)["tool_choice"].is_null());
        headers.remove("x-web-search-mode");
        let mut multi_tool = req.clone();
        multi_tool["tools"].as_array_mut().unwrap().push(json!({
            "name":"read","input_schema":{"type":"object"}
        }));
        assert!(body(&multi_tool, &headers)["tool_choice"].is_null());
        let mut multi_turn = req.clone();
        multi_turn["messages"].as_array_mut().unwrap().extend([
            json!({"role":"assistant","content":"晴"}),
            json!({"role":"user","content":"明天呢？"}),
        ]);
        assert!(body(&multi_turn, &headers)["tool_choice"].is_null());
        req["tool_choice"] = json!({"type":"auto"});
        assert_eq!(body(&req, &headers)["tool_choice"], "auto");
        req["tool_choice"] = json!({"type":"none"});
        assert_eq!(body(&req, &headers)["tool_choice"], "none");
        req["tool_choice"] = Value::Null;
        req["messages"][0]["content"] = json!("你好");
        assert!(body(&req, &headers)["tool_choice"].is_null());
    }

    #[test]
    fn web_search_stream_pairs_results_once_and_preserves_answer() {
        let search = json!({
            "type":"web_search_call","id":"ws_1","status":"completed",
            "action":{"type":"search","queries":["北京天气"],
                      "sources":[{"type":"url","url":"https://example.org/"}]}
        });
        let events = run(&[
            json!({"type":"response.output_item.done","item":search}),
            json!({"type":"response.output_text.delta","delta":"晴"}),
            json!({"type":"response.completed","response":{"output":[search],"usage":{}}}),
        ]);
        let blocks: Vec<_> = events
            .iter()
            .filter(|(t, _)| t == "content_block_start")
            .map(|(_, v)| &v["content_block"])
            .collect();
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0]["type"], "server_tool_use");
        assert_eq!(blocks[0]["name"], "web_search");
        assert_eq!(blocks[1]["type"], "web_search_tool_result");
        assert_eq!(blocks[1]["tool_use_id"], blocks[0]["id"]);
        assert_eq!(blocks[1]["content"][0]["url"], "https://example.org/");
        assert_eq!(blocks[2]["type"], "text");
        let deltas: Vec<_> = events
            .iter()
            .filter(|(t, _)| t == "content_block_delta")
            .map(|(_, v)| &v["delta"])
            .collect();
        assert_eq!(deltas[0]["partial_json"], r#"{"query":"北京天气"}"#);
        assert_eq!(deltas[1]["text"], "晴");
        let last = &events[events.len() - 2].1;
        assert_eq!(last["usage"]["server_tool_use"]["web_search_requests"], 1);
        assert_eq!(last["delta"]["stop_reason"], "end_turn");
    }

    #[test]
    fn web_search_api_sources_are_opt_in_and_separate_from_links() {
        let mut event = json!({
            "type":"response.output_item.done",
            "item":{"type":"web_search_call","id":"ws_1","status":"completed",
                "action":{"type":"search","query":"weather: China, Beijing, Beijing",
                    "sources":[{"type":"api","name":"oai-weather"}]}}
        });
        let result = |event: &Value, enabled| {
            let streamed = AnthropicStream::new("gpt-6-sol")
                .with_api_sources(enabled)
                .translate(event)
                .into_iter()
                .find(|e| e.data["content_block"]["type"] == "web_search_tool_result")
                .unwrap()
                .data["content_block"]
                .clone();
            let response = json!({"output":[event["item"]]});
            let message = build_message(&response, "gpt-6-sol", enabled);
            assert_eq!(message["content"][1], streamed);
            streamed
        };
        assert!(result(&event, false).get("api_sources").is_none());
        let weather = result(&event, true);
        assert_eq!(weather["content"], json!([]));
        assert_eq!(weather["api_sources"], json!(["oai-weather"]));
        event["item"]["action"]["sources"] = json!([
            {"type":"api","name":"oai-weather"},
            {"type":"api","name":" oai-weather "},
            {"type":"api","name":" "},
            {"type":"url","url":"https://example.org/"}
        ]);
        let mixed = result(&event, true);
        assert_eq!(mixed["api_sources"], json!(["oai-weather"]));
        assert_eq!(mixed["content"][0]["url"], "https://example.org/");
        event["item"]["action"]["sources"] = json!([]);
        assert!(result(&event, true).get("api_sources").is_none());
    }

    #[test]
    fn web_search_counts_only_completed_searches_even_with_no_sources() {
        let response = json!({"output":[
            {"type":"web_search_call","id":"ws_1","status":"completed",
             "action":{"type":"search","query":"天气"}},
            {"type":"web_search_call","id":"ws_2","status":"completed",
             "action":{"type":"open_page","url":"https://example.org/"}},
            {"type":"web_search_call","id":"ws_3","status":"failed","action":{"type":"search"}},
            {"type":"web_search_call","id":"ws_4","status":"completed",
             "action":{"type":"search","query":"气温","sources":[{"type":"url","url":"https://example.org/"}]},
             "results":[{"type":"text_result","url":"https://example.org/","title":"预报"}]}
        ]});
        let msg = build_message(&response, "m", false);
        assert_eq!(msg["content"].as_array().unwrap().len(), 4);
        assert_eq!(msg["content"][0]["input"]["query"], "天气");
        assert_eq!(msg["content"][1]["content"], json!([]));
        assert_eq!(msg["content"][3]["content"].as_array().unwrap().len(), 1);
        assert_eq!(msg["content"][3]["content"][0]["title"], "预报");
        assert_eq!(msg["usage"]["server_tool_use"]["web_search_requests"], 2);
        assert_eq!(msg["stop_reason"], "end_turn");
        let events = run(&[json!({"type":"response.completed","response":response})]);
        assert_eq!(
            events
                .iter()
                .filter(|(_, v)| v["content_block"]["type"] == "web_search_tool_result")
                .count(),
            2
        );
    }

    fn run(events: &[Value]) -> Vec<(String, Value)> {
        let mut stream = AnthropicStream::new("gpt-5.5");
        let mut raw = events
            .iter()
            .flat_map(|e| stream.on_event(e))
            .collect::<Vec<_>>();
        raw.extend(stream.finish(None));
        raw.iter()
            .map(|chunk| {
                let (head, data) = chunk.split_once("\ndata: ").unwrap();
                (
                    head.trim_start_matches("event: ").to_string(),
                    serde_json::from_str(data.trim()).unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn rendered_thinking_in_history_is_not_sent_upstream() {
        let rendered = "\u{1b}[2;3m💭 Thinking\u{1b}[0m\n\u{1b}[2;3mplan\u{1b}[0m\n\u{1b}[2;3m💭 1 tokens\u{1b}[0m\nanswer";
        let req = json!({
            "model": "gpt-5.5",
            "messages": [
                {"role": "user", "content": "hi"},
                {"role": "assistant", "content": [{"type": "text", "text": rendered}]},
                {"role": "assistant", "content": [{"type": "text", "text": "\u{1b}[2;3m💭 Thinking\u{1b}[0m\n\u{1b}[2;3mplan\u{1b}[0m\n\u{1b}[2;3m💭 1 tokens\u{1b}[0m\n"}]},
            ]
        });
        let input = convert_request(&req).unwrap().body["input"].clone();
        assert_eq!(input[1]["content"][0]["text"], "answer");
        assert_eq!(
            input.as_array().unwrap().len(),
            2,
            "只剩思考的文本块整块丢弃"
        );
    }

    #[test]
    fn thinking_text_rewrites_reasoning_into_text_and_collapses_it() {
        let events = [
            json!({"type": "response.output_item.added", "item": {"type": "reasoning"}}),
            json!({"type": "response.reasoning_summary_text.delta", "delta": "plan"}),
            json!({"type": "response.output_item.done", "item": {"type": "reasoning", "encrypted_content": "sig"}}),
            json!({"type": "response.output_text.delta", "delta": "ok"}),
            json!({"type": "response.completed", "response": {"usage": {}}}),
        ];
        let mut stream = AnthropicStream::new("gpt-5.5")
            .with_thinking_text(Some(ThinkingTextStyle::Plain), true);
        let mut raw = events
            .iter()
            .flat_map(|e| stream.on_event(e))
            .collect::<Vec<_>>();
        raw.extend(stream.finish(None));
        let joined = raw.concat();
        assert!(joined.contains(r#""content_block":{"text":"","type":"text"}"#));
        assert!(joined.contains("💭 Thinking"));
        assert!(joined.contains("plan"));
        assert!(
            joined.contains(r#""type":"thinking""#),
            "折叠时收尾补发原生 thinking 块"
        );
        assert!(joined.contains(r#""signature":"sig""#));
    }

    #[test]
    fn request_accepts_system_role_inside_messages() {
        let req = json!({
            "model": "gpt-6.3-astra",
            "messages": [
                {"role": "system", "content": "Be brief"},
                {"role": "user", "content": "hi"}
            ]
        });
        let input = convert_request(&req).unwrap().body["input"].clone();
        assert_eq!(input[0]["role"], "developer");
        assert_eq!(input[0]["content"][0]["text"], "Be brief");
        assert_eq!(input[1]["role"], "user");
    }

    #[test]
    fn request_maps_system_messages_tools_and_effort() {
        let req = json!({
            "model": "gpt-5.5", "stream": true, "max_tokens": 100, "temperature": 0.3,
            "system": [{"type": "text", "text": "x-anthropic-billing-header: cch=1;\nBe brief"}],
            "metadata": {"user_id": "sess-1"},
            "output_config": {"effort": "max"},
            "tools": [
                {"name": "read", "description": "Read", "input_schema": {"type": "object", "properties": {"p": {"type": "string", "minLength": 1}}}},
                {"type": "web_search_20250305", "name": "web_search", "allowed_domains": ["a.com"]},
                {"type": "code_execution_20250522", "name": "code_execution"}
            ],
            "tool_choice": {"type": "tool", "name": "read"},
            "messages": [
                {"role": "user", "content": "hi"},
                {"role": "assistant", "content": [
                    {"type": "thinking", "thinking": "x", "signature": "s"},
                    {"type": "text", "text": "calling"},
                    {"type": "tool_use", "id": "toolu_1", "name": "read", "input": {"p": "a"}}
                ]},
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "toolu_1", "content": [{"type": "text", "text": "done"}]},
                    {"type": "text", "text": "thanks"}
                ]}
            ]
        });
        let converted = convert_request(&req).unwrap();
        let body = &converted.body;
        assert!(converted.stream);
        assert_eq!(converted.session_hint.as_deref(), Some("sess-1"));
        assert_eq!(converted.first_user_text, "hi");
        assert_eq!(
            body["reasoning"],
            json!({"effort": "xhigh", "summary": "auto"})
        );
        assert!(body.get("max_tokens").is_none() && body.get("temperature").is_none());
        let input = body["input"].as_array().unwrap();
        assert_eq!(input[0]["role"], "developer");
        assert_eq!(input[0]["content"][0]["text"], "Be brief");
        assert_eq!(input[2]["content"][0]["text"], "calling");
        assert_eq!(input[3]["type"], "function_call");
        assert_eq!(input[3]["call_id"], "fc_toolu_1");
        assert_eq!(input[3]["arguments"], "{\"p\":\"a\"}");
        assert_eq!(
            input[4],
            json!({"type": "function_call_output", "call_id": "fc_toolu_1", "output": "done"})
        );
        assert_eq!(input[5]["content"][0]["text"], "thanks");
        assert_eq!(input.len(), 6, "thinking 块不回传");
        let tools = body["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 2);
        assert_eq!(
            tools[0]["parameters"]["properties"]["p"],
            json!({"type": "string"})
        );
        assert_eq!(
            tools[1],
            json!({"type": "web_search", "filters": {"allowed_domains": ["a.com"]}})
        );
        assert_eq!(
            body["tool_choice"],
            json!({"type": "function", "name": "read"})
        );
    }

    #[test]
    fn request_defaults_effort_and_rejects_bad_input() {
        let req = json!({"model": "gpt-5.5", "messages": [{"role": "user", "content": "x"}]});
        assert_eq!(
            convert_request(&req).unwrap().body["reasoning"]["effort"],
            "high"
        );
        assert!(convert_request(&json!({"messages": []})).is_err());
        assert!(
            convert_request(&json!({"model": "m", "messages": [{"role": "tool", "content": "x"}]}))
                .is_err()
        );
    }

    #[test]
    fn stream_translates_reasoning_text_and_tool_call() {
        let events = run(&[
            json!({"type": "response.created"}),
            json!({"type": "response.output_item.added", "item": {"type": "reasoning"}}),
            json!({"type": "response.reasoning_summary_text.delta", "delta": "think"}),
            json!({"type": "response.output_item.done", "item": {"type": "reasoning", "encrypted_content": "sig"}}),
            json!({"type": "response.output_item.added", "item": {"type": "message"}}),
            json!({"type": "response.output_text.delta", "delta": "hel"}),
            json!({"type": "response.output_text.delta", "delta": "lo"}),
            json!({"type": "response.output_item.done", "item": {"type": "message"}}),
            json!({"type": "response.output_item.added", "item": {"type": "function_call", "call_id": "fc_toolu_9", "name": "read"}}),
            json!({"type": "response.function_call_arguments.delta", "delta": "{\"p\":"}),
            json!({"type": "response.output_item.done", "item": {"type": "function_call", "arguments": "{\"p\":1}"}}),
            json!({"type": "response.completed", "response": {"status": "completed", "usage": {
                "input_tokens": 100, "output_tokens": 7, "input_tokens_details": {"cached_tokens": 40}}}}),
        ]);
        let names: Vec<_> = events.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "message_start",
                "content_block_start",
                "content_block_delta",
                "content_block_delta",
                "content_block_stop",
                "content_block_start",
                "content_block_delta",
                "content_block_delta",
                "content_block_stop",
                "content_block_start",
                "content_block_delta",
                "content_block_delta",
                "content_block_stop",
                "message_delta",
                "message_stop",
            ]
        );
        assert_eq!(
            events[3].1["delta"],
            json!({"type": "signature_delta", "signature": "sig"})
        );
        assert_eq!(events[9].1["content_block"]["id"], "toolu_9");
        assert_eq!(
            events[11].1["delta"]["partial_json"], "1}",
            "补发缺失的参数尾巴"
        );
        let last = &events[13].1;
        assert_eq!(last["delta"]["stop_reason"], "tool_use");
        assert_eq!(
            last["usage"],
            json!({"input_tokens": 60, "output_tokens": 7, "cache_read_input_tokens": 40})
        );
    }

    #[test]
    fn stream_failure_and_truncation_surface_as_error_events() {
        let failed =
            run(&[json!({"type": "response.failed", "response": {"error": {"message": "boom"}}})]);
        assert_eq!(failed.last().unwrap().0, "error");
        assert_eq!(failed.last().unwrap().1["error"]["message"], "boom");

        let mut stream = AnthropicStream::new("m");
        stream.on_event(&json!({"type": "response.output_text.delta", "delta": "x"}));
        let tail = stream.finish(Some("上游响应在完成前中断"));
        assert!(
            tail.iter()
                .any(|c| c.starts_with("event: content_block_stop"))
        );
        assert!(tail.last().unwrap().starts_with("event: error"));
        assert!(!stream.terminated());
    }

    #[test]
    fn non_stream_message_collects_blocks_and_stop_reason() {
        let response = json!({
            "status": "completed",
            "output": [
                {"type": "reasoning", "summary": [{"text": "a"}, {"text": "b"}], "encrypted_content": "sig"},
                {"type": "message", "content": [{"type": "output_text", "text": "hi"}]},
                {"type": "function_call", "call_id": "fc_toolu_2", "name": "read", "arguments": "{\"p\":2}"}
            ],
            "usage": {"input_tokens": 10, "output_tokens": 3}
        });
        let message = build_message(&response, "gpt-5.5", false);
        assert_eq!(
            message["content"][0],
            json!({"type": "thinking", "thinking": "ab", "signature": "sig"})
        );
        assert_eq!(message["content"][1]["text"], "hi");
        assert_eq!(
            message["content"][2],
            json!({"type": "tool_use", "id": "toolu_2", "name": "read", "input": {"p": 2}})
        );
        assert_eq!(message["stop_reason"], "tool_use");
        assert_eq!(message["model"], "gpt-5.5");

        let truncated = json!({"status": "incomplete", "incomplete_details": {"reason": "max_output_tokens"}, "output": []});
        assert_eq!(
            build_message(&truncated, "m", false)["stop_reason"],
            "max_tokens"
        );
    }
}
