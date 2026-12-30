// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Codex 账号池生图上游调用：驱动模型与账号两层调度、图片专用大帧 SSE 提取与成功记账。
//!
//! 上游协议参考实测：外层 `model` 为文本驱动模型（默认 `gpt-5.6-luna`），真正的图像模型放在
//! `tools[0].model`（`gpt-image-*`），强制 `tool_choice={"type":"image_generation"}` + `stream:true`。
//! 图片结果来自 SSE 的 `response.output_item.done` / `response.completed` 中
//! `type == "image_generation_call"` 项的 `result`（base64）。

use std::collections::{BTreeMap, HashSet};
use std::sync::OnceLock;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use futures::StreamExt;
use regex::Regex;
use serde_json::Value;

use crate::image_studio::model::{NormalizedJob, build_upstream_body, image_dimensions};
use crate::openai::sse::{SseItem, SseParser};

use super::account::{AccountState, CodexAccount};
use super::service::{CodexService, REFRESH_BEFORE_REQUEST_SECS, SendError};
use super::upstream;

/// 驱动主模型候选序列（首选 + 回退），均在本仓库 `MODELS` 清单内。
const DRIVER_MODELS: [&str; 5] = [
    "gpt-5.6-luna",
    "gpt-5.5",
    "gpt-5.6-terra",
    "gpt-5.6-sol",
    "gpt-6-astra",
];

/// 单个请求最多轮换的不同账号数（与 CodexService::send 保持一致）。
const MAX_ACCOUNT_ATTEMPTS: usize = 3;
/// 单帧缓冲上限 32MB：4K PNG 的 base64 事件可能超过公共解析器默认的 8MB。
const IMAGE_SSE_MAX_BUFFERED_BYTES: usize = 32 * 1024 * 1024;
// 包含 done、completed 中的重复图片以及其余事件，限制整条响应的累计字节。
const IMAGE_SSE_MAX_TOTAL_BYTES: usize = 3 * IMAGE_SSE_MAX_BUFFERED_BYTES;

#[derive(Debug, Clone)]
pub(crate) struct ImageUpstreamImage {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub ext: &'static str,
    pub mime: &'static str,
    pub revised_prompt: String,
    pub reported_model: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ImageUpstreamOutcome {
    pub images: Vec<ImageUpstreamImage>,
    pub invalid_images: usize,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub account_label: String,
}

#[derive(Debug)]
pub(crate) enum ImageUpstreamError {
    NoAccount,
    Upstream(String),
}

impl ImageUpstreamError {
    pub(crate) fn user_message(&self) -> String {
        match self {
            Self::NoAccount => {
                "没有可调度的 Codex 账号，请检查账号启用状态、令牌授权与额度冷却".to_string()
            }
            Self::Upstream(m) => m.clone(),
        }
    }
}

fn unsupported_model_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)the '([^']+)' model is not supported").expect("valid regex"))
}

/// 从 HTTP 400 响应体中提取被上游点名不支持的模型名（仅匹配明确模板，避免把正文提到的模型误判为不支持）。
pub(crate) fn codex_unsupported_model_from_body(body: &str) -> Option<String> {
    let re = unsupported_model_regex();
    let parsed = serde_json::from_str::<Value>(body);
    let json = parsed.as_ref().unwrap_or(&Value::Null);
    let candidates = [
        json.get("error")
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str),
        json.get("detail").and_then(Value::as_str),
        json.get("message").and_then(Value::as_str),
        parsed.is_err().then_some(body),
    ];
    for candidate in candidates.into_iter().flatten() {
        if candidate.trim().is_empty() {
            continue;
        }
        if let Some(cap) = re.captures(candidate).and_then(|c| c.get(1)) {
            let name = cap.as_str().trim();
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
    }
    None
}

fn mark_account_unauthorized(store: &super::account::AccountStore, account: &CodexAccount) {
    if !account.at_only() {
        store.update(account.id, |a| {
            a.state = AccountState::Unauthorized;
            a.last_error = Some("上游返回 401，令牌无效".to_string());
        });
    }
    store.record_error(account.id, "上游返回 401，令牌无效");
}

impl CodexService {
    /// 使用账号池执行一次生图（或图生图），处理驱动模型回退、账号轮换与成功用量记账。
    ///
    /// 外层调用方需自行用 `tokio::time::timeout` 包裹总超时（SSE body 读取不受 reqwest client 超时约束）。
    pub(crate) async fn generate_image_upstream(
        &self,
        job: &NormalizedJob,
        input_images: &[String],
    ) -> Result<ImageUpstreamOutcome, ImageUpstreamError> {
        let session_id = uuid::Uuid::new_v4().to_string();
        let mut tried_accounts: HashSet<u64> = HashSet::new();
        let mut last_err: Option<ImageUpstreamError> = None;

        for _ in 0..MAX_ACCOUNT_ATTEMPTS {
            let candidate = self
                .store
                .pick_prefer_paid(&tried_accounts, &[], true)
                .or_else(|| self.store.pick_prefer_paid(&tried_accounts, &[], false));
            let Some(mut account) = candidate else {
                break;
            };
            tried_accounts.insert(account.id);

            if account.expires_within(REFRESH_BEFORE_REQUEST_SECS)
                && !account.at_only()
                && let Ok(fresh) = self.refresh_account(account.id, false).await
            {
                account = fresh;
            }

            for driver in DRIVER_MODELS {
                let body = build_upstream_body(driver, job, input_images);
                match self
                    .send_via(&account, &body, &session_id, self.image_allowed)
                    .await
                {
                    Err(SendError::Blocked) => {
                        return Err(ImageUpstreamError::Upstream(
                            "当前设置不允许 Codex 生图，已停止发送".into(),
                        ));
                    }
                    Ok(response) => match read_image_sse(response).await {
                        Ok(mut outcome) => {
                            self.store.record_success(
                                account.id,
                                outcome.input_tokens,
                                outcome.output_tokens,
                            );
                            outcome.account_label = account.usage_label();
                            return Ok(outcome);
                        }
                        Err(e) => {
                            // HTTP 200 流内失败：send_via 未落账，这里只记一次错误，不换驱动/换号
                            self.store.record_error(account.id, &e.user_message());
                            return Err(e);
                        }
                    },
                    Err(SendError::Rejected {
                        status,
                        body: err_body,
                    }) => {
                        let code = status.as_u16();
                        if code == 400 {
                            if let Some(rejected_model) =
                                codex_unsupported_model_from_body(&err_body)
                                && rejected_model.eq_ignore_ascii_case(driver)
                            {
                                last_err = Some(ImageUpstreamError::Upstream(format!(
                                    "驱动模型 {driver} 不被当前账号支持"
                                )));
                                // 同一账号原地换下一个未拒绝的驱动模型重试
                                continue;
                            }
                            // 被拒的是 gpt-image-* 工具模型或普通参数/内容审核错误：直接失败，不换号不换驱动
                            return Err(ImageUpstreamError::Upstream(
                                "上游拒绝生图请求（HTTP 400），请检查模型和生成参数".into(),
                            ));
                        }
                        if code == 401 {
                            mark_account_unauthorized(&self.store, &account);
                            last_err = Some(ImageUpstreamError::Upstream(
                                "Codex 账号令牌未授权（401），已切换其他账号".to_string(),
                            ));
                        } else {
                            last_err = Some(ImageUpstreamError::Upstream(format!(
                                "上游生图请求失败（HTTP {code}）"
                            )));
                        }
                        // 401/403/429/5xx 中除 401 刷新失败分支外 send_via 均已落账，这里只换号不重复 record_error
                        break;
                    }
                    Err(SendError::Transport(_)) => {
                        last_err = Some(ImageUpstreamError::Upstream("连接生图上游失败".into()));
                        break;
                    }
                    Err(SendError::NoAccount) => break,
                }
            }
        }

        Err(last_err.unwrap_or_else(|| {
            if tried_accounts.is_empty() {
                ImageUpstreamError::NoAccount
            } else {
                ImageUpstreamError::Upstream(
                    "Codex 上游生图请求失败（候选账号或驱动模型均不可用）".to_string(),
                )
            }
        }))
    }
}

enum FoldResult {
    Continue,
    Completed(Value),
    StopStream,
}

fn fold_event(
    item: SseItem,
    by_index: &mut BTreeMap<i64, Value>,
) -> Result<FoldResult, ImageUpstreamError> {
    let SseItem::Event { name, mut data } = item else {
        return Ok(FoldResult::StopStream);
    };
    let kind = data["type"].as_str().unwrap_or(name.as_str());
    match kind {
        "response.output_item.done" => {
            let index = data["output_index"]
                .as_i64()
                .unwrap_or(by_index.len() as i64);
            if data["item"]["type"] == "image_generation_call" {
                by_index.insert(index, data["item"].take());
            }
            Ok(FoldResult::Continue)
        }
        "response.completed" => Ok(FoldResult::Completed(
            data.get_mut("response")
                .map(Value::take)
                .unwrap_or_default(),
        )),
        "response.incomplete" => Err(ImageUpstreamError::Upstream("上游生图未完成".into())),
        "response.failed" | "error" => Err(ImageUpstreamError::Upstream("上游生图失败".into())),
        _ => Ok(FoldResult::Continue),
    }
}

async fn read_image_sse(
    response: reqwest::Response,
) -> Result<ImageUpstreamOutcome, ImageUpstreamError> {
    let mut parser = SseParser::new_with_max_buffer(IMAGE_SSE_MAX_BUFFERED_BYTES);
    let mut upstream_stream = response.bytes_stream();
    let mut by_index: BTreeMap<i64, Value> = BTreeMap::new();
    let mut completed: Option<Value> = None;
    let mut remaining = IMAGE_SSE_MAX_TOTAL_BYTES;

    'outer: loop {
        match upstream_stream.next().await {
            Some(Ok(chunk)) => {
                remaining = remaining
                    .checked_sub(chunk.len())
                    .ok_or_else(|| ImageUpstreamError::Upstream("生图响应总量超限".into()))?;
                for item in parser.push(&chunk) {
                    match fold_event(item, &mut by_index)? {
                        FoldResult::Continue => {}
                        FoldResult::Completed(resp) => {
                            completed = Some(resp);
                            // 收到终态立即结束读取，不等待上游关闭连接
                            break 'outer;
                        }
                        FoldResult::StopStream => break 'outer,
                    }
                }
            }
            Some(Err(_)) => {
                return Err(ImageUpstreamError::Upstream("读取生图响应失败".into()));
            }
            None => {
                for item in parser.finish() {
                    match fold_event(item, &mut by_index)? {
                        FoldResult::Continue => {}
                        FoldResult::Completed(resp) => {
                            completed = Some(resp);
                            break;
                        }
                        FoldResult::StopStream => break,
                    }
                }
                break;
            }
        }
    }

    build_outcome_from_parts(completed, &by_index)
}

fn to_upstream_image(item: &Value, b64: &str) -> Option<ImageUpstreamImage> {
    let bytes = STANDARD.decode(b64).ok()?;
    let (width, height) = image_dimensions(&bytes);
    if width == 0 || height == 0 {
        return None;
    }
    let (ext, mime) = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") && &bytes[12..16] == b"IHDR" {
        ("png", "image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        ("jpg", "image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        ("gif", "image/gif")
    } else if bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        ("webp", "image/webp")
    } else {
        return None;
    };
    Some(ImageUpstreamImage {
        bytes,
        width,
        height,
        ext,
        mime,
        revised_prompt: item["revised_prompt"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_string(),
        reported_model: item["model"].as_str().unwrap_or("").trim().to_string(),
    })
}

fn build_outcome_from_parts(
    completed: Option<Value>,
    by_index: &BTreeMap<i64, Value>,
) -> Result<ImageUpstreamOutcome, ImageUpstreamError> {
    let output = completed
        .as_ref()
        .and_then(|resp| resp["output"].as_array())
        .into_iter()
        .flatten();
    let mut images = Vec::new();
    let mut invalid_images = 0;
    let mut seen_ids: HashSet<&str> = HashSet::new();
    let mut seen_b64: HashSet<&str> = HashSet::new();
    for item in by_index.values().chain(output) {
        if item["type"].as_str() != Some("image_generation_call") {
            continue;
        }
        let id = item["id"].as_str().filter(|id| !id.trim().is_empty());
        let raw = item["result"].as_str().unwrap_or_default().trim();
        let b64 = raw.split_once(";base64,").map_or(raw, |(_, s)| s.trim());
        if id.is_some_and(|key| seen_ids.contains(key)) || seen_b64.contains(b64) {
            continue;
        }
        if let Some(image) = to_upstream_image(item, b64) {
            seen_ids.extend(id);
            seen_b64.insert(b64);
            images.push(image);
        } else {
            invalid_images += 1;
        }
    }
    if images.is_empty() {
        if invalid_images > 0 {
            return Err(ImageUpstreamError::Upstream("上游图片数据无效".into()));
        }
        return Err(ImageUpstreamError::Upstream("上游未返回图片".into()));
    }

    let mut input_tokens = 0u64;
    let mut output_tokens = 0u64;
    if let Some(resp) = &completed {
        let image_usage =
            upstream::TokenUsage::from_response_usage(&resp["tool_usage"]["image_gen"]);
        let general_usage = upstream::TokenUsage::from_response_usage(&resp["usage"]);
        let chosen = if image_usage.input > 0 || image_usage.output > 0 {
            image_usage
        } else {
            general_usage
        };
        input_tokens = chosen.input;
        output_tokens = chosen.output;
    }

    Ok(ImageUpstreamOutcome {
        images,
        invalid_images,
        input_tokens,
        output_tokens,
        account_label: String::new(),
    })
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::path::Path;
    use std::sync::Arc;

    use chrono::Utc;

    use crate::codex::account::CodexAccount;
    use crate::model::config::TlsBackend;

    use super::CodexService;

    pub(crate) fn build_mock_service(
        dir: &Path,
        responses_url: &str,
        accounts: Vec<(String, Option<String>, &str)>,
    ) -> Arc<CodexService> {
        let mut svc =
            CodexService::build(dir.join("codex_accounts.json"), None, TlsBackend::Rustls).unwrap();
        svc.set_responses_url_for_test(responses_url.to_string());
        svc.image_allowed = || true;
        for (i, (access, refresh, plan)) in accounts.into_iter().enumerate() {
            let acct = CodexAccount {
                id: 0,
                email: format!("mock{i}@example.com"),
                chatgpt_account_id: format!("chatgpt-acct-{i}"),
                plan_type: plan.to_string(),
                access_token: access,
                refresh_token: refresh,
                expires_at: None,
                subscription_expires_at: None,
                disabled: false,
                state: crate::codex::account::AccountState::Active,
                last_error: None,
                cooldown_until: None,
                created_at: Utc::now() - chrono::Duration::minutes((i + 1) as i64 * 5),
                last_used_at: None,
                last_refresh_at: None,
                usage: Default::default(),
                stats: Default::default(),
            };
            svc.store.upsert(acct);
        }
        Arc::new(svc)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use axum::Json;
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::{IntoResponse, Response};
    use axum::routing::post;
    use serde_json::json;
    use tokio::sync::Mutex;

    use super::test_support::build_mock_service;
    use super::*;
    use crate::image_studio::model::{JobParams, NormalizedJob};

    struct TempDir(std::path::PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sample_job(prompt: &str) -> NormalizedJob {
        NormalizedJob {
            params: JobParams {
                prompt: prompt.into(),
                model: "gpt-image-2".into(),
                size: "1024x1024".into(),
                quality: "auto".into(),
                output_format: "png".into(),
                background: "auto".into(),
                style: String::new(),
            },
            mode: "generate".into(),
            template_id: None,
        }
    }

    fn tiny_png_b64() -> String {
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=".into()
    }

    fn done_sse(id: &str, idx: i64, b64: &str) -> String {
        format!(
            "event: response.output_item.done\ndata: {}\n\n",
            json!({
                "type": "response.output_item.done",
                "output_index": idx,
                "item": { "id": id, "type": "image_generation_call", "result": b64, "output_format": "png" }
            })
        )
    }

    fn completed_sse_empty_output() -> String {
        format!(
            "data: {}\n\n",
            json!({
                "type": "response.completed",
                "response": {
                    "output": [],
                    "tool_usage": { "image_gen": { "input_tokens": 20, "output_tokens": 1500 } }
                }
            })
        )
    }

    #[tokio::test]
    async fn invalid_images_are_not_counted_as_success() {
        let tmp = TempDir(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        std::fs::create_dir_all(&tmp.0).unwrap();
        let app = axum::Router::new().route(
            "/responses",
            post(|| async {
                let mut events = done_sse("bad", 0, "not-base64");
                events.push_str(&done_sse("text", 1, "SGVsbG8="));
                events.push_str(&done_sse("short", 2, "iVBORw0KGgo="));
                events.push_str(&completed_sse_empty_output());
                events
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/responses", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let svc = build_mock_service(&tmp.0, &url, vec![("t".into(), None, "plus")]);
        let result = svc
            .generate_image_upstream(&sample_job("无效图片"), &[])
            .await;
        server.abort();
        assert!(result.is_err());
        let account = &svc.store.list()[0];
        assert_eq!(account.stats.success_requests, 0);
        assert_eq!(account.stats.error_requests, 1);
    }

    #[tokio::test]
    async fn malformed_completed_payload_does_not_panic() {
        let end = "event: response.completed\ndata: []\n\n";
        let empty = axum::http::Response::new(end);
        assert!(read_image_sse(empty.into()).await.is_err());
        let events = done_sse("ok", 0, &tiny_png_b64()) + end;
        let response = axum::http::Response::new(events);
        let outcome = read_image_sse(response.into()).await.unwrap();
        assert_eq!(outcome.images.len(), 1);
    }

    #[tokio::test]
    async fn valid_images_survive_bad_siblings_and_eof() {
        let png = tiny_png_b64();
        let mut events = done_sse("bad", 0, "SGVsbG8=");
        events.push_str(&done_sse("ok", 1, &png));
        let data_url = format!("data:image/png;base64,{png}");
        events.push_str(&done_sse("copy", 2, &data_url));
        let response = axum::http::Response::new(events);
        let outcome = read_image_sse(response.into()).await.unwrap();
        assert_eq!(outcome.images.len(), 1);
    }

    #[tokio::test]
    async fn dedup_output_item_done_and_completed_and_record_usage_on_final_account() {
        let tmp = TempDir(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        std::fs::create_dir_all(&tmp.0).unwrap();
        let captured: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
        let cap_clone = captured.clone();

        let app = axum::Router::new().route(
            "/responses",
            post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let cap = cap_clone.clone();
                async move {
                    let auth = headers.get("authorization").unwrap().to_str().unwrap().to_string();
                    cap.lock().await.push((auth, body));
                    let b64 = tiny_png_b64();
                    let mut sse_text = String::new();
                    // 1) 先给 text 消息 done，再重复两次同一 image done，最后 completed.output 重复带同一项
                    sse_text.push_str(&format!(
                        "data: {}\n\n",
                        json!({"type":"response.output_item.done","output_index":0,"item":{"type":"message","content":[{"type":"output_text","text":"ok"}]}})
                    ));
                    sse_text.push_str(&done_sse("img-1", 1, &b64));
                    sse_text.push_str(&done_sse("img-1", 1, &b64));
                    sse_text.push_str(&format!(
                        "data: {}\n\n",
                        json!({"type":"response.completed","response":{"output":[{"id":"img-1","type":"image_generation_call","result":b64}],"tool_usage":{"image_gen":{"input_tokens":25,"output_tokens":1600}}}})
                    ));
                    Response::builder()
                        .status(200)
                        .header("content-type", "text/event-stream")
                        .body(axum::body::Body::from(sse_text))
                        .unwrap()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let svc = build_mock_service(
            &tmp.0,
            &format!("{base}/responses"),
            vec![("tok-1".into(), None, "plus")],
        );
        let outcome = svc
            .generate_image_upstream(&sample_job("画一只猫"), &[])
            .await
            .unwrap();
        assert_eq!(outcome.images.len(), 1, "同一 item 去重后只能有一张图");
        assert_eq!(outcome.input_tokens, 25);
        assert_eq!(outcome.output_tokens, 1600);
        assert!(outcome.account_label.contains("Codex #"));

        let caps = captured.lock().await;
        assert_eq!(caps.len(), 1);
        let (_, body) = &caps[0];
        assert_eq!(body["model"], "gpt-5.6-luna");
        assert_eq!(body["tools"][0]["model"], "gpt-image-2");
        assert_eq!(body["tools"][0]["action"], "generate");
        assert_eq!(body["tool_choice"]["type"], "image_generation");
        assert_eq!(body["store"], false);
        assert_eq!(body["stream"], true);

        let acct = &svc.store.list()[0];
        assert_eq!(acct.stats.success_requests, 1);
    }

    #[tokio::test]
    async fn returns_immediately_after_completed_without_waiting_for_eof() {
        let tmp = TempDir(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        std::fs::create_dir_all(&tmp.0).unwrap();

        let app = axum::Router::new().route(
            "/responses",
            post(|| async move {
                let (tx, rx) = tokio::sync::mpsc::channel::<Result<String, std::io::Error>>(4);
                let b64 = tiny_png_b64();
                let body = format!(
                    "{}{}",
                    done_sse("img-a", 0, &b64),
                    completed_sse_empty_output()
                );
                tokio::spawn(async move {
                    let _ = tx.send(Ok(body)).await;
                    // 发送完 completed 后继续保持连接不关闭，并每 50ms 发心跳
                    for _ in 0..40 {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        if tx.send(Ok(": keepalive\n\n".to_string())).await.is_err() {
                            break;
                        }
                    }
                });
                let stream = tokio_stream_from_rx(rx);
                Response::builder()
                    .status(200)
                    .header("content-type", "text/event-stream")
                    .body(axum::body::Body::from_stream(stream))
                    .unwrap()
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let svc = build_mock_service(
            &tmp.0,
            &format!("{base}/responses"),
            vec![("t".into(), None, "plus")],
        );
        let res = tokio::time::timeout(
            Duration::from_millis(800),
            svc.generate_image_upstream(&sample_job("测试"), &[]),
        )
        .await
        .expect("收到 completed 后应立即返回而不等待连接 EOF")
        .unwrap();
        assert_eq!(res.images.len(), 1);
    }

    // 用 futures::stream::unfold 把 mpsc receiver 转成 reqwest/axum Body 可消费的 Stream，无需 tokio-stream crate
    fn tokio_stream_from_rx(
        rx: tokio::sync::mpsc::Receiver<Result<String, std::io::Error>>,
    ) -> impl futures::Stream<Item = Result<bytes::Bytes, std::io::Error>> {
        futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|r| (r.map(bytes::Bytes::from), rx))
        })
    }

    #[tokio::test]
    async fn parses_large_9mb_frame_split_across_crlf_chunks() {
        let tmp = TempDir(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        std::fs::create_dir_all(&tmp.0).unwrap();
        let app = axum::Router::new().route(
            "/responses",
            post(|| async move {
                let mut png = STANDARD.decode(tiny_png_b64()).unwrap();
                png.resize(9 * 1024 * 1024 / 4 * 3, 0);
                let big_b64 = STANDARD.encode(png);
                let raw = format!(
                    "event: response.output_item.done\r\ndata: {}\r\n\r\ndata: {}\r\n\r\n",
                    json!({"type":"response.output_item.done","output_index":0,"item":{"id":"big","type":"image_generation_call","result":big_b64}}),
                    json!({"type":"response.completed","response":{"output":[]}})
                );
                let (tx, rx) = tokio::sync::mpsc::channel::<Result<bytes::Bytes, std::io::Error>>(8);
                tokio::spawn(async move {
                    for chunk in raw.as_bytes().chunks(100_003) {
                        if tx.send(Ok(bytes::Bytes::copy_from_slice(chunk))).await.is_err() {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                });
                let s = futures::stream::unfold(rx, |mut rx| async move {
                    rx.recv().await.map(|r| (r, rx))
                });
                Response::builder().status(200).body(axum::body::Body::from_stream(s)).unwrap()
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let svc = build_mock_service(
            &tmp.0,
            &format!("{base}/responses"),
            vec![("t".into(), None, "plus")],
        );
        let outcome = svc
            .generate_image_upstream(&sample_job("大图"), &[])
            .await
            .unwrap();
        assert_eq!(outcome.images.len(), 1);
        assert_eq!(outcome.images[0].bytes.len(), 9 * 1024 * 1024 / 4 * 3);
    }

    #[tokio::test]
    async fn rate_limit_429_cools_first_account_and_fails_over_to_next() {
        let tmp = TempDir(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        std::fs::create_dir_all(&tmp.0).unwrap();
        let app = axum::Router::new().route(
            "/responses",
            post(|headers: HeaderMap| async move {
                let auth = headers
                    .get("authorization")
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_string();
                if auth == "Bearer free-tok" {
                    return (
                        StatusCode::TOO_MANY_REQUESTS,
                        Json(json!({"error":{"message":"rate limit","resets_in_seconds":300}})),
                    )
                        .into_response();
                }
                Response::builder()
                    .status(200)
                    .body(axum::body::Body::from(format!(
                        "{}{}",
                        done_sse("i1", 0, &tiny_png_b64()),
                        completed_sse_empty_output()
                    )))
                    .unwrap()
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        // 只有一个 free 账号可用（另外一个设 disabled 排除付费优先干扰，验证 429 换号）
        let svc = build_mock_service(
            &tmp.0,
            &format!("{base}/responses"),
            vec![
                ("free-tok".into(), None, "plus"),
                ("good-tok".into(), None, "plus"),
            ],
        );
        // 让 free-tok（第一个账号）成为最久未使用从而先被选中
        let first_id = svc.store.list()[0].id;
        let _ = first_id;
        svc.store.update(svc.store.list()[0].id, |a| {
            a.last_used_at = Some(chrono::Utc::now() - chrono::Duration::hours(2));
        });
        svc.store.update(svc.store.list()[1].id, |a| {
            a.last_used_at = Some(chrono::Utc::now());
        });

        // free-tok 选不中（两个都是 plus，但第一个 last_used 最老先被选中）；确保第一个是返回 429 的那个 token
        let accounts = svc.store.list();
        let tok0_is_429 = svc.store.get(accounts[0].id).unwrap().access_token == "free-tok";
        if !tok0_is_429 {
            svc.store.update(accounts[0].id, |a| {
                a.last_used_at = Some(chrono::Utc::now() - chrono::Duration::hours(5));
            });
        }

        let outcome = svc
            .generate_image_upstream(&sample_job("429 换号"), &[])
            .await
            .unwrap();
        assert_eq!(outcome.images.len(), 1);
        let cooled = svc
            .store
            .list()
            .into_iter()
            .find(|a| a.access_token == "free-tok")
            .unwrap();
        assert!(cooled.cooldown_until.is_some(), "429 账号应被写入冷却");
        assert!(cooled.stats.rate_limit_hits >= 1);
        assert_eq!(outcome.input_tokens, 20, "成功记账应归属到第二个成功账号");
    }

    #[tokio::test]
    async fn next_account_retries_preferred_driver_after_all_rejected() {
        let tmp = TempDir(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        std::fs::create_dir_all(&tmp.0).unwrap();
        let app = axum::Router::new().route(
            "/responses",
            post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                let model = body["model"].as_str().unwrap();
                if headers["authorization"] == "Bearer first" {
                    return (
                        StatusCode::BAD_REQUEST,
                        format!("The '{model}' model is not supported"),
                    )
                        .into_response();
                }
                assert_eq!(model, "gpt-5.6-luna");
                format!(
                    "{}{}",
                    done_sse("img", 0, &tiny_png_b64()),
                    completed_sse_empty_output()
                )
                .into_response()
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/responses", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let svc = build_mock_service(
            &tmp.0,
            &url,
            vec![
                ("first".into(), None, "plus"),
                ("second".into(), None, "free"),
            ],
        );
        let result = svc
            .generate_image_upstream(&sample_job("换号"), &[])
            .await
            .unwrap();
        assert_eq!(result.images.len(), 1);
        let accounts = svc.store.list();
        assert_eq!(accounts[0].stats.error_requests, 5);
        assert_eq!(accounts[1].stats.success_requests, 1);
    }

    #[tokio::test]
    async fn disabled_after_driver_rejection_blocks_retry() {
        use std::sync::atomic::AtomicBool;
        static ALLOWED: AtomicBool = AtomicBool::new(true);
        let tmp = TempDir(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        std::fs::create_dir_all(&tmp.0).unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let requests = hits.clone();
        let app = axum::Router::new().route(
            "/responses",
            post(move || {
                let requests = requests.clone();
                async move {
                    requests.fetch_add(1, Ordering::SeqCst);
                    ALLOWED.store(false, Ordering::SeqCst);
                    (
                        StatusCode::BAD_REQUEST,
                        "The 'gpt-5.6-luna' model is not supported",
                    )
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/responses", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut svc = build_mock_service(&tmp.0, &url, vec![("t".into(), None, "plus")]);
        Arc::get_mut(&mut svc).unwrap().image_allowed = || ALLOWED.load(Ordering::SeqCst);
        let result = svc.generate_image_upstream(&sample_job("测试"), &[]).await;
        assert!(result.is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(svc.store.list()[0].stats.error_requests, 1);
    }

    #[tokio::test]
    async fn driver_model_400_rejection_retries_same_account_with_fallback_driver() {
        let tmp = TempDir(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        std::fs::create_dir_all(&tmp.0).unwrap();
        let bodies: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let bodies_c = bodies.clone();

        let app = axum::Router::new().route(
            "/responses",
            post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let b = bodies_c.clone();
                async move {
                    b.lock().await.push(body.clone());
                    let model = body["model"].as_str().unwrap_or("").to_string();
                    let is_first_account = headers.get("authorization").unwrap() == "Bearer acct0";
                    if is_first_account && model == "gpt-5.6-luna" {
                        return (
                            StatusCode::BAD_REQUEST,
                            Json(json!({"error":{"message": format!("The '{model}' model is not supported when using Codex with a ChatGPT account.")}})),
                        ).into_response();
                    }
                    Response::builder()
                        .status(200)
                        .body(axum::body::Body::from(format!("{}{}", done_sse("i1", 0, &tiny_png_b64()), completed_sse_empty_output())))
                        .unwrap()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let svc = build_mock_service(
            &tmp.0,
            &format!("{base}/responses"),
            vec![
                ("acct0".into(), None, "plus"),
                ("acct1".into(), None, "plus"),
            ],
        );
        let outcome = svc
            .generate_image_upstream(&sample_job("回退驱动"), &[])
            .await
            .unwrap();
        assert_eq!(outcome.images.len(), 1);
        let list = bodies.lock().await;
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["model"], "gpt-5.6-luna");
        assert_eq!(list[1]["model"], "gpt-5.5");
        // 验证账号没有换（同一账号内两次请求 chatgpt-account-id 一致）
        assert_eq!(
            outcome.account_label,
            svc.store
                .list()
                .into_iter()
                .find(|a| a.access_token == "acct0")
                .map(|a| a.usage_label())
                .unwrap_or_default()
        );
    }

    #[tokio::test]
    async fn non_driver_400_and_stream_failed_do_not_retry_or_switch_account() {
        let tmp = TempDir(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        std::fs::create_dir_all(&tmp.0).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_c = calls.clone();

        let calls_c2 = calls.clone();
        let app = axum::Router::new().route(
            "/responses",
            post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let c = calls_c2.clone();
                async move {
                    let n = c.fetch_add(1, Ordering::SeqCst);
                    let auth = headers.get("authorization").unwrap().to_str().unwrap();
                    if auth == "Bearer tool-bad" {
                        assert_eq!(body["model"], "gpt-5.6-luna");
                        return (
                            StatusCode::BAD_REQUEST,
                            Json(json!({"error":{"message":"The 'gpt-image-2' model is not supported"}})),
                        ).into_response();
                    }
                    if n.is_multiple_of(2) {
                        // HTTP 200 流内 failed
                        let ev = format!(
                            "data: {}\n\n",
                            json!({"type":"response.failed","response":{"error":{"message":"content policy violated"}}})
                        );
                        return Response::builder().status(200).body(axum::body::Body::from(ev)).unwrap();
                    }
                    Response::builder().status(200).body(axum::body::Body::from("data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"message\":\"policy\"}}}\n\n")).unwrap()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let svc = build_mock_service(
            &tmp.0,
            &format!("{base}/responses"),
            vec![
                ("tool-bad".into(), None, "plus"),
                ("other".into(), None, "plus"),
            ],
        );
        // 指定第一个账号 tool-bad 先选
        let accts = svc.store.list();
        let (first, second) = if accts[0].access_token == "tool-bad" {
            (accts[0].id, accts[1].id)
        } else {
            (accts[1].id, accts[0].id)
        };
        svc.store.update(first, |a| {
            a.last_used_at = Some(chrono::Utc::now() - chrono::Duration::hours(3))
        });
        svc.store
            .update(second, |a| a.last_used_at = Some(chrono::Utc::now()));

        let err = svc
            .generate_image_upstream(&sample_job("工具模型不支持"), &[])
            .await
            .unwrap_err();
        assert!(err.user_message().contains("HTTP 400"));
        assert!(!err.user_message().contains("gpt-image-2"));
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "工具模型 400 不得重试或换号"
        );

        // 第二个测试场景单独起一个只返回 response.failed 的服务
        let app2 = axum::Router::new().route(
            "/responses",
            post(move || {
                let c = calls_c.clone();
                async move {
                    c.fetch_add(1, Ordering::SeqCst);
                    Response::builder().status(200).body(axum::body::Body::from("data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"message\":\"policy violation detail\"}}}\n\n")).unwrap()
                }
            }),
        );
        let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base2 = format!("http://{}", listener2.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener2, app2).await.unwrap() });
        let tmp2 = TempDir(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        std::fs::create_dir_all(&tmp2.0).unwrap();
        let svc2 = build_mock_service(
            &tmp2.0,
            &format!("{base2}/responses"),
            vec![("a".into(), None, "plus"), ("b".into(), None, "plus")],
        );
        let before = calls.load(Ordering::SeqCst);
        let err2 = svc2
            .generate_image_upstream(&sample_job("流内失败"), &[])
            .await
            .unwrap_err();
        assert_eq!(err2.user_message(), "上游生图失败");
        assert!(svc2.store.list().iter().all(|a| {
            !a.last_error
                .as_deref()
                .unwrap_or_default()
                .contains("policy violation detail")
        }));
        assert_eq!(
            calls.load(Ordering::SeqCst),
            before + 1,
            "HTTP 200 流内失败不换号不换驱动"
        );
        // 流内失败只调一次 record_error
        let total_errors: u64 = svc2
            .store
            .list()
            .iter()
            .map(|a| a.stats.error_requests)
            .sum();
        assert_eq!(total_errors, 1);
        assert_eq!(
            svc2.store
                .list()
                .iter()
                .map(|a| a.stats.success_requests)
                .sum::<u64>(),
            0
        );
    }

    #[tokio::test]
    async fn refresh_failure_401_marks_account_and_switches_to_next() {
        let tmp = TempDir(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        std::fs::create_dir_all(&tmp.0).unwrap();

        // 验证 AT-only 账号返回 401：send_via 内部把 state 标为 Unauthorized 并触发外层换号。
        // 带 refresh_token 的 401 刷新失败路径需请求 OpenAI 域名无法在本机安全 mock，外层分支逻辑与 AT-only 一致。
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app_clean = axum::Router::new().route(
            "/responses",
            post(|headers: HeaderMap| async move {
                let auth = headers.get("authorization").unwrap().to_str().unwrap();
                if auth == "Bearer stale-at" {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                Response::builder()
                    .status(200)
                    .body(axum::body::Body::from(format!(
                        "{}{}",
                        done_sse("i1", 0, &tiny_png_b64()),
                        completed_sse_empty_output()
                    )))
                    .unwrap()
            }),
        );
        tokio::spawn(async move { axum::serve(listener, app_clean).await.unwrap() });

        let svc = build_mock_service(
            &tmp.0,
            &format!("{base}/responses"),
            vec![
                ("stale-at".into(), None, "plus"),
                ("good-at".into(), None, "plus"),
            ],
        );
        let accts = svc.store.list();
        let stale_id = accts
            .iter()
            .find(|a| a.access_token == "stale-at")
            .unwrap()
            .id;
        let good_id = accts
            .iter()
            .find(|a| a.access_token == "good-at")
            .unwrap()
            .id;
        svc.store.update(stale_id, |a| {
            a.last_used_at = Some(chrono::Utc::now() - chrono::Duration::hours(4))
        });
        svc.store
            .update(good_id, |a| a.last_used_at = Some(chrono::Utc::now()));

        let outcome = svc
            .generate_image_upstream(&sample_job("401 换号"), &[])
            .await
            .unwrap();
        assert_eq!(outcome.images.len(), 1);
        let stale = svc.store.get(stale_id).unwrap();
        assert_eq!(stale.state, AccountState::Unauthorized);
        assert!(stale.last_error.as_deref().unwrap_or("").contains("401"));
        assert_eq!(stale.stats.error_requests, 1);
    }

    #[tokio::test]
    async fn stream_errors_and_empty_output_do_not_echo_content() {
        let marker = "private-fixture";
        for event in [
            json!({"type":"error","message":marker}),
            json!({"type":"response.incomplete","response":{"incomplete_details":{"reason":marker}}}),
            json!({"type":"response.output_text.delta","delta":marker}),
            json!({"type":"response.completed","response":{"output":[
                {"type":"message","content":[{"type":"output_text","text":marker}]}
            ]}}),
        ] {
            let response = axum::http::Response::new(format!("data: {event}\n\n"));
            let error = read_image_sse(response.into()).await.unwrap_err();
            assert!(!error.user_message().contains(marker));
        }
    }

    #[test]
    fn unsupported_model_regex_only_matches_exact_template() {
        let echoed = json!({
            "error": {"message": "invalid size"},
            "input": "The 'gpt-5.6-luna' model is not supported"
        });
        assert_eq!(codex_unsupported_model_from_body(&echoed.to_string()), None);
        assert_eq!(
            codex_unsupported_model_from_body(
                r#"{"error":{"message":"The 'gpt-5.6-luna' model is not supported when using Codex"}}"#
            ),
            Some("gpt-5.6-luna".to_string())
        );
        assert_eq!(
            codex_unsupported_model_from_body("plain text THE 'Gpt-X' MODEL IS NOT SUPPORTED"),
            Some("Gpt-X".to_string())
        );
        assert_eq!(
            codex_unsupported_model_from_body(
                r#"{"error":{"message":"Invalid prompt referencing gpt-5.6-luna"}}"#
            ),
            None
        );
    }

    #[tokio::test]
    async fn prefers_paid_account_over_free_in_pool_pick() {
        let tmp = TempDir(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        std::fs::create_dir_all(&tmp.0).unwrap();
        let used_tokens: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let u = used_tokens.clone();
        let app = axum::Router::new().route(
            "/responses",
            post(move |headers: HeaderMap| {
                let u = u.clone();
                async move {
                    u.lock().await.push(
                        headers
                            .get("authorization")
                            .unwrap()
                            .to_str()
                            .unwrap()
                            .to_string(),
                    );
                    Response::builder()
                        .status(200)
                        .body(axum::body::Body::from(format!(
                            "{}{}",
                            done_sse("i1", 0, &tiny_png_b64()),
                            completed_sse_empty_output()
                        )))
                        .unwrap()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let svc = build_mock_service(
            &tmp.0,
            &format!("{base}/responses"),
            vec![
                ("free-at".into(), None, "free"),
                ("plus-at".into(), None, "plus"),
            ],
        );
        // 让 free 账号 last_used_at 更老，验证付费优先仍会先选 plus
        let free_id = svc
            .store
            .list()
            .iter()
            .find(|a| a.access_token == "free-at")
            .unwrap()
            .id;
        let plus_id = svc
            .store
            .list()
            .iter()
            .find(|a| a.access_token == "plus-at")
            .unwrap()
            .id;
        svc.store.update(free_id, |a| a.last_used_at = None);
        svc.store
            .update(plus_id, |a| a.last_used_at = Some(chrono::Utc::now()));

        let _ = svc
            .generate_image_upstream(&sample_job("付费优先"), &[])
            .await
            .unwrap();
        assert_eq!(used_tokens.lock().await[0], "Bearer plus-at");

        // 将 plus 账号禁用后，应回落到 free 账号
        svc.store.update(plus_id, |a| a.disabled = true);
        let _ = svc
            .generate_image_upstream(&sample_job("回落 free"), &[])
            .await
            .unwrap();
        assert_eq!(used_tokens.lock().await[1], "Bearer free-at");
    }
}
