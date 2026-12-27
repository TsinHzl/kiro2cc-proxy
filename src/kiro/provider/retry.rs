//! 重试与故障转移：端点选择（select_endpoint）与 call_api_with_retry 多账号多轮重试。
use std::collections::HashMap;
use std::time::Instant;

use tokio::time::sleep;
use uuid::Uuid;

use crate::kiro::endpoint::{BUCKET_THROTTLE_DURATION, Endpoint, EndpointName};
use crate::kiro::machine_id;
use crate::kiro::model::credentials::KiroCredentials;

use super::core::{KiroProvider, MAX_RETRIES_PER_CREDENTIAL, MAX_TOTAL_RETRIES};
use super::diagnostics;
use super::errors::{ThrottleAction, UpstreamThrottled};

/// 仅保留上游明确给出的输入计数和限制，不携带可能回显提示词的原文。
#[derive(Debug)]
pub(crate) struct InputTooLong(Option<(u64, u64)>);

impl InputTooLong {
    pub(crate) fn from_bad_request(body: &str) -> Option<Self> {
        let value = serde_json::from_str::<serde_json::Value>(body).ok();
        let detail = value
            .as_ref()
            .map(|v| v.get("error").filter(|e| e.is_object()).unwrap_or(v));
        let message = detail
            .and_then(|d| d["message"].as_str())
            .unwrap_or(body)
            .trim();
        if let Some(rest) = message.strip_prefix("prompt is too long:") {
            let counts = rest
                .trim_start()
                .strip_suffix(" maximum")
                .and_then(|s| s.split_once(" tokens > "))
                .and_then(|(n, max)| Some((n.parse::<u64>().ok()?, max.parse::<u64>().ok()?)))
                .filter(|(n, max)| *max > 0 && n > max);
            return Some(Self(counts));
        }
        let exceeded = detail.is_some_and(|d| d["reason"] == "CONTENT_LENGTH_EXCEEDS_THRESHOLD")
            || message == "CONTENT_LENGTH_EXCEEDS_THRESHOLD"
            || message == "prompt is too long"
            || message.starts_with("Input is too long");
        exceeded.then_some(Self(None))
    }
}

impl std::fmt::Display for InputTooLong {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some((n, max)) => write!(f, "prompt is too long: {n} tokens > {max} maximum"),
            None => f.write_str(
                "prompt is too long: upstream input limit exceeded. Compact the conversation or shorten the input before retrying.",
            ),
        }
    }
}

impl std::error::Error for InputTooLong {}

/// 返回该账号本次请求内的尝试序号（从 0 开始）并加一
pub(super) fn next_cred_attempt(attempts: &mut HashMap<u64, usize>, credential_id: u64) -> usize {
    let n = attempts.entry(credential_id).or_insert(0);
    let cur = *n;
    *n += 1;
    cur
}

impl KiroProvider {
    pub(crate) fn select_endpoint(
        &self,
        credentials: &KiroCredentials,
        attempt: usize,
    ) -> Option<Endpoint> {
        let region = credentials.effective_api_region(self.token_manager.config());
        let endpoints = credentials.effective_endpoints(region);
        if endpoints.is_empty() {
            return None;
        }
        let len = endpoints.len();
        // 起点 attempt 偏移（attempt % len），轮询保证单账号内多次 attempt 走不同端点
        let start = attempt % len;
        for i in 0..len {
            let candidate = &endpoints[(start + i) % len];
            if !self
                .endpoint_registry
                .is_throttled(credentials.id.unwrap_or(0), candidate.name)
            {
                return Some(candidate.clone());
            }
        }
        None
    }

    /// 内部方法：带重试逻辑的 API 调用
    ///
    /// 重试策略：
    /// - 每个账号最多重试 MAX_RETRIES_PER_CREDENTIAL 次
    /// - 总重试次数 = min(可用池大小 × 每账号重试次数, MAX_TOTAL_RETRIES)
    /// - 硬上限 9 次，避免无限重试
    /// - 当可用池 ≤ 1 时，仅重试 3 次；429 优先按上游等待提示（> 20s 直接返回），
    ///   账号级限流无提示时按 1s/2s 退避
    /// - 单账号内 3 次 attempts 之间切换多端点（不消耗切账号配额）
    pub(crate) async fn call_api_with_retry(
        &self,
        request_body: &str,
        is_stream: bool,
        is_compact: bool,
        thinking_adaptive_requested: bool,
        bound_ids: &[u64],
    ) -> anyhow::Result<(reqwest::Response, u64, u64)> {
        // 单遍零 DOM 提取 model / continuation_id / agent_mode，避免 3 次全量解析数 MB 请求体
        let (model, continuation_id, agent_mode) = Self::extract_request_meta(request_body);
        self.token_manager
            .refresh_model_support_if_stale(model.as_deref(), bound_ids)
            .await;

        let use_long_timeout = is_stream || is_compact;
        let effective_pool = self.retry_pool_size(bound_ids);
        let max_retries = (effective_pool * MAX_RETRIES_PER_CREDENTIAL).min(MAX_TOTAL_RETRIES);
        let small_pool = effective_pool <= 1;
        let mut last_error: Option<anyhow::Error> = None;
        let api_type = if is_stream { "流式" } else { "非流式" };

        // 本次请求内已限流的账号：重试时避开，但不销毁 sticky 绑定
        let mut throttled_in_request: Vec<u64> = Vec::new();
        // cliProtocol：请求入口快照一次开关，所有重试共用同一形态（热切换只影响之后的新请求）；
        // 同一请求的所有尝试共用一个 invocation-id，尝试序号按账号分别计数
        let cli = self.token_manager.cli_protocol();
        let invocation_id = Uuid::new_v4().to_string();
        let mut cred_attempts: HashMap<u64, usize> = HashMap::new();

        for attempt in 0..max_retries {
            // 获取调用上下文（优先路由到同一会话的缓存账号）
            let ctx = match self
                .token_manager
                .acquire_context_sticky(
                    model.as_deref(),
                    bound_ids,
                    continuation_id.as_deref(),
                    &throttled_in_request,
                )
                .await
            {
                Ok(c) => c,
                Err(e) => {
                    if e.is::<crate::kiro::token_manager::PermanentSelectionError>() {
                        return Err(e);
                    }
                    last_error = Some(e);
                    if attempt + 1 < max_retries {
                        sleep(Self::retry_delay(attempt)).await;
                    }
                    continue;
                }
            };

            // RPM 硬限制：精确等待或多账号时 skip（先于并发 permit 获取，避免等待期间占用账号级并发槛位）
            let rpm_ok = self.wait_for_rpm_gate(ctx.id, "").await;
            if !rpm_ok && !small_pool {
                tracing::info!("[RPM-GATE] credential={} RPM 满，跳过切换下一账号", ctx.id);
                self.token_manager.report_throttled_for_rotation(ctx.id);
                if let Some(cid) = continuation_id.as_deref() {
                    self.token_manager.report_sticky_throttled(cid, ctx.id);
                }
                if !throttled_in_request.contains(&ctx.id) {
                    throttled_in_request.push(ctx.id);
                }
                last_error = Some(anyhow::anyhow!(
                    "RPM limit exceeded for credential {}",
                    ctx.id
                ));
                continue;
            }

            // 获取全局并发 permit 与单账号并发 permit（放在 RPM 门控之后、发包之前；
            // 进入 sleep 退避前同步释放，防止限流退避休眠期间占满 50 个全局槽位饿死健康流量）
            let _permit = self.concurrency_limit.acquire().await?;
            let _cred_permit = self.semaphore_for(ctx.id).acquire_owned().await?;

            // 选择下一个可用端点（单账号内轮询，跳过被封禁桶）
            let endpoint = match self.select_endpoint(&ctx.credentials, attempt) {
                Some(e) => e,
                None => {
                    // 4 桶全封：该账号本次请求内已无可用端点。
                    // 登记避让后继续重试其它账号，仅在所有账号都走到这一步时才失败，
                    // 避免多账号池里因单账号端点全封而直接返回 502。
                    let endpoints: Vec<EndpointName> = ctx
                        .credentials
                        .effective_endpoints(
                            ctx.credentials
                                .effective_api_region(self.token_manager.config()),
                        )
                        .iter()
                        .map(|e| e.name)
                        .collect();
                    let ids = endpoints
                        .iter()
                        .map(|n| n.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    tracing::info!(
                        "[ENDPOINT] credential={} 端点全封（{}），避让并尝试其它账号",
                        ctx.id,
                        ids
                    );
                    if !throttled_in_request.contains(&ctx.id) {
                        throttled_in_request.push(ctx.id);
                    }
                    last_error = Some(anyhow::anyhow!(
                        "All endpoints throttled for credential {} (tried: [{}])",
                        ctx.id,
                        ids
                    ));
                    // 所有候选账号都已端点全封时立刻换号是空转，需要退避等待桶解封。
                    // 单账号池同理。桶封禁窗口固定，退避比连续空转更快拿到可用端点。
                    let all_avoided = self
                        .token_manager
                        .credential_ids()
                        .iter()
                        .filter(|id| bound_ids.is_empty() || bound_ids.contains(id))
                        .all(|id| throttled_in_request.contains(id));
                    if (small_pool || all_avoided) && attempt + 1 < max_retries {
                        drop(_cred_permit);
                        drop(_permit);
                        sleep(Self::throttle_delay(attempt)).await;
                    }
                    continue;
                }
            };
            tracing::debug!(
                "[ENDPOINT] credential={} attempt={} selected={:?} host={}",
                ctx.id,
                attempt + 1,
                endpoint.name,
                endpoint.host
            );

            let url = self.base_url_for(&endpoint, cli);
            let effective_body = Self::rewrite_request_body(
                request_body,
                &ctx.credentials,
                thinking_adaptive_requested,
                cli,
            );
            let cred_attempt = next_cred_attempt(&mut cred_attempts, ctx.id);
            let headers = match self.build_headers_with_mode(
                &ctx,
                agent_mode,
                if cli { cred_attempt } else { attempt },
                &endpoint,
                cli.then_some(invocation_id.as_str()),
                cli,
            ) {
                Ok(h) => h,
                Err(e) => {
                    last_error = Some(e);
                    continue;
                }
            };

            // 发送请求
            let client = match self.client_for(&ctx.credentials, use_long_timeout) {
                Ok(c) => c,
                Err(e) => {
                    last_error = Some(e);
                    continue;
                }
            };
            // 请求体可能含敏感上下文，禁止整包入日志，只记录 URL、长度与请求指纹（cr-result C6）。
            // 指纹用于和 Kiro IDE 直连请求对比：不含 token、代理地址与原始 machine id。
            if tracing::enabled!(tracing::Level::DEBUG) {
                let config = self.token_manager.config();
                let machine_id = machine_id::generate_from_credentials(&ctx.credentials, config);
                let user_agent = headers
                    .get(reqwest::header::USER_AGENT)
                    .and_then(|v| v.to_str().ok())
                    .map(|ua| diagnostics::redact_machine_id(ua, &machine_id))
                    .unwrap_or_default();
                let profile_arn_source = if ctx.credentials.profile_arn.is_some() {
                    "account"
                } else if Self::fallback_profile_arn(&ctx.credentials).is_some() {
                    "fallback"
                } else {
                    "none"
                };
                tracing::debug!(
                    "[KIRO-REQUEST] credential={} attempt={}/{} endpoint={:?} url={} body_len={} model={:?} continuation={:?} kiro_version={} auth_method={} api_region={} profile_arn={} machine_id_hash={} proxy={} user_agent={}",
                    ctx.id,
                    attempt + 1,
                    max_retries,
                    endpoint.name,
                    url,
                    effective_body.len(),
                    model,
                    continuation_id,
                    config.kiro_version,
                    ctx.credentials.auth_method.as_deref().unwrap_or("social"),
                    ctx.credentials.effective_api_region(config),
                    profile_arn_source,
                    diagnostics::hash_machine_id(&machine_id),
                    diagnostics::proxy_label(&ctx.credentials, self.global_proxy.as_ref()),
                    user_agent
                );
            }
            let attempt_started = Instant::now();
            let response = match client
                .post(&url)
                .headers(headers)
                .body(effective_body)
                .send()
                .await
            {
                Ok(resp) => resp,
                Err(e) => {
                    tracing::warn!(
                        "API 请求发送失败（尝试 {}/{}）: {}",
                        attempt + 1,
                        max_retries,
                        e
                    );
                    last_error = Some(e.into());
                    if !throttled_in_request.contains(&ctx.id) {
                        throttled_in_request.push(ctx.id);
                    }
                    if attempt + 1 < max_retries {
                        drop(_cred_permit);
                        drop(_permit);
                        sleep(Self::retry_delay(attempt)).await;
                    }
                    continue;
                }
            };

            let status = response.status();
            let response_ms = attempt_started.elapsed().as_millis();

            // 成功响应
            if status.is_success() {
                self.token_manager.report_success(ctx.id);
                if let Some(rpm) = &self.rpm_tracker {
                    rpm.record_credential(ctx.id);
                }
                return Ok((response, ctx.id, ctx.identity_version));
            }

            // 失败响应：先保存响应头（诊断用），再读取 body 用于日志/错误信息
            let failure_headers = response.headers().clone();
            let raw_error = response.text().await.unwrap_or_default();
            let body = crate::model::system_prompts::redact_echo(&raw_error);

            // 402（IDE 形态）/ 400（cliProtocol 形态）且额度用尽：禁用账号并故障转移
            if Self::is_quota_exhausted_response(status.as_u16(), &raw_error) {
                tracing::warn!(
                    "API 请求失败（额度已用尽，禁用账号并切换，尝试 {}/{}）: {} {}",
                    attempt + 1,
                    max_retries,
                    status,
                    body
                );

                let has_available = self.token_manager.report_quota_exhausted(ctx.id);
                if !has_available {
                    // 全局无可用账号：必须走 describe_unavailable 产出带
                    // QUOTA_EXHAUSTED_ALL_MARKER 的文案，否则这条错误串在
                    // handlers.rs 会被误判进 502 兜底，而非正确的 402。
                    anyhow::bail!(
                        "{}",
                        self.token_manager
                            .describe_unavailable(model.as_deref(), bound_ids)
                    );
                }

                last_error = Some(anyhow::anyhow!(
                    "{} API 请求失败: {} {}",
                    api_type,
                    status,
                    body
                ));
                continue;
            }

            // 400 Bad Request - 请求问题，重试/切换账号无意义；
            // 例外：企业 IdC 账号缺失 profileArn 属确定性配置缺陷——首即禁用
            // （ProfileArnMissing，不做失败计数）并故障转移到其他账号
            if status.as_u16() == 400 {
                if Self::is_profile_arn_required_error(&raw_error) {
                    tracing::warn!(
                        "API 请求失败（账号缺少 profileArn，尝试 {}/{}）: {} {}",
                        attempt + 1,
                        max_retries,
                        status,
                        body
                    );
                    // 确定性配置缺陷：首即禁用（ProfileArnMissing），不做失败计数
                    let has_available = self.token_manager.report_profile_arn_missing(ctx.id);
                    if let Some(ref store) = self.failure_log_store {
                        store.record(ctx.id, "api", status.as_u16(), body);
                    }
                    if !has_available {
                        anyhow::bail!(
                            "{} API 请求失败（所有账号已用尽）: {} {}",
                            api_type,
                            status,
                            body
                        );
                    }
                    last_error = Some(anyhow::anyhow!(
                        "{} API 请求失败: {} {}",
                        api_type,
                        status,
                        body
                    ));
                    continue;
                }
                if let Some(ref store) = self.failure_log_store {
                    store.record(ctx.id, "api", status.as_u16(), body);
                }
                if let Some(limit) = InputTooLong::from_bad_request(&raw_error) {
                    tracing::warn!(
                        credential = ctx.id, ?model, endpoint = ?endpoint.name,
                        error = %limit, "上游拒绝过长输入，不重试"
                    );
                    return Err(limit.into());
                }
                anyhow::bail!("{} API 请求失败: {} {}", api_type, status, body);
            }

            // 401/403 - 更可能是账号/权限问题：计入失败并允许故障转移
            if matches!(status.as_u16(), 401 | 403) {
                tracing::warn!(
                    "API 请求失败（可能为账号错误，尝试 {}/{}）: {} {}",
                    attempt + 1,
                    max_retries,
                    status,
                    body
                );

                let has_available = self.token_manager.report_failure(ctx.id);
                if let Some(ref store) = self.failure_log_store {
                    store.record(ctx.id, "api", status.as_u16(), body);
                }
                if !has_available {
                    anyhow::bail!(
                        "{} API 请求失败（所有账号已用尽）: {} {}",
                        api_type,
                        status,
                        body
                    );
                }

                last_error = Some(anyhow::anyhow!(
                    "{} API 请求失败: {} {}",
                    api_type,
                    status,
                    body
                ));
                continue;
            }

            // 429 Too Many Requests - 限流：驱逐 sticky cache + rotation bias 轮转 + 非账号级时封禁当前端点桶
            if status.as_u16() == 429 {
                let account_level = Self::is_account_rate_limited(&raw_error);
                let retry_after = Self::upstream_retry_after(&failure_headers, &raw_error);
                tracing::warn!(
                    "API 请求失败（上游限流，{}重试，尝试 {}/{}）: {} {}",
                    if small_pool {
                        "单账号按上游提示/退避"
                    } else {
                        "切换账号"
                    },
                    attempt + 1,
                    max_retries,
                    status,
                    body
                );
                // 诊断：上游响应头（AWS 请求 ID、限流提示）+ 响应耗时 + 距离上次 token 刷新的时长。
                // 用于判断 429 是否出现在刷新后的首个请求上，以及和 Kiro 直连的表现对比。
                let since_refresh = self
                    .token_manager
                    .last_refreshed_elapsed(ctx.id)
                    .map(|d| format!("{}ms", d.as_millis()))
                    .unwrap_or_else(|| "never-in-process".to_string());
                tracing::warn!(
                    "[THROTTLE-DIAG] credential={} endpoint={:?} attempt={}/{} response_ms={} since_token_refresh={} account_level={} retry_after={:?} upstream_headers=[{}]",
                    ctx.id,
                    endpoint.name,
                    attempt + 1,
                    max_retries,
                    response_ms,
                    since_refresh,
                    account_level,
                    retry_after,
                    diagnostics::format_upstream_headers(&failure_headers)
                );
                self.token_manager.report_throttled(ctx.id);
                self.token_manager.report_throttled_for_rotation(ctx.id);
                // 端点级：封禁当前命中桶 30s（不动其它桶，不动账号）。
                // 账号级限流按账号计速率，封桶无助于解除，反而让后续请求落入「端点全封」分支（502）
                if !account_level {
                    self.endpoint_registry.throttle(
                        ctx.id,
                        endpoint.name,
                        BUCKET_THROTTLE_DURATION,
                    );
                }
                if let Some(cid) = continuation_id.as_deref() {
                    self.token_manager.report_sticky_throttled(cid, ctx.id);
                }
                if !throttled_in_request.contains(&ctx.id) {
                    throttled_in_request.push(ctx.id);
                }
                if let Some(ref store) = self.throttle_log_store {
                    store.record(
                        ctx.id,
                        "api",
                        status.as_u16(),
                        body,
                        Some(endpoint.name.as_str()),
                    );
                }
                last_error = Some(anyhow::Error::new(UpstreamThrottled {
                    message: format!("{} API 请求失败: {} {}", api_type, status, body),
                    // 提示只针对当前账号；多账号池不能把它当成整个池的等待时间回给客户端
                    retry_after: retry_after.filter(|_| small_pool),
                    account_level,
                }));
                if attempt + 1 < max_retries {
                    // 端点级限流且当前账号仍有其他未封禁端点时，立即切端点而不 GiveUp
                    let has_other_endpoint = !account_level
                        && self
                            .select_endpoint(&ctx.credentials, attempt + 1)
                            .is_some();
                    if has_other_endpoint {
                        drop(_cred_permit);
                        drop(_permit);
                        continue;
                    }
                    match Self::throttle_action(small_pool, account_level, retry_after, attempt) {
                        ThrottleAction::Retry(delay) => {
                            drop(_cred_permit);
                            drop(_permit);
                            sleep(delay).await;
                        }
                        ThrottleAction::GiveUp => {
                            tracing::warn!(
                                "[THROTTLE] credential={} 上游要求等待 {:?}，超过代理内等待上限，停止重试",
                                ctx.id,
                                retry_after
                            );
                            break;
                        }
                    }
                }
                continue;
            }

            // 408/5xx - 瞬态上游错误：重试但不禁用或切换账号
            // （避免 502 high load 等瞬态错误把所有账号锁死）
            if status.as_u16() == 408 || status.is_server_error() {
                tracing::warn!(
                    "API 请求失败（上游瞬态错误，尝试 {}/{}）: {} {}",
                    attempt + 1,
                    max_retries,
                    status,
                    body
                );
                last_error = Some(anyhow::anyhow!(
                    "{} API 请求失败: {} {}",
                    api_type,
                    status,
                    body
                ));
                if attempt + 1 < max_retries {
                    drop(_cred_permit);
                    drop(_permit);
                    sleep(Self::retry_delay(attempt)).await;
                }
                continue;
            }

            // 其他 4xx - 通常为请求/配置问题：直接返回，不计入账号失败
            if status.is_client_error() {
                anyhow::bail!("{} API 请求失败: {} {}", api_type, status, body);
            }

            // 兜底：当作可重试的瞬态错误处理（不切换账号）
            tracing::warn!(
                "API 请求失败（未知错误，尝试 {}/{}）: {} {}",
                attempt + 1,
                max_retries,
                status,
                body
            );
            last_error = Some(anyhow::anyhow!(
                "{} API 请求失败: {} {}",
                api_type,
                status,
                body
            ));
            if attempt + 1 < max_retries {
                drop(_cred_permit);
                drop(_permit);
                sleep(Self::retry_delay(attempt)).await;
            }
        }

        // 所有重试都失败
        Err(last_error.unwrap_or_else(|| {
            anyhow::anyhow!(
                "{} API 请求失败：已达到最大重试次数（{}次）",
                api_type,
                max_retries
            )
        }))
    }
}
