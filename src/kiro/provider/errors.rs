//! 错误分类与退避：重试/限流退避延迟、月度限额与 Profile ARN 错误判定、请求体改写。
use std::time::Duration;

use reqwest::header::{HeaderMap, RETRY_AFTER};
use tokio::time::sleep;

use crate::anthropic::converter::native_thinking_supported;
use crate::kiro::model::credentials::{KiroCredentials, fallback_profile_arn_value};
use crate::kiro::model::requests::conversation::HistoryAssistantMessage;

use super::core::KiroProvider;

const THROTTLE_BASE_MS: u64 = 2000;
const THROTTLE_STEP_MS: u64 = 1000;
const THROTTLE_MAX_MS: u64 = 8_000;
const THROTTLE_JITTER_MAX_MS: u64 = 1500;
const RETRY_BACKOFF_MAX_EXPONENT: usize = 6;
const RPM_GATE_DEFAULT_WAIT_SECS: u64 = 3;
const RPM_GATE_MAX_WAIT_SECS: u64 = 5;
/// 账号级限流退避（对齐 Kiro IDE QClientRetryStrategy）：1s 起翻倍，±20% 抖动，上限 20s
const ACCOUNT_THROTTLE_BASE_MS: u64 = 1000;
const ACCOUNT_THROTTLE_MAX_MS: u64 = 20_000;
const ACCOUNT_THROTTLE_JITTER_PCT: u64 = 20;
const ACCOUNT_THROTTLE_MAX_EXPONENT: usize = 5;

/// 账号级限流原因：上游按账号计速率，换端点不会解除
const ACCOUNT_THROTTLE_REASONS: [&str; 2] = [
    "USER_REQUEST_RATE_EXCEEDED",
    "CREDIT_CONSUMPTION_RATE_EXCEEDED",
];

/// 代理内愿意等待的上游 429 等待上限；上游要求更久时直接返回客户端
pub(crate) const UPSTREAM_RETRY_AFTER_MAX: Duration = Duration::from_secs(20);

/// 429 重试耗尽（或放弃）后返回的错误。
///
/// `Display` 与原 `"{api_type} API 请求失败: {status} {body}"` 文案一致，
/// 依赖 "429" 字符串匹配的调用方不受影响；handler 可 downcast 取等待提示。
#[derive(Debug)]
pub(crate) struct UpstreamThrottled {
    pub(crate) message: String,
    /// 上游给出的等待时间（响应头或 `retryAfterMilliseconds`）
    pub(crate) retry_after: Option<Duration>,
    /// 是否账号级限流（见 [`ACCOUNT_THROTTLE_REASONS`]）
    pub(crate) account_level: bool,
}

impl std::fmt::Display for UpstreamThrottled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for UpstreamThrottled {}

/// 429 分支的处理决策
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ThrottleAction {
    /// 等待后重试
    Retry(Duration),
    /// 停止重试，直接返回 429
    GiveUp,
}

impl KiroProvider {
    pub(crate) fn retry_delay(attempt: usize) -> Duration {
        // 指数退避 + 少量抖动，避免上游抖动时放大故障
        const BASE_MS: u64 = 200;
        const MAX_MS: u64 = 5_000;
        let exp = BASE_MS
            .saturating_mul(2u64.saturating_pow(attempt.min(RETRY_BACKOFF_MAX_EXPONENT) as u32));
        let backoff = exp.min(MAX_MS);
        let jitter_max = (backoff / 4).max(1);
        let jitter = fastrand::u64(0..=jitter_max);
        Duration::from_millis(backoff.saturating_add(jitter))
    }

    /// 429 限流退避：随 attempt 递增，避免固定间隔反复命中同一限流窗口
    pub(crate) fn throttle_delay(attempt: usize) -> Duration {
        // 2s + attempt×1s（上限 8s）+ jitter
        let base =
            THROTTLE_BASE_MS.saturating_add((attempt as u64).saturating_mul(THROTTLE_STEP_MS));
        let capped = base.min(THROTTLE_MAX_MS);
        let jitter = fastrand::u64(0..=THROTTLE_JITTER_MAX_MS);
        Duration::from_millis(capped.saturating_add(jitter))
    }

    /// 账号级限流退避：1s、2s、4s…（上限 20s），±20% 抖动
    pub(crate) fn account_throttle_delay(attempt: usize) -> Duration {
        let base = ACCOUNT_THROTTLE_BASE_MS
            .saturating_mul(1u64 << attempt.min(ACCOUNT_THROTTLE_MAX_EXPONENT))
            .min(ACCOUNT_THROTTLE_MAX_MS);
        let jitter = base * ACCOUNT_THROTTLE_JITTER_PCT / 100;
        Duration::from_millis(base - jitter + fastrand::u64(0..=jitter * 2))
    }

    /// 429 响应体的 reason（或 error.reason）是否为账号级限流
    pub(crate) fn is_account_rate_limited(body: &str) -> bool {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
            return false;
        };
        [value.get("reason"), value.pointer("/error/reason")]
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str())
            .any(|r| ACCOUNT_THROTTLE_REASONS.contains(&r))
    }

    /// 上游 429 给出的等待时间，按 Kiro 客户端的读取顺序：
    /// `x-amzn-kiro-ratelimit-retry-after`（ms，IDE）→ `x-amz-retry-after`（ms，kiro-cli）
    /// → 响应体 `retryAfterMilliseconds` → `Retry-After`（秒）。0 或无法解析视为未给出。
    pub(crate) fn upstream_retry_after(headers: &HeaderMap, body: &str) -> Option<Duration> {
        let header_u64 = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok())
                .filter(|&n| n > 0)
        };
        header_u64("x-amzn-kiro-ratelimit-retry-after")
            .or_else(|| header_u64("x-amz-retry-after"))
            .map(Duration::from_millis)
            .or_else(|| {
                serde_json::from_str::<serde_json::Value>(body)
                    .ok()?
                    .get("retryAfterMilliseconds")?
                    .as_f64()
                    .filter(|ms| ms.is_finite() && *ms > 0.0)
                    .map(|ms| Duration::from_millis(ms.ceil() as u64))
            })
            .or_else(|| header_u64(RETRY_AFTER.as_str()).map(Duration::from_secs))
    }

    /// 429 后的处理决策。
    ///
    /// - 多账号池：沿用原退避并切换账号（等待提示只针对当前账号）
    /// - 单账号池：上游给了等待时间且 ≤ 20s 按其等待，> 20s 停止重试；
    ///   未给出时账号级限流按 1s/2s 退避，其余沿用原退避
    pub(crate) fn throttle_action(
        small_pool: bool,
        account_level: bool,
        retry_after: Option<Duration>,
        attempt: usize,
    ) -> ThrottleAction {
        if !small_pool {
            return ThrottleAction::Retry(Self::throttle_delay(attempt));
        }
        match retry_after {
            Some(d) if d > UPSTREAM_RETRY_AFTER_MAX => ThrottleAction::GiveUp,
            Some(d) => ThrottleAction::Retry(d),
            None if account_level => ThrottleAction::Retry(Self::account_throttle_delay(attempt)),
            None => ThrottleAction::Retry(Self::throttle_delay(attempt)),
        }
    }

    /// RPM 硬限制：精确等待到下一个 slot 释放（上限 5s，短兜底避免长尾阻塞）
    ///
    /// 返回 true 表示等待后已有 slot 可用或本身未满；返回 false 表示等待超时仍满
    pub(crate) async fn wait_for_rpm_gate(&self, credential_id: u64, tag: &str) -> bool {
        let Some(rpm) = &self.rpm_tracker else {
            return true;
        };
        let max_rpm = self.token_manager.max_rpm_of(credential_id).unwrap_or(0);
        if max_rpm == 0 || rpm.credential_rpm(credential_id) < max_rpm as u64 {
            return true;
        }

        // 精确计算等待时间
        let wait_duration = rpm
            .time_until_slot(credential_id, max_rpm)
            .unwrap_or(Duration::from_secs(RPM_GATE_DEFAULT_WAIT_SECS))
            .min(Duration::from_secs(RPM_GATE_MAX_WAIT_SECS));

        tracing::info!(
            "[RPM-GATE] credential={} rpm={} limit={}, waiting {:.1}s{}",
            credential_id,
            rpm.credential_rpm(credential_id),
            max_rpm,
            wait_duration.as_secs_f64(),
            tag
        );
        sleep(wait_duration).await;

        if rpm.credential_rpm(credential_id) >= max_rpm as u64 {
            tracing::warn!(
                "[RPM-GATE] credential={} still over limit after wait{}, proceeding anyway",
                credential_id,
                tag
            );
            return false;
        }
        true
    }

    pub(crate) fn is_monthly_request_limit(body: &str) -> bool {
        body.contains("MONTHLY_REQUEST_COUNT") || Self::has_monthly_request_reason(body)
    }

    /// body 为 JSON 且 `reason` / `error.reason` 等于 MONTHLY_REQUEST_COUNT（不接受裸子串）
    fn has_monthly_request_reason(body: &str) -> bool {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
            return false;
        };

        if value
            .get("reason")
            .and_then(|v| v.as_str())
            .is_some_and(|v| v == "MONTHLY_REQUEST_COUNT")
        {
            return true;
        }

        value
            .pointer("/error/reason")
            .and_then(|v| v.as_str())
            .is_some_and(|v| v == "MONTHLY_REQUEST_COUNT")
    }

    /// 额度耗尽响应判定：IDE 形态上游返回 402；kiro-cli 形态（cliProtocol）按 AWS JSON RPC
    /// 返回 400 + ServiceQuotaExceededException。400 必须先于 profileArn 等 400 分支判定，
    /// 且只认结构化 reason：裸子串可能来自上游回显的请求片段，误判会禁用账号至下个自然月。
    pub(crate) fn is_quota_exhausted_response(status: u16, body: &str) -> bool {
        match status {
            402 => Self::is_monthly_request_limit(body),
            400 => Self::has_monthly_request_reason(body),
            _ => false,
        }
    }

    /// 检测数据面 400 是否为"账号缺少 profileArn"类错误。
    ///
    /// 企业 IdC 账号必须携带 profileArn，缺失时上游返回
    /// `400 {"message":"profileArn is required for this request."}`，
    /// 属账号级缺陷而非请求级错误，应故障转移到其他账号。
    pub(crate) fn is_profile_arn_required_error(body: &str) -> bool {
        body.contains("profileArn is required")
    }

    /// 无 profile_arn 账号的数据面 fallback ARN。
    ///
    /// 常量与推导逻辑统一定义在 [`crate::kiro::model::credentials`]（添加/加载账号时
    /// 即按此补全并持久化），此处委托保持行为一致。
    pub(crate) fn fallback_profile_arn(credentials: &KiroCredentials) -> Option<&'static str> {
        fallback_profile_arn_value(credentials)
    }

    /// 将请求 body 中的 `profileArn` 替换为当前选中账号的值。
    ///
    /// - 账号有 profile_arn → 设置 / 覆盖字段
    /// - 账号无 profile_arn → 按账号类型注入固定 ARN（见 [`Self::fallback_profile_arn`]）：
    ///   上游数据面对所有账号都要求该字段存在，缺失会 400 "profileArn is required"
    /// - JSON 解析失败 → 原样返回，不阻断请求
    pub(crate) fn rewrite_profile_arn(body: &str, credentials: &KiroCredentials) -> String {
        Self::rewrite_request_body(body, credentials, false, false)
    }

    /// 单次解析管线：profileArn 改写 + 账号级 thinking 开关判定合并处理，
    /// 避免大请求体（Claude Code 场景可达数 MB）在链路内被多轮 parse/serialize。
    ///
    /// - JSON 解析失败 → 原样返回，不阻断请求
    /// - `thinking_adaptive_requested`：客户端请求了 adaptive thinking（与 converter
    ///   注入层判定一致，enabled 不计入），当前未被本函数消费（thinking 是否生效仅由
    ///   账号开关决定），保留参数以避免 retry.rs 透传链联动改动
    /// - MCP 路径复用（`rewrite_profile_arn`）对 `thinking_adaptive_requested` 与 `cli`
    ///   均传 false；MCP 请求体无 `modelId` 与 `conversationState`，不会触发 thinking 注入
    ///   或 cli 改写
    /// - `cli` 为 true 时按 kiro-cli 形态改写 origin 并去掉 history 的 `modelId`
    ///   （见 `apply_cli_body`）
    /// - 账号开关 `thinkingAdaptive` 是 thinking 的最终裁决：关闭 = 剥离（即使客户端
    ///   请求了）；开启 = 对支持的模型强制注入（即使客户端未请求）
    pub(crate) fn rewrite_request_body(
        body: &str,
        credentials: &KiroCredentials,
        _thinking_adaptive_requested: bool,
        cli: bool,
    ) -> String {
        if !cli
            && !body.contains("<thinking_mode>")
            && let Some(scan) = super::core::scan_request(body)
        {
            let fields = scan.fields;
            let arn = match &credentials.profile_arn {
                Some(arn) => Some(arn.as_str()),
                None => Self::fallback_profile_arn(credentials),
            };
            let new_arn_json = arn.and_then(|a| serde_json::to_string(a).ok());

            let existing_addl = fields
                .iter()
                .find(|(k, _)| *k == "additionalModelRequestFields")
                .map(|(_, v)| *v);

            let mut updated_addl: Option<String> = None;
            let mut add_addl_field = false;

            if !credentials.thinking_adaptive {
                if let Some(raw_fields) = existing_addl
                    && let Ok(mut fields_val) =
                        serde_json::from_str::<serde_json::Value>(raw_fields)
                    && let Some(obj) = fields_val.as_object_mut()
                    && obj.remove("thinking").is_some()
                    && let Ok(s) = serde_json::to_string(&fields_val)
                {
                    updated_addl = Some(s);
                }
            } else {
                let mut fields_val =
                    existing_addl.and_then(|r| serde_json::from_str::<serde_json::Value>(r).ok());
                let already_has_thinking = fields_val
                    .as_ref()
                    .and_then(|v| v.as_object())
                    .is_some_and(|o| o.contains_key("thinking"));
                if !already_has_thinking
                    && scan.model.as_deref().is_some_and(native_thinking_supported)
                {
                    let val = fields_val.get_or_insert_with(|| serde_json::json!({}));
                    if let Some(obj) = val.as_object_mut() {
                        obj.entry("thinking".to_string())
                            .or_insert_with(|| serde_json::json!({ "type": "adaptive" }));
                        if let Ok(s) = serde_json::to_string(val) {
                            updated_addl = Some(s);
                            add_addl_field = existing_addl.is_none();
                        }
                    }
                }
            }

            let mut out = String::with_capacity(body.len() + 128);
            out.push('{');
            let mut first = true;
            let mut wrote_arn = false;

            for (k, v) in fields {
                if k == "profileArn" {
                    wrote_arn = true;
                    if let Some(ref arn_val) = new_arn_json {
                        if !first {
                            out.push(',');
                        }
                        first = false;
                        out.push_str("\"profileArn\":");
                        out.push_str(arn_val);
                    }
                    continue;
                }
                if k == "additionalModelRequestFields" {
                    if !first {
                        out.push(',');
                    }
                    first = false;
                    out.push_str("\"additionalModelRequestFields\":");
                    if let Some(ref replaced) = updated_addl {
                        out.push_str(replaced);
                    } else {
                        out.push_str(v);
                    }
                    continue;
                }
                if !first {
                    out.push(',');
                }
                first = false;
                out.push('"');
                out.push_str(k);
                out.push_str("\":");
                out.push_str(v);
            }

            if !wrote_arn && let Some(ref arn_val) = new_arn_json {
                if !first {
                    out.push(',');
                }
                first = false;
                out.push_str("\"profileArn\":");
                out.push_str(arn_val);
            }
            if add_addl_field && let Some(ref new_addl) = updated_addl {
                if !first {
                    out.push(',');
                }
                out.push_str("\"additionalModelRequestFields\":");
                out.push_str(new_addl);
            }
            out.push('}');
            return out;
        }

        Self::rewrite_request_body_dom(body, credentials, cli)
    }

    pub(super) fn rewrite_request_body_dom(
        body: &str,
        credentials: &KiroCredentials,
        cli: bool,
    ) -> String {
        let Ok(mut value) = serde_json::from_str::<serde_json::Value>(body) else {
            return body.to_string();
        };
        let obj = match value.as_object_mut() {
            Some(o) => o,
            None => return body.to_string(),
        };
        let arn = match &credentials.profile_arn {
            Some(arn) => Some(arn.as_str()),
            None => Self::fallback_profile_arn(credentials),
        };
        match arn {
            Some(arn) => {
                obj.insert(
                    "profileArn".to_string(),
                    serde_json::Value::String(arn.to_string()),
                );
            }
            None => {
                obj.remove("profileArn");
            }
        }

        let fields = obj.get_mut("additionalModelRequestFields");
        if let Some(fields) = fields.and_then(|f| f.as_object_mut())
            && fields.contains_key("thinking")
            && !credentials.thinking_adaptive
        {
            fields.remove("thinking");
        }

        // 账号开关是 thinking 的最终裁决，与客户端是否请求无关：
        // - 关闭：除原生字段外，一并剥离 converter 注入 history[0] 的文本标签
        //   （enabled 或 Claude 4.5 adaptive 回退），避免文本协议请求无视开关；
        //   响应侧同步丢弃上游推理内容（见 handlers）。
        // - 开启：客户端未请求 thinking 时，对支持原生字段的模型强制注入 adaptive。
        if !credentials.thinking_adaptive {
            Self::strip_text_thinking_tag(&mut value);
        } else {
            Self::inject_native_thinking(&mut value);
        }

        if cli {
            Self::apply_cli_body(&mut value);
        }

        serde_json::to_string(&value).unwrap_or_else(|_| body.to_string())
    }

    /// kiro-cli 请求形态的请求体改写（由配置开关 `cliProtocol` 控制，对齐 kiro.rs / codex2api）：
    /// - currentMessage 与 history 中 `userInputMessage.origin` 的 `AI_EDITOR` → `KIRO_CLI`
    ///   （只改消息自身字段，不碰工具结果等正文）
    /// - 删除 history 中的 `userInputMessage.modelId`（currentMessage 保留）
    /// - 保留 `agentContinuationId`：真实 kiro-cli 不发该字段，但去掉会影响上游缓存，
    ///   且没有证据表明上游据此识别客户端，故有意与 kiro-cli 保持这一处差异
    /// - 无 `conversationState`（如 MCP 请求体）→ 不改动
    fn apply_cli_body(value: &mut serde_json::Value) {
        let Some(state) = value
            .get_mut("conversationState")
            .and_then(|s| s.as_object_mut())
        else {
            return;
        };
        let rewrite = |message: &mut serde_json::Value, history: bool| {
            let Some(user) = message
                .get_mut("userInputMessage")
                .and_then(|u| u.as_object_mut())
            else {
                return;
            };
            if user.get("origin").and_then(|o| o.as_str()) == Some("AI_EDITOR") {
                user.insert(
                    "origin".to_string(),
                    serde_json::Value::String("KIRO_CLI".to_string()),
                );
            }
            if history {
                user.remove("modelId");
            }
        };
        if let Some(current) = state.get_mut("currentMessage") {
            rewrite(current, false);
        }
        if let Some(history) = state.get_mut("history").and_then(|h| h.as_array_mut()) {
            for entry in history {
                rewrite(entry, true);
            }
        }
    }

    /// 账号开关开启时强制注入原生 `thinking: {"type": "adaptive"}`。
    ///
    /// 仅在同时满足以下条件时注入，其余情形原样返回：
    /// - 请求体 `modelId` 属于支持该字段的模型（[`native_thinking_supported`]；
    ///   GPT 系 / "4.5" 代际 / 第三方模型会被上游 400 拒绝，不能注入）；
    /// - `additionalModelRequestFields` 尚无 `thinking`（客户端已请求 adaptive 时
    ///   converter 已注入，不重复）；
    /// - history[0] 不含 converter 注入的 `<thinking_mode>` 文本标签前缀；
    ///   已走文本协议时不得叠加原生字段，否则会出现两套互相独立的控制信号，
    ///   v3.4.1 曾因此导致客户端规则遵从性回退。
    fn inject_native_thinking(value: &mut serde_json::Value) {
        let supported = value
            .pointer("/conversationState/currentMessage/userInputMessage/modelId")
            .and_then(|m| m.as_str())
            .is_some_and(native_thinking_supported);
        if !supported {
            return;
        }
        // 仅识别 converter 注入的精确前缀（与剥离共用判定），普通正文里引用标签字面量
        // 不算——否则账号开启却既无文本标签也无原生字段，控制信号全部丢失
        let has_text_tag = value
            .pointer("/conversationState/history")
            .and_then(|h| h.as_array())
            .is_some_and(|h| Self::injected_text_tag_remainder(h).is_some());
        if has_text_tag {
            return;
        }
        let Some(obj) = value.as_object_mut() else {
            return;
        };
        let fields = obj
            .entry("additionalModelRequestFields")
            .or_insert_with(|| serde_json::json!({}));
        if let Some(fields) = fields.as_object_mut() {
            fields
                .entry("thinking")
                .or_insert_with(|| serde_json::json!({ "type": "adaptive" }));
        }
    }

    /// 剥离 converter 注入在 history[0] 最前面的 thinking 文本标签。
    ///
    /// 仅匹配 converter 生成的精确形态
    /// `<thinking_mode>enabled</thinking_mode><max_thinking_length>N</max_thinking_length>`，
    /// 且要求紧随其后的 history[1] 是 converter 配对插入的固定确认语
    /// （[`HistoryAssistantMessage::SYSTEM_ACK`]）且不含工具调用——
    /// 否则视为用户原文，整段历史不动（避免误删真实消息、破坏 tool_use/tool_result 配对）：
    /// - 标签后跟 `\n` + 系统提示 → 只去掉标签与换行，保留系统提示；
    /// - 标签单独成条（无系统消息时 converter 插入的 user + ack 配对）→ 整对移除，
    ///   避免留下空 content（上游会拒绝）。
    ///
    /// 其他位置、其他形态的标签（如客户端自带）一律不动。
    /// 识别 converter 注入在 history[0] 的 thinking 文本标签前缀。
    ///
    /// 命中（精确形态 + history[1] 为配对确认语且无工具调用）时返回去掉标签（及其后
    /// 一个换行）后的剩余内容；否则返回 `None`，视为用户原文。
    fn injected_text_tag_remainder(history: &[serde_json::Value]) -> Option<String> {
        const OPEN: &str = "<thinking_mode>enabled</thinking_mode><max_thinking_length>";
        const CLOSE: &str = "</max_thinking_length>";

        let content = history
            .first()?
            .pointer("/userInputMessage/content")?
            .as_str()?;
        let rest = content.strip_prefix(OPEN)?;
        let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 {
            return None;
        }
        let rest = rest[digits..].strip_prefix(CLOSE)?;
        let remainder = rest.strip_prefix('\n').unwrap_or(rest).to_string();

        // 来源校验：converter 注入的前缀恒与固定确认语配对；不匹配（或带工具调用）说明
        // 这条 user 消息是用户原文，不能删也不能改
        let is_injected_pair = history.get(1).is_some_and(|m| {
            m.pointer("/assistantResponseMessage/content")
                .and_then(|c| c.as_str())
                == Some(HistoryAssistantMessage::SYSTEM_ACK)
                && m.pointer("/assistantResponseMessage/toolUses")
                    .and_then(|t| t.as_array())
                    .is_none_or(|t| t.is_empty())
        });
        is_injected_pair.then_some(remainder)
    }

    fn strip_text_thinking_tag(value: &mut serde_json::Value) {
        let Some(history) = value
            .pointer_mut("/conversationState/history")
            .and_then(|h| h.as_array_mut())
        else {
            return;
        };
        let Some(remainder) = Self::injected_text_tag_remainder(history) else {
            return;
        };

        if remainder.is_empty() {
            // 单独成条：移除 user + 紧随其后的确认语 assistant 配对
            history.drain(..2);
        } else if let Some(c) = history[0].pointer_mut("/userInputMessage/content") {
            *c = serde_json::Value::String(remainder);
        }
    }
}

#[cfg(test)]
mod fast_path_regressions {
    use super::KiroProvider;
    use crate::kiro::model::credentials::KiroCredentials;
    use crate::kiro::provider::core::scan_request;

    fn compare_with_dom(input: &str) {
        assert_eq!(
            KiroProvider::extract_request_meta(input),
            KiroProvider::request_meta_from_dom(input)
        );
        for adaptive in [false, true] {
            for cli in [false, true] {
                let credentials = KiroCredentials {
                    thinking_adaptive: adaptive,
                    ..Default::default()
                };
                let actual = KiroProvider::rewrite_request_body(input, &credentials, false, cli);
                let reference = KiroProvider::rewrite_request_body_dom(input, &credentials, cli);
                if let Ok(reference) = serde_json::from_str::<serde_json::Value>(&reference) {
                    assert_eq!(
                        serde_json::from_str::<serde_json::Value>(&actual).unwrap(),
                        reference
                    );
                } else {
                    assert_eq!(actual, input);
                }
            }
        }
    }

    #[test]
    fn exceptional_json_falls_back_across_the_entire_document() {
        for body in [
            r#"{"additionalModelRequestFields":{},"additionalModelRequestFields":{"thinking":{"type":"adaptive"}}}"#,
            r#"{"conversationState":{"currentMessage":{"userInputMessage":{"modelId":"first","modelId":"claude-opus-5.5"}}}}"#,
            r#"{"conversationState":{"currentMessage":{"userInputMessage":{"model\u0049d":"claude-opus-5.5"}}}}"#,
            r#"{"conversationState":{"agentTaskType":"spectask","agentContinuationId":"abc","currentMessage":{}},"history":[{"x":1,"x":2}]}"#,
            r#"{"conversationState":{"agentTaskType":"spectask","agentContinuationId":"abc","currentMessage":{}}} garbage"#,
            r#"{"nested":[{"x":1,}]}"#,
            r#"{"nested":[true,]}"#,
            r#"{"nested":[false}}"#,
            r#"{"nested":"\\u003c"}"#,
            r#"{"nested":"bad\q"}"#,
            r#"{"nested":"bad\uDEAD"}"#,
            r#"{"nested":01}"#,
            r#"{"nested":1e500}"#,
            r#"{"nested": 1 2}"#,
            r#"{"nested":tru}"#,
            r#"{"x":{},"\u0078":2}"#,
        ] {
            assert!(scan_request(body).is_none(), "{body}");
            compare_with_dom(body);
        }
    }

    #[test]
    fn escaped_thinking_prefix_matches_dom() {
        let body = serde_json::json!({
            "conversationState": {
                "currentMessage": {"userInputMessage": {"modelId": "claude-opus-5.5"}},
                "history": [
                    {"userInputMessage": {"content": "<thinking_mode>enabled</thinking_mode><max_thinking_length>64</max_thinking_length>"}},
                    {"assistantResponseMessage": {"content": super::HistoryAssistantMessage::SYSTEM_ACK}}
                ]
            }
        }).to_string();
        for escaped in [r"\u003c", r"\u003C"] {
            compare_with_dom(&body.replace('<', escaped));
        }
        compare_with_dom(&body.replace("thinking_", r"th\u0069nking_"));
    }

    #[test]
    fn simd_string_boundaries_match_serde() {
        for n in 0..130 {
            let prefix = "a".repeat(n);
            for suffix in [
                r#"\"quoted\""#,
                r#"\\n"#,
                r#"\\\/"#,
                r#"\q"#,
                "\u{1f}",
                r#"\u003c"#,
                "中文",
            ] {
                let input = format!(r#"{{"x":"{prefix}{suffix}","n":2}}"#);
                compare_with_dom(&input);
                if serde_json::from_str::<serde_json::Value>(&input).is_err() {
                    assert!(scan_request(&input).is_none());
                }
            }
        }
    }

    #[tokio::test]
    async fn selection_stops_for_quota_manual_disables_and_model_mismatch() {
        use crate::kiro::token_manager::{MultiTokenManager, PermanentSelectionError};

        let manager = MultiTokenManager::new(
            Default::default(),
            vec![Default::default(), Default::default()],
            None,
            None,
            false,
        )
        .unwrap();
        let mismatch = manager.selection_error(Some("claude-opus-4-7"), &[]);
        assert!(mismatch.to_string().contains("没有支持该模型的账号"));
        assert!(mismatch.is::<PermanentSelectionError>());

        manager.report_quota_exhausted(1);
        assert!(
            manager
                .selection_error(None, &[1])
                .is::<PermanentSelectionError>()
        );
        manager.set_disabled(2, true, false).await.unwrap();
        assert!(
            manager
                .selection_error(None, &[2])
                .is::<PermanentSelectionError>()
        );
    }

    #[tokio::test]
    async fn selection_stops_for_revoked_accounts_but_retries_transient_bound_failures() {
        use crate::kiro::token_manager::{MultiTokenManager, PermanentSelectionError};

        let manager = MultiTokenManager::new(
            Default::default(),
            vec![Default::default(), Default::default()],
            None,
            None,
            false,
        )
        .unwrap();
        manager.report_refresh_token_invalid(1);
        let revoked = manager
            .acquire_context_sticky(None, &[1], None, &[])
            .await
            .err()
            .unwrap();
        assert!(revoked.is::<PermanentSelectionError>());
        assert!(revoked.to_string().contains("refreshToken 已被撤销"));

        let transient = manager
            .acquire_context_sticky(None, &[1, 2], None, &[])
            .await
            .err()
            .unwrap();
        assert!(!transient.is::<PermanentSelectionError>());
        assert!(transient.to_string().contains("1 个无有效 Token"));

        manager.report_refresh_token_invalid(2);
        let all_revoked = manager.acquire_context(None).await.err().unwrap();
        assert!(all_revoked.is::<PermanentSelectionError>());
    }
}
