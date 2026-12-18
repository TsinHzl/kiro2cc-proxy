// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 单账号连通性探针：只向指定账号发送一次最小对话请求，不参与账号池故障转移。
//!
//! 与 `call_api_stream` 的区别：
//! - 账号由调用方指定（`MultiTokenManager::acquire_token_for_id`），失败时不切换其它账号，
//!   否则「测试账号 A」的结果可能来自账号 B；
//! - 不写用量、不累加失败次数、不改账号健康状态——探针不应污染统计与封禁判定；
//! - 请求改写、请求头、端点选择、并发许可与 `cliProtocol` 形态与真实链路共用同一批构件。
//!
//! 返回的字节流在后台任务中解码，逐条通过 channel 交给 SSE handler；
//! 客户端断开（receiver drop）时立即停止，避免继续消耗 credits。

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use futures::StreamExt;
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::kiro::endpoint::BUCKET_THROTTLE_DURATION;
use crate::kiro::model::events::Event;
use crate::kiro::parser::decoder::EventStreamDecoder;
use crate::kiro::token_manager::CallContext;

use super::core::KiroProvider;

/// 探针通道容量：上游通常数十到数百帧，32 足够平滑读取节奏
const PROBE_CHANNEL_CAPACITY: usize = 32;
/// 上游错误体透给前端时的截断长度（字符）
const UPSTREAM_ERROR_PREVIEW_CHARS: usize = 500;
/// 探针整体超时：够慢模型出首字，又不至于让连接常驻（正常链路为 1000s）
const PROBE_TIMEOUT_SECS: u64 = 60;

/// 探针输出：后台解码任务推给 SSE handler 的增量
#[derive(Debug, Clone)]
pub enum ProbeOutcome {
    /// 增量可见文本
    Delta(String),
    /// 上游计费事件中的 credits
    Credits(f64),
    /// 终止性失败（请求未发出 / 上游非 2xx / 错误帧 / 解码中断 / 无输出）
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
    /// 是否正常读到上游流末尾并收到模型输出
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
    /// 账号不存在、token 刷新失败、端点全封、HTTP 非 2xx、断流、解码失败与空输出
    /// 统一通过 `ProbeOutcome::Failed` 返回，调用方无需区分同步/异步两类错误。
    pub fn probe_account(
        self: &Arc<Self>,
        credential_id: u64,
        request_body: String,
    ) -> TestConnectionProbe {
        let (tx, receiver) = mpsc::channel(PROBE_CHANNEL_CAPACITY);
        let (stats_tx, stats) = oneshot::channel();
        // 复用同一个 provider：并发信号量与端点级 429 桶必须与正常流量共享，
        // 否则探针会绕开全局限流并另记一套桶状态。
        tokio::spawn(Self::drive_probe(
            Arc::clone(self),
            credential_id,
            request_body,
            tx,
            stats_tx,
        ));
        TestConnectionProbe { receiver, stats }
    }

    /// 后台驱动：客户端断开（receiver drop）时立即放弃，覆盖发包与读流两个阶段
    async fn drive_probe(
        provider: Arc<Self>,
        credential_id: u64,
        request_body: String,
        tx: mpsc::Sender<ProbeOutcome>,
        stats_tx: oneshot::Sender<ProbeStats>,
    ) {
        let closed = {
            let tx = tx.clone();
            async move {
                // 仅需等待接收端全部 drop，不发送任何内容
                tx.closed().await;
            }
        };
        tokio::select! {
            biased;
            _ = closed => {}
            _ = Self::run_probe(provider, credential_id, request_body, tx, stats_tx) => {}
        }
    }

    /// 发包 → 读流 → 事件分发；所有异常路径都以 `ok: false` 收尾
    async fn run_probe(
        provider: Arc<Self>,
        credential_id: u64,
        request_body: String,
        tx: mpsc::Sender<ProbeOutcome>,
        stats_tx: oneshot::Sender<ProbeStats>,
    ) {
        let started = Instant::now();
        let mut credits: Option<f64> = None;
        let mut first_token_at: Option<Instant> = None;

        let response = match provider
            .send_probe_request(credential_id, &request_body)
            .await
        {
            Ok(resp) => resp,
            Err(e) => {
                Self::finish_failed(
                    &tx,
                    stats_tx,
                    started,
                    first_token_at,
                    credits,
                    e.to_string(),
                )
                .await;
                return;
            }
        };

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            let preview: String = body.chars().take(UPSTREAM_ERROR_PREVIEW_CHARS).collect();
            Self::finish_failed(
                &tx,
                stats_tx,
                started,
                first_token_at,
                credits,
                format!("上游返回 {status}: {preview}"),
            )
            .await;
            return;
        }

        let mut decoder = EventStreamDecoder::new();
        let mut stream = response.bytes_stream();
        let mut failure: Option<String> = None;
        'read: while let Some(chunk) = stream.next().await {
            let chunk = match chunk {
                Ok(chunk) => chunk,
                Err(e) => {
                    failure = Some(format!("上游响应读取失败: {e}"));
                    break 'read;
                }
            };
            for result in decoder.decode_chunk(&chunk) {
                let event = match result.and_then(Event::from_frame) {
                    Ok(event) => event,
                    Err(e) => {
                        failure = Some(format!("上游事件解码失败: {e}"));
                        break 'read;
                    }
                };
                if let Some(message) = event.failure_message() {
                    failure = Some(message);
                    break 'read;
                }
                if let Some(outcome) = Self::handle_event(event, &mut credits) {
                    first_token_at.get_or_insert_with(Instant::now);
                    // 客户端已断开：停止读取上游，避免继续消耗 credits
                    if tx.send(outcome).await.is_err() {
                        return;
                    }
                }
            }
        }

        // 尾帧不完整 / 2xx 空流 / 只有 metering 没有模型输出，都不算连通
        if failure.is_none()
            && let Err(e) = decoder.finish_eof()
        {
            failure = Some(format!("上游尾帧不完整: {e}"));
        }
        if failure.is_none() && first_token_at.is_none() {
            failure = Some("未收到模型回复".to_string());
        }
        if let Some(message) = failure {
            Self::finish_failed(&tx, stats_tx, started, first_token_at, credits, message).await;
            return;
        }

        let _ = stats_tx.send(ProbeStats {
            duration_ms: started.elapsed().as_millis() as u64,
            first_token_ms: elapsed_ms(first_token_at, started),
            credits,
            ok: true,
        });
    }

    /// 事件 → 待推送增量；其余事件（引用、上下文占用等）与探针结论无关
    fn handle_event(event: Event, credits: &mut Option<f64>) -> Option<ProbeOutcome> {
        match event {
            Event::AssistantResponse(resp) if !resp.content.is_empty() => {
                Some(ProbeOutcome::Delta(resp.content))
            }
            Event::Metering(metering) => {
                *credits = Some(metering.usage);
                Some(ProbeOutcome::Credits(metering.usage))
            }
            _ => None,
        }
    }

    /// 统一失败收尾：推送 `Failed` 并上报 `ok = false`
    async fn finish_failed(
        tx: &mpsc::Sender<ProbeOutcome>,
        stats_tx: oneshot::Sender<ProbeStats>,
        started: Instant,
        first_token_at: Option<Instant>,
        credits: Option<f64>,
        message: String,
    ) {
        let _ = tx.send(ProbeOutcome::Failed(message)).await;
        let _ = stats_tx.send(ProbeStats {
            duration_ms: started.elapsed().as_millis() as u64,
            first_token_ms: elapsed_ms(first_token_at, started),
            credits,
            ok: false,
        });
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

        // 与正常请求共用全局 / 单账号并发名额，避免探针绕开限流抢占上游
        let _global = self.concurrency_limit.acquire().await?;
        let _account = self.semaphore_for(ctx.id).acquire_owned().await?;

        let response = client
            .post(&url)
            .headers(headers)
            .body(body)
            .timeout(Duration::from_secs(PROBE_TIMEOUT_SECS))
            .send()
            .await?;

        // 端点级 429 与正常链路同口径写回共享桶（账号级限流按账号计速率，封桶无助于解除）
        if response.status().as_u16() == 429 {
            let error_body = response.text().await.unwrap_or_default();
            if !Self::is_account_rate_limited(&error_body) {
                self.endpoint_registry
                    .throttle(ctx.id, endpoint.name, BUCKET_THROTTLE_DURATION);
            }
            anyhow::bail!("上游限流 429: {error_body}");
        }
        Ok(response)
    }
}

/// 首字延迟：相对请求发出时刻的毫秒数
fn elapsed_ms(at: Option<Instant>, started: Instant) -> Option<u64> {
    at.map(|t| t.saturating_duration_since(started).as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kiro::model::events::{AssistantResponseEvent, MeteringEvent};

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
        let at = started + Duration::from_millis(42);
        assert_eq!(elapsed_ms(Some(at), started), Some(42));
    }

    #[test]
    fn handle_event_emits_delta_for_non_empty_content() {
        let mut credits = None;
        let event = Event::AssistantResponse(AssistantResponseEvent {
            content: "pong".to_string(),
            model_id: "claude-sonnet-4.5".to_string(),
        });
        let outcome = KiroProvider::handle_event(event, &mut credits);
        assert!(matches!(outcome, Some(ProbeOutcome::Delta(text)) if text == "pong"));
        assert!(credits.is_none());
    }

    #[test]
    fn handle_event_skips_empty_content() {
        let mut credits = None;
        let event = Event::AssistantResponse(AssistantResponseEvent::default());
        assert!(KiroProvider::handle_event(event, &mut credits).is_none());
    }

    #[test]
    fn handle_event_records_metering_credits() {
        let mut credits = None;
        let event = Event::Metering(MeteringEvent {
            unit: "credit".to_string(),
            unit_plural: "credits".to_string(),
            usage: 0.25,
            cache_read_input_tokens: None,
            cache_creation_input_tokens: None,
        });
        let outcome = KiroProvider::handle_event(event, &mut credits);
        assert!(
            matches!(outcome, Some(ProbeOutcome::Credits(c)) if (c - 0.25).abs() < f64::EPSILON)
        );
        assert_eq!(credits, Some(0.25));
    }
}
