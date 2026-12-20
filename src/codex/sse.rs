// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Codex 上游事件流消费：流式转发驱动（逐事件交给协议翻译器）与非流式聚合。

use std::collections::BTreeMap;
use std::time::Instant;

use axum::body::Body;
use bytes::Bytes;
use futures::StreamExt;
use serde_json::Value;

use super::upstream::TokenUsage;
use crate::openai::sse::{SseItem, SseParser};

/// 把一条上游 Responses 事件翻译成目标协议的 SSE 文本
pub trait Translator: Send + 'static {
    /// 处理一个上游事件，返回要发给客户端的 SSE 片段
    fn on_event(&mut self, event: &Value) -> Vec<String>;
    /// 上游结束（正常或中断）后补发收尾片段；`error` 非空表示流在终态事件前中断
    fn finish(&mut self, error: Option<&str>) -> Vec<String>;
    /// 终态事件里读到的 token 用量
    fn usage(&self) -> TokenUsage;
    /// 是否已见到终态事件（completed / incomplete / failed）
    fn terminated(&self) -> bool;
}

/// 一次流式转发的结果，交给调用方记账
pub struct StreamOutcome {
    pub usage: TokenUsage,
    pub first_token_ms: Option<u64>,
    /// 流在终态事件前中断，或上游以 failed / error 事件结束
    pub error: Option<String>,
    /// 客户端在终态事件前断开：不是上游错误，调用方不应计入账号失败
    pub client_aborted: bool,
}

/// 启动后台任务消费上游流，把翻译后的 SSE 作为响应体返回。
/// 客户端断开时停止读取上游；`done` 在流结束后调用一次。
pub fn stream_response<T: Translator>(
    response: reqwest::Response,
    mut translator: T,
    started: Instant,
    done: impl FnOnce(StreamOutcome) + Send + 'static,
) -> Body {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Result<Bytes, std::io::Error>>();
    tokio::spawn(async move {
        let mut parser = SseParser::new();
        let mut upstream = response.bytes_stream();
        let mut first_token_ms = None;
        let mut error: Option<String> = None;
        let mut client_gone = false;

        'read: loop {
            let (items, eof) = match upstream.next().await {
                Some(Ok(chunk)) => (parser.push(&chunk), false),
                Some(Err(e)) => {
                    error = Some(format!("读取上游响应失败: {e}"));
                    break;
                }
                None => (parser.finish(), true),
            };
            for item in items {
                let SseItem::Event { data, .. } = item else {
                    continue;
                };
                // 失败终态仍原样翻译转发给客户端，但记账必须按失败处理
                match data["type"].as_str() {
                    Some("response.failed") => {
                        error.get_or_insert_with(|| failure_message(&data["response"]["error"]));
                    }
                    Some("error") => {
                        error.get_or_insert_with(|| failure_message(&data));
                    }
                    _ => {}
                }
                for out in translator.on_event(&data) {
                    first_token_ms.get_or_insert_with(|| started.elapsed().as_millis() as u64);
                    if tx.send(Ok(Bytes::from(out))).is_err() {
                        client_gone = true;
                        break 'read;
                    }
                }
            }
            if eof || translator.terminated() {
                break;
            }
        }

        // 客户端先断开时不归因为上游中断
        if !client_gone && !translator.terminated() && error.is_none() {
            error = Some("上游响应在完成前中断".into());
        }
        if !client_gone {
            for out in translator.finish(error.as_deref()) {
                if tx.send(Ok(Bytes::from(out))).is_err() {
                    break;
                }
            }
        }
        done(StreamOutcome {
            usage: translator.usage(),
            first_token_ms,
            error,
            client_aborted: client_gone && !translator.terminated(),
        });
    });
    Body::from_stream(futures::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    }))
}

/// 非流式聚合后的终态响应
pub struct Completed {
    pub response: Value,
}

/// 读完整条上游事件流，聚合出终态 response 对象。
/// Codex 的终态事件里 `output` 常为空，因此按 `output_index` 收集 `output_item.done`。
pub async fn collect_final(response: reqwest::Response) -> Result<Completed, String> {
    let mut parser = SseParser::new();
    let mut upstream = response.bytes_stream();
    let mut items: BTreeMap<i64, Value> = BTreeMap::new();

    loop {
        let parsed = match upstream.next().await {
            Some(Ok(chunk)) => parser.push(&chunk),
            Some(Err(e)) => return Err(format!("读取上游响应失败: {e}")),
            None => {
                let rest = parser.finish();
                let result = rest
                    .into_iter()
                    .find_map(|item| fold_event(item, &mut items).transpose())
                    .transpose()?;
                return result.ok_or_else(|| "上游响应在完成前中断".to_string());
            }
        };
        for item in parsed {
            if let Some(done) = fold_event(item, &mut items)? {
                return Ok(done);
            }
        }
    }
}

fn fold_event(
    item: SseItem,
    items: &mut BTreeMap<i64, Value>,
) -> Result<Option<Completed>, String> {
    let SseItem::Event { data, .. } = item else {
        return Ok(None);
    };
    match data["type"].as_str().unwrap_or_default() {
        "response.output_item.done" => {
            let index = data["output_index"].as_i64().unwrap_or(items.len() as i64);
            items.insert(index, data["item"].clone());
            Ok(None)
        }
        "response.completed" | "response.incomplete" => {
            let mut response = data["response"].clone();
            let empty = response["output"].as_array().is_none_or(Vec::is_empty);
            if empty {
                response["output"] = Value::Array(items.values().cloned().collect());
            }
            Ok(Some(Completed { response }))
        }
        "response.failed" => Err(failure_message(&data["response"]["error"])),
        "error" => Err(failure_message(&data)),
        _ => Ok(None),
    }
}

/// 从上游错误对象里取可读信息
pub fn failure_message(error: &Value) -> String {
    let source = if error["error"].is_object() {
        &error["error"]
    } else {
        error
    };
    source["message"]
        .as_str()
        .unwrap_or("Codex upstream error")
        .to_string()
}

/// 汇总 response.output 中 message 项的 output_text
pub fn output_text(response: &Value) -> String {
    response["output"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["type"] == "message")
        .flat_map(|item| item["content"].as_array().into_iter().flatten())
        .filter(|part| part["type"] == "output_text")
        .filter_map(|part| part["text"].as_str())
        .collect()
}

/// 格式化为 `event: name\ndata: json\n\n`
pub fn sse_event(name: &str, data: &Value) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

/// 格式化为只有 data 行的 SSE
pub fn sse_data(data: &Value) -> String {
    format!("data: {data}\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex::anthropic::AnthropicStream;
    use serde_json::json;

    /// 起一个本地服务，按给定事件逐帧返回 SSE（模拟上游，把一帧拆成两段发送以覆盖跨 chunk 分帧）
    async fn upstream(events: Vec<Value>) -> reqwest::Response {
        let payload: String = events
            .iter()
            .map(|e| sse_event(e["type"].as_str().unwrap(), e))
            .collect();
        let app = axum::Router::new().route(
            "/",
            axum::routing::get(move || {
                let payload = payload.clone();
                async move {
                    let mid = payload.len() / 2;
                    let chunks = vec![
                        Ok::<_, std::io::Error>(Bytes::from(payload[..mid].to_string())),
                        Ok(Bytes::from(payload[mid..].to_string())),
                    ];
                    axum::response::Response::builder()
                        .header("content-type", "text/event-stream")
                        .body(Body::from_stream(futures::stream::iter(chunks)))
                        .unwrap()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        reqwest::get(format!("http://{addr}/")).await.unwrap()
    }

    fn completed() -> Value {
        json!({"type": "response.completed", "response": {
            "status": "completed", "output": [],
            "usage": {"input_tokens": 9, "output_tokens": 4}}})
    }

    #[tokio::test]
    async fn collect_final_rebuilds_output_from_item_events() {
        let response = upstream(vec![
            json!({"type": "response.created"}),
            json!({"type": "response.output_item.done", "output_index": 1,
                "item": {"type": "message", "content": [{"type": "output_text", "text": "B"}]}}),
            json!({"type": "response.output_item.done", "output_index": 0,
                "item": {"type": "message", "content": [{"type": "output_text", "text": "A"}]}}),
            completed(),
        ])
        .await;
        let done = collect_final(response).await.unwrap();
        assert_eq!(output_text(&done.response), "AB");
        assert_eq!(done.response["usage"]["output_tokens"], 4);
    }

    #[tokio::test]
    async fn collect_final_reports_failure_and_truncation() {
        let failed = upstream(vec![
            json!({"type": "response.failed", "response": {"error": {"message": "quota"}}}),
        ])
        .await;
        assert_eq!(collect_final(failed).await.err().unwrap(), "quota");
        let cut = upstream(vec![json!({"type": "response.created"})]).await;
        assert_eq!(
            collect_final(cut).await.err().unwrap(),
            "上游响应在完成前中断"
        );
    }

    #[tokio::test]
    async fn stream_response_translates_and_reports_outcome() {
        let response = upstream(vec![
            json!({"type": "response.created"}),
            json!({"type": "response.output_text.delta", "delta": "hi"}),
            completed(),
        ])
        .await;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let body = stream_response(
            response,
            AnthropicStream::new("gpt-5.5"),
            Instant::now(),
            move |o| {
                tx.send(o).ok();
            },
        );
        let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        assert!(text.starts_with("event: message_start"));
        assert!(text.contains("\"text\":\"hi\""));
        assert!(text.trim_end().ends_with("\"type\":\"message_stop\"}"));
        let outcome = rx.await.unwrap();
        assert_eq!((outcome.usage.input, outcome.usage.output), (9, 4));
        assert!(outcome.error.is_none() && outcome.first_token_ms.is_some());
    }

    #[tokio::test]
    async fn stream_response_records_failed_event_as_error() {
        for event in [
            json!({"type": "response.failed", "response": {"error": {"message": "quota"}}}),
            json!({"type": "error", "message": "quota"}),
        ] {
            let response = upstream(vec![json!({"type": "response.created"}), event]).await;
            let (tx, rx) = tokio::sync::oneshot::channel();
            let body = stream_response(
                response,
                AnthropicStream::new("m"),
                Instant::now(),
                move |o| {
                    tx.send(o).ok();
                },
            );
            let text = String::from_utf8(
                axum::body::to_bytes(body, usize::MAX)
                    .await
                    .unwrap()
                    .to_vec(),
            )
            .unwrap();
            // 错误事件仍转发给客户端，但记账按失败处理
            assert!(text.contains("event: error"));
            let outcome = rx.await.unwrap();
            assert_eq!(outcome.error.as_deref(), Some("quota"));
            assert!(!outcome.client_aborted);
        }
    }

    #[tokio::test]
    async fn client_disconnect_is_not_an_upstream_error() {
        let response = upstream(vec![
            json!({"type": "response.output_text.delta", "delta": "a"}),
            json!({"type": "response.output_text.delta", "delta": "b"}),
            completed(),
        ])
        .await;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let body = stream_response(
            response,
            AnthropicStream::new("m"),
            Instant::now(),
            move |o| {
                tx.send(o).ok();
            },
        );
        // 单线程运行时：后台任务尚未开始读取，此时丢弃响应体即模拟客户端先断开
        drop(body);
        let outcome = rx.await.unwrap();
        assert!(outcome.client_aborted);
        assert!(outcome.error.is_none());
    }

    #[tokio::test]
    async fn stream_response_marks_interrupted_upstream_as_error() {
        let response = upstream(vec![
            json!({"type": "response.output_text.delta", "delta": "partial"}),
        ])
        .await;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let body = stream_response(
            response,
            AnthropicStream::new("m"),
            Instant::now(),
            move |o| {
                tx.send(o).ok();
            },
        );
        let text = String::from_utf8(
            axum::body::to_bytes(body, usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(text.contains("event: error"));
        assert_eq!(
            rx.await.unwrap().error.as_deref(),
            Some("上游响应在完成前中断")
        );
    }
}
