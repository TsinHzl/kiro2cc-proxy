// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 单账号连通性探针：只向指定账号发送一次最小对话请求，不参与账号池故障转移。
//!
//! 与 `call_api_stream` 的区别：
//! - 账号由调用方指定（`MultiTokenManager::acquire_token_for_id`），失败时不切换其它账号，
//!   否则「测试账号 A」的结果可能来自账号 B；
//! - 不写用量、不累加失败次数、不改账号健康状态——探针不应污染统计与封禁判定；
//! - 请求改写、请求头、端点选择与 `cliProtocol` 形态与真实链路共用同一批构件。
//!
//! 返回的字节流在后台任务中解码，逐条通过 channel 交给 SSE handler，
//! 客户端断开时停止读取上游，避免继续消耗 credits。

use std::sync::Arc;
use std::time::Instant;

use anyhow::Context;
use futures::StreamExt;
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::kiro::model::events::Event;
use crate::kiro::parser::decoder::EventStreamDecoder;
use crate::kiro::token_manager::CallContext;

use super::core::KiroProvider;

/// 探针通道容量：上游通常数十到数百帧，32 足够平滑读取节奏
const PROBE_CHANNEL_CAPACITY: usize = 32;
/// 上游错误体透给前端时的截断长度（字符）
const UPSTREAM_ERROR_PREVIEW_CHARS: usize = 500;

/// 探针输出：后台解码任务推给 SSE handler 的增量
#[derive(Debug, Clone)]
pub enum ProbeOutcome {
    /// 增量可见文本
    Delta(String),
    /// 上游计费事件中的 credits
    Credits(f64),
    /// 终止性失败（请求未发出 / 上游非 2xx / 错误帧 / 解码中断）
    Failed(String),
}

/// 探针统计：后台任务结束时一次性返回
#[derive(Debug, Clone, Copy, Default)]
pub struct ProbeStats {
    /// 端到端耗时（毫秒）
    pub duration_ms: u64,
    /// 首字延迟（毫秒）
    pub first_token_ms: Option<u64>,
    /// 上游 credits
    pub credits: Option<f64>,
    /// 是否正常读到上游流末尾
    pub ok: bool,
}

/// 探针句柄：SSE handler 消费 `receiver`，流结束后从 `stats` 读取统计
pub struct TestConnectionProbe {
    pub receiver: mpsc::Receiver<ProbeOutcome>,
    pub stats: oneshot::Receiver<ProbeStats>,
}

impl KiroProvider {
    /// 向指定账号发送一次最小对话请求（`request_body` 为已转换好的 Kiro 请求体）
    ///
    /// 账号不存在、token 刷新失败、端点全封、HTTP 非 2xx 等错误统一通过
    /// `ProbeOutcome::Failed` 返回，调用方无需区分同步/异步两类错误。
    pub fn probe_account(
        self: &Arc<Self>,
        credential_id: u64,
        request_body: String,
    ) -> TestConnectionProbe {
        let (tx, receiver) = mpsc::channel(PROBE_CHANNEL_CAPACITY);
        let (stats_tx, stats) = oneshot::channel();
        // 复用同一个 provider：并发信号量与端点级 429 桶必须与正常流量共享，
        // 否则探针会绕开全局限流并另记一套桶状态。
        let provider = Arc::clone(self);

        tokio::spawn(async move {
            let started = Instant::now();
            let mut credits: Option<f64> = None;
            let mut first_token_at: Option<Instant> = None;

            let response = match provider
                .send_probe_request(credential_id, &request_body)
                .await
            {
                Ok(resp) => resp,
                Err(e) => {
                    let _ = tx.send(ProbeOutcome::Failed(e.to_string())).await;
                    let _ = stats_tx.send(ProbeStats {
                        duration_ms: started.elapsed().as_millis() as u64,
                        ..Default::default()
                    });
                    return;
                }
            };

            let status = response.status();
            if !status.is_success() {
                let body = response.text().await.unwrap_or_default();
                let preview: String = body.chars().take(UPSTREAM_ERROR_PREVIEW_CHARS).collect();
                let _ = tx
                    .send(ProbeOutcome::Failed(format!(
                        "上游返回 {status}: {preview}"
                    )))
                    .await;
                let _ = stats_tx.send(ProbeStats {
                    duration_ms: started.elapsed().as_millis() as u64,
                    ..Default::default()
                });
                return;
            }

            let mut decoder = EventStreamDecoder::new();
            let mut stream = response.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let Ok(chunk) = chunk else { break };
                for result in decoder.decode_chunk(&chunk) {
                    let Ok(frame) = result else { continue };
                    let Ok(event) = Event::from_frame(frame) else {
                        continue;
                    };
                    if let Some(message) = event.failure_message() {
                        let _ = tx.send(ProbeOutcome::Failed(message)).await;
                        let _ = stats_tx.send(ProbeStats {
                            duration_ms: started.elapsed().as_millis() as u64,
                            first_token_ms: elapsed_ms(first_token_at, started),
                            credits,
                            ok: false,
                        });
                        return;
                    }
                    match event {
                        Event::AssistantResponse(resp) if !resp.content.is_empty() => {
                            first_token_at.get_or_insert_with(Instant::now);
                            if tx.send(ProbeOutcome::Delta(resp.content)).await.is_err() {
                                // 客户端已断开：停止读取上游，避免继续消耗 credits
                                return;
                            }
                        }
                        Event::Metering(metering) => {
                            credits = Some(metering.usage);
                            let _ = tx.send(ProbeOutcome::Credits(metering.usage)).await;
                        }
                        _ => {}
                    }
                }
            }

            let _ = stats_tx.send(ProbeStats {
                duration_ms: started.elapsed().as_millis() as u64,
                first_token_ms: elapsed_ms(first_token_at, started),
                credits,
                ok: true,
            });
        });

        TestConnectionProbe { receiver, stats }
    }

    /// 组装并发送一次探针请求（与 `call_api_with_retry` 的单次尝试同形态，但不重试）
    async fn send_probe_request(
        &self,
        credential_id: u64,
        request_body: &str,
    ) -> anyhow::Result<reqwest::Response> {
        let (credentials, token) = self
            .token_manager
            .acquire_token_for_id(credential_id)
            .await?;
        let ctx = CallContext {
            id: credential_id,
            // 探针不参与 metering 结算，身份版本号不参与判定
            identity_version: 0,
            credentials,
            token,
        };
        let endpoint = self
            .select_endpoint(&ctx.credentials, 0)
            .context("该账号的全部上游端点均处于限流封禁状态")?;
        let cli = self.token_manager.cli_protocol();
        let body = Self::rewrite_request_body(request_body, &ctx.credentials, false, cli);
        let agent_mode = Self::extract_agent_task_type_from_request(&body);
        let invocation_id = Uuid::new_v4().to_string();
        let headers = self.build_headers_with_mode(
            &ctx,
            agent_mode,
            0,
            &endpoint,
            cli.then_some(invocation_id.as_str()),
            cli,
        )?;
        let client = self.client_for(&ctx.credentials, true)?;
        let url = self.base_url_for(&endpoint, cli);
        Ok(client.post(&url).headers(headers).body(body).send().await?)
    }
}

/// 首字延迟：相对请求发出时刻的毫秒数
fn elapsed_ms(at: Option<Instant>, started: Instant) -> Option<u64> {
    at.map(|t| t.saturating_duration_since(started).as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_stats_default_is_failure_shape() {
        let stats = ProbeStats::default();
        assert_eq!(stats.duration_ms, 0);
        assert!(stats.first_token_ms.is_none());
        assert!(stats.credits.is_none());
        assert!(!stats.ok);
    }

    #[test]
    fn probe_outcome_keeps_delta_text_verbatim() {
        let outcome = ProbeOutcome::Delta("pong".to_string());
        assert!(matches!(outcome, ProbeOutcome::Delta(text) if text == "pong"));
    }

    #[test]
    fn elapsed_ms_is_relative_to_start() {
        let started = Instant::now();
        assert!(elapsed_ms(None, started).is_none());
        let at = started + std::time::Duration::from_millis(42);
        assert_eq!(elapsed_ms(Some(at), started), Some(42));
    }
}
