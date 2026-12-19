// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! OpenAI Chat Completions ⇄ Codex Responses 翻译：请求转换、流式事件翻译器、非流式响应构建。

use serde_json::{Value, json};

use super::convert::function_parameters;
use super::sse::{Translator, failure_message, sse_data};
use super::upstream::{MAX_TOOLS, TokenUsage, normalize_effort};

pub struct Converted {
    pub body: Value,
    pub model: String,
    pub stream: bool,
    pub include_usage: bool,
    pub session_hint: Option<String>,
    pub first_user_text: String,
}

/// Chat content（字符串或分块数组）→ Responses content parts
fn content_parts(content: &Value, part_type: &str) -> Vec<Value> {
    match content {
        Value::String(text) if !text.is_empty() => vec![json!({"type": part_type, "text": text})],
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| match part["type"].as_str()? {
                "text" => Some(json!({"type": part_type, "text": part["text"]})),
                "image_url" => {
                    let url = part["image_url"]["url"]
                        .as_str()
                        .filter(|u| !u.is_empty())?;
                    Some(json!({"type": "input_image", "image_url": url}))
                }
                "file" => {
                    let file = &part["file"];
                    let mut out = json!({"type": "input_file"});
                    for (from, to) in [
                        ("filename", "filename"),
                        ("file_data", "file_data"),
                        ("file_id", "file_id"),
                    ] {
                        if let Some(v) = file[from].as_str().filter(|v| !v.is_empty()) {
                            out[to] = json!(v);
                        }
                    }
                    (out.as_object()?.len() > 1).then_some(out)
                }
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn plain_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|p| p["type"] == "text")
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn convert_messages(
    messages: &[Value],
    first_user_text: &mut String,
) -> Result<Vec<Value>, String> {
    let mut input = Vec::new();
    for message in messages {
        let content = &message["content"];
        match message["role"].as_str() {
            Some("system" | "developer") => input.push(json!({
                "type": "message", "role": "developer",
                "content": content_parts(content, "input_text"),
            })),
            Some("user") => {
                if first_user_text.is_empty() {
                    *first_user_text = plain_text(content);
                }
                input.push(json!({
                    "type": "message", "role": "user",
                    "content": content_parts(content, "input_text"),
                }));
            }
            Some("assistant") => {
                let tool_calls = message["tool_calls"].as_array().filter(|c| !c.is_empty());
                let parts = content_parts(content, "output_text");
                if tool_calls.is_none() || !parts.is_empty() {
                    input.push(json!({"type": "message", "role": "assistant", "content": parts}));
                }
                for call in tool_calls.into_iter().flatten() {
                    let arguments = call["function"]["arguments"]
                        .as_str()
                        .filter(|a| !a.trim().is_empty())
                        .unwrap_or("{}");
                    input.push(json!({
                        "type": "function_call",
                        "call_id": call["id"],
                        "name": call["function"]["name"],
                        "arguments": arguments,
                    }));
                }
            }
            Some("tool") => input.push(json!({
                "type": "function_call_output",
                "call_id": message["tool_call_id"],
                "output": plain_text(content),
            })),
            other => return Err(format!("unsupported message role: {other:?}")),
        }
    }
    Ok(input)
}

fn convert_tools(tools: &[Value]) -> Vec<Value> {
    tools
        .iter()
        .filter_map(|tool| match tool["type"].as_str() {
            Some("function") => {
                let function = &tool["function"];
                let mut item = json!({
                    "type": "function",
                    "name": function["name"],
                    "strict": function["strict"].as_bool().unwrap_or(false),
                    "parameters": function_parameters(function.get("parameters")),
                });
                if let Some(description) =
                    function["description"].as_str().filter(|d| !d.is_empty())
                {
                    item["description"] = json!(description);
                }
                Some(item)
            }
            Some(kind) if kind.starts_with("web_search") => Some(json!({"type": "web_search"})),
            _ => None,
        })
        .take(MAX_TOOLS)
        .collect()
}

fn convert_response_format(format: &Value) -> Option<Value> {
    match format["type"].as_str()? {
        "json_object" => Some(json!({"format": {"type": "json_object"}})),
        "json_schema" => {
            let spec = &format["json_schema"];
            Some(json!({"format": {
                "type": "json_schema",
                "name": spec["name"].as_str().unwrap_or("structured_output"),
                "schema": spec["schema"],
                "strict": spec["strict"].as_bool().unwrap_or(true),
            }}))
        }
        _ => None,
    }
}

/// Chat Completions 请求 → Codex Responses 请求
pub fn convert_request(req: &Value) -> Result<Converted, String> {
    let model = req["model"]
        .as_str()
        .filter(|m| !m.is_empty())
        .ok_or("model is required")?
        .to_string();
    let mut first_user_text = String::new();
    let input = convert_messages(
        req["messages"].as_array().ok_or("messages is required")?,
        &mut first_user_text,
    )?;

    let mut reasoning = json!({"summary": "auto"});
    if let Some(effort) = req["reasoning_effort"].as_str().and_then(normalize_effort) {
        reasoning["effort"] = json!(effort);
    }
    let mut body = json!({"model": model, "input": input, "reasoning": reasoning});

    let tools = convert_tools(
        req["tools"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default(),
    );
    if !tools.is_empty() {
        body["tools"] = json!(tools);
        match &req["tool_choice"] {
            Value::String(choice) if matches!(choice.as_str(), "auto" | "none" | "required") => {
                body["tool_choice"] = json!(choice);
            }
            choice if choice["type"] == "function" => {
                if let Some(name) = choice["function"]["name"].as_str() {
                    body["tool_choice"] = json!({"type": "function", "name": name});
                }
            }
            _ => {}
        }
    }
    if let Some(text) = convert_response_format(&req["response_format"]) {
        body["text"] = text;
    }
    if matches!(req["service_tier"].as_str(), Some("fast" | "priority")) {
        body["service_tier"] = json!("priority");
    }
    if let Some(key) = req["prompt_cache_key"].as_str().filter(|k| !k.is_empty()) {
        body["prompt_cache_key"] = json!(key);
    }

    Ok(Converted {
        body,
        model,
        stream: req["stream"].as_bool().unwrap_or(false),
        include_usage: req["stream_options"]["include_usage"]
            .as_bool()
            .unwrap_or(false),
        session_hint: req["prompt_cache_key"]
            .as_str()
            .or(req["user"].as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        first_user_text,
    })
}

fn chat_usage(usage: TokenUsage) -> Value {
    json!({
        "prompt_tokens": usage.input,
        "completion_tokens": usage.output,
        "total_tokens": usage.input + usage.output,
        "prompt_tokens_details": {"cached_tokens": usage.cached},
        "completion_tokens_details": {"reasoning_tokens": usage.reasoning},
    })
}

fn finish_reason(response: &Value, has_tool_calls: bool) -> &'static str {
    if response["status"] == "incomplete"
        && response["incomplete_details"]["reason"] == "max_output_tokens"
    {
        "length"
    } else if has_tool_calls {
        "tool_calls"
    } else {
        "stop"
    }
}

/// 非流式：终态 response → chat.completion
pub fn build_completion(response: &Value, model: &str) -> Value {
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut tool_calls = Vec::new();
    for item in response["output"].as_array().into_iter().flatten() {
        match item["type"].as_str() {
            Some("message") => {
                for part in item["content"].as_array().into_iter().flatten() {
                    if let Some(t) = part["text"].as_str().or(part["refusal"].as_str()) {
                        text.push_str(t);
                    }
                }
            }
            Some("reasoning") => {
                for part in item["summary"].as_array().into_iter().flatten() {
                    reasoning.push_str(part["text"].as_str().unwrap_or_default());
                }
            }
            Some("function_call") => tool_calls.push(json!({
                "id": item["call_id"].as_str().or(item["id"].as_str()).unwrap_or_default(),
                "type": "function",
                "function": {"name": item["name"], "arguments": item["arguments"].as_str().unwrap_or("{}")},
            })),
            _ => {}
        }
    }
    let has_tool_calls = !tool_calls.is_empty();
    let mut message = json!({"role": "assistant", "content": if text.is_empty() && has_tool_calls { Value::Null } else { json!(text) }});
    if !reasoning.is_empty() {
        message["reasoning_content"] = json!(reasoning);
        message["reasoning"] = json!(reasoning);
    }
    if has_tool_calls {
        message["tool_calls"] = json!(tool_calls);
    }
    json!({
        "id": format!("chatcmpl-{}", uuid::Uuid::new_v4().simple()),
        "object": "chat.completion",
        "created": chrono::Utc::now().timestamp(),
        "model": model,
        "choices": [{"index": 0, "message": message, "finish_reason": finish_reason(response, has_tool_calls)}],
        "usage": chat_usage(TokenUsage::from_response_usage(&response["usage"])),
    })
}

/// 流式：Responses 事件 → chat.completion.chunk
pub struct ChatStream {
    id: String,
    model: String,
    created: i64,
    include_usage: bool,
    started: bool,
    tool_count: usize,
    /// 当前 function_call 的 tool_calls 下标与已发出的参数
    current_tool: Option<(usize, String)>,
    usage: TokenUsage,
    terminated: bool,
}

impl ChatStream {
    pub fn new(model: &str, include_usage: bool) -> Self {
        Self {
            id: format!("chatcmpl-{}", uuid::Uuid::new_v4().simple()),
            model: model.to_string(),
            created: chrono::Utc::now().timestamp(),
            include_usage,
            started: false,
            tool_count: 0,
            current_tool: None,
            usage: TokenUsage::default(),
            terminated: false,
        }
    }

    fn chunk(&self, delta: Value, finish: Value) -> String {
        sse_data(&json!({
            "id": self.id, "object": "chat.completion.chunk", "created": self.created,
            "model": self.model,
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
        }))
    }

    /// 首个有效事件前补发 role 块
    fn ensure_started(&mut self, out: &mut Vec<String>) {
        if !self.started {
            self.started = true;
            out.push(self.chunk(json!({"role": "assistant", "content": ""}), Value::Null));
        }
    }

    fn error_chunk(message: &str) -> String {
        sse_data(&json!({"error": {"message": message, "type": "upstream_error"}}))
    }
}

impl Translator for ChatStream {
    fn on_event(&mut self, event: &Value) -> Vec<String> {
        let mut out = Vec::new();
        match event["type"].as_str().unwrap_or_default() {
            "response.created" => self.ensure_started(&mut out),
            "response.output_text.delta" | "response.refusal.delta" => {
                if let Some(text) = event["delta"].as_str().filter(|t| !t.is_empty()) {
                    self.ensure_started(&mut out);
                    out.push(self.chunk(json!({"content": text}), Value::Null));
                }
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                if let Some(text) = event["delta"].as_str().filter(|t| !t.is_empty()) {
                    self.ensure_started(&mut out);
                    out.push(self.chunk(
                        json!({"reasoning_content": text, "reasoning": text}),
                        Value::Null,
                    ));
                }
            }
            "response.output_item.added" if event["item"]["type"] == "function_call" => {
                self.ensure_started(&mut out);
                let item = &event["item"];
                let index = self.tool_count;
                self.tool_count += 1;
                self.current_tool = Some((index, String::new()));
                out.push(self.chunk(
                    json!({"tool_calls": [{
                        "index": index,
                        "id": item["call_id"].as_str().or(item["id"].as_str()).unwrap_or_default(),
                        "type": "function",
                        "function": {"name": item["name"], "arguments": ""},
                    }]}),
                    Value::Null,
                ));
            }
            "response.function_call_arguments.delta" => {
                if let (Some((index, sent)), Some(delta)) = (
                    self.current_tool.as_mut(),
                    event["delta"].as_str().filter(|d| !d.is_empty()),
                ) {
                    sent.push_str(delta);
                    let index = *index;
                    out.push(self.chunk(
                        json!({"tool_calls": [{"index": index, "function": {"arguments": delta}}]}),
                        Value::Null,
                    ));
                }
            }
            "response.output_item.done" if event["item"]["type"] == "function_call" => {
                if let Some((index, sent)) = self.current_tool.take()
                    && let Some(rest) = event["item"]["arguments"]
                        .as_str()
                        .and_then(|full| full.strip_prefix(sent.as_str()))
                        .filter(|rest| !rest.is_empty())
                {
                    out.push(self.chunk(
                        json!({"tool_calls": [{"index": index, "function": {"arguments": rest}}]}),
                        Value::Null,
                    ));
                }
            }
            "response.completed" | "response.incomplete" => {
                self.ensure_started(&mut out);
                let response = &event["response"];
                self.usage = TokenUsage::from_response_usage(&response["usage"]);
                let reason = finish_reason(response, self.tool_count > 0);
                out.push(self.chunk(json!({}), json!(reason)));
                if self.include_usage {
                    out.push(sse_data(&json!({
                        "id": self.id, "object": "chat.completion.chunk", "created": self.created,
                        "model": self.model, "choices": [], "usage": chat_usage(self.usage),
                    })));
                }
                out.push("data: [DONE]\n\n".to_string());
                self.terminated = true;
            }
            "response.failed" => {
                out.push(Self::error_chunk(&failure_message(
                    &event["response"]["error"],
                )));
                self.terminated = true;
            }
            "error" => {
                out.push(Self::error_chunk(&failure_message(event)));
                self.terminated = true;
            }
            _ => {}
        }
        out
    }

    fn finish(&mut self, error: Option<&str>) -> Vec<String> {
        match error {
            Some(message) if !self.terminated => vec![Self::error_chunk(message)],
            _ => Vec::new(),
        }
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

    fn data_of(chunk: &str) -> Value {
        serde_json::from_str(chunk.strip_prefix("data: ").unwrap().trim()).unwrap()
    }

    #[test]
    fn request_maps_messages_tools_and_controls() {
        let req = json!({
            "model": "gpt-5.5", "stream": true, "temperature": 0.1, "max_tokens": 5,
            "stream_options": {"include_usage": true},
            "reasoning_effort": "max", "user": "u-1",
            "response_format": {"type": "json_schema", "json_schema": {"name": "r", "schema": {"type": "object"}}},
            "tools": [{"type": "function", "function": {"name": "f", "description": "d", "parameters": {"type": "object", "properties": {"a": {"type": "string", "format": "x"}}}}}],
            "tool_choice": {"type": "function", "function": {"name": "f"}},
            "messages": [
                {"role": "system", "content": "sys"},
                {"role": "user", "content": [{"type": "text", "text": "hi"}, {"type": "image_url", "image_url": {"url": "data:image/png;base64,AA"}}]},
                {"role": "assistant", "content": null, "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "f", "arguments": ""}}]},
                {"role": "tool", "tool_call_id": "call_1", "content": "ok"}
            ]
        });
        let converted = convert_request(&req).unwrap();
        assert!(converted.stream && converted.include_usage);
        assert_eq!(converted.session_hint.as_deref(), Some("u-1"));
        assert_eq!(converted.first_user_text, "hi");
        let body = &converted.body;
        assert_eq!(
            body["reasoning"],
            json!({"summary": "auto", "effort": "xhigh"})
        );
        assert!(body.get("temperature").is_none() && body.get("max_tokens").is_none());
        let input = body["input"].as_array().unwrap();
        assert_eq!(input[0]["role"], "developer");
        assert_eq!(
            input[1]["content"][1],
            json!({"type": "input_image", "image_url": "data:image/png;base64,AA"})
        );
        assert_eq!(
            input[2],
            json!({"type": "function_call", "call_id": "call_1", "name": "f", "arguments": "{}"})
        );
        assert_eq!(
            input[3],
            json!({"type": "function_call_output", "call_id": "call_1", "output": "ok"})
        );
        assert_eq!(
            body["tools"][0]["parameters"]["properties"]["a"],
            json!({"type": "string"})
        );
        assert_eq!(
            body["tool_choice"],
            json!({"type": "function", "name": "f"})
        );
        assert_eq!(body["text"]["format"]["name"], "r");
    }

    #[test]
    fn stream_emits_role_text_tool_calls_and_usage() {
        let mut stream = ChatStream::new("gpt-5.5", true);
        let events = [
            json!({"type": "response.created"}),
            json!({"type": "response.output_text.delta", "delta": "hi"}),
            json!({"type": "response.output_item.added", "item": {"type": "function_call", "call_id": "call_9", "name": "f"}}),
            json!({"type": "response.function_call_arguments.delta", "delta": "{\"a\":"}),
            json!({"type": "response.output_item.done", "item": {"type": "function_call", "arguments": "{\"a\":1}"}}),
            json!({"type": "response.completed", "response": {"status": "completed", "usage": {"input_tokens": 5, "output_tokens": 2}}}),
        ];
        let chunks: Vec<String> = events.iter().flat_map(|e| stream.on_event(e)).collect();
        assert_eq!(
            data_of(&chunks[0])["choices"][0]["delta"]["role"],
            "assistant"
        );
        assert_eq!(data_of(&chunks[1])["choices"][0]["delta"]["content"], "hi");
        let announce = data_of(&chunks[2]);
        assert_eq!(
            announce["choices"][0]["delta"]["tool_calls"][0]["id"],
            "call_9"
        );
        assert_eq!(
            data_of(&chunks[4])["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"],
            "1}"
        );
        assert_eq!(
            data_of(&chunks[5])["choices"][0]["finish_reason"],
            "tool_calls"
        );
        let usage = data_of(&chunks[6]);
        assert_eq!(usage["choices"], json!([]));
        assert_eq!(usage["usage"]["total_tokens"], 7);
        assert_eq!(chunks[7], "data: [DONE]\n\n");
        assert!(stream.terminated());
    }

    #[test]
    fn stream_failure_has_no_done_sentinel() {
        let mut stream = ChatStream::new("m", false);
        let chunks = stream.on_event(
            &json!({"type": "response.failed", "response": {"error": {"message": "bad"}}}),
        );
        assert_eq!(data_of(&chunks[0])["error"]["message"], "bad");
        assert!(!chunks.iter().any(|c| c.contains("[DONE]")));
    }

    #[test]
    fn completion_collects_text_reasoning_and_tool_calls() {
        let response = json!({
            "status": "completed",
            "output": [
                {"type": "reasoning", "summary": [{"text": "why"}]},
                {"type": "message", "content": [{"type": "output_text", "text": "ans"}]},
                {"type": "function_call", "call_id": "call_2", "name": "f", "arguments": "{}"}
            ],
            "usage": {"input_tokens": 4, "output_tokens": 6, "input_tokens_details": {"cached_tokens": 1}}
        });
        let completion = build_completion(&response, "gpt-5.5");
        let message = &completion["choices"][0]["message"];
        assert_eq!(message["content"], "ans");
        assert_eq!(message["reasoning_content"], "why");
        assert_eq!(message["tool_calls"][0]["id"], "call_2");
        assert_eq!(completion["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(
            completion["usage"]["prompt_tokens_details"]["cached_tokens"],
            1
        );
    }
}
