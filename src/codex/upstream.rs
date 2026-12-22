// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Codex 上游协议：请求头与请求体规整、额度窗口（响应头 / wham 接口）解析、429 冷却时长推导。

use std::time::Duration;

use chrono::{DateTime, Utc};
use reqwest::header::HeaderMap;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::account::{CodexAccount, CodexUsage};

pub const RESPONSES_URL: &str = "https://chatgpt.com/backend-api/codex/responses";
pub const USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
pub const MODELS_URL: &str = "https://chatgpt.com/backend-api/codex/models";
pub const RESET_CREDITS_URL: &str = "https://chatgpt.com/backend-api/wham/rate-limit-reset-credits";
pub const RESET_CREDITS_CONSUME_URL: &str =
    "https://chatgpt.com/backend-api/wham/rate-limit-reset-credits/consume";
pub const SUBSCRIPTIONS_URL: &str = "https://chatgpt.com/backend-api/subscriptions";
/// 订阅端点被网页端挑战时回退的浏览器伪装 UA（参考 codex2api）
const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";
const CLIENT_VERSION: &str = "0.177.3";
const ORIGINATOR: &str = "codex-tui";
const USER_AGENT: &str =
    "codex-tui/0.177.3 (Mac OS 15.5.0; arm64) xterm-256color (codex-tui; 0.177.3)";
const REASONING_INCLUDE: &str = "reasoning.encrypted_content";
/// 上游一个请求最多接受的工具数
pub const MAX_TOOLS: usize = 128;
/// 429 未带重置时间时的默认冷却
const DEFAULT_COOLDOWN: Duration = Duration::from_secs(120);
/// 429 冷却上限：更长的值视为上游异常，按上限处理
const MAX_COOLDOWN: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// 单个额度窗口最长按 366 天计；inf / NaN / 负数 / 超界一律视为非法观测值
const MAX_WINDOW_SECS: f64 = 366.0 * 24.0 * 60.0 * 60.0;

/// 给上游请求附上 Codex CLI 形态的请求头
pub fn with_codex_headers(
    request: reqwest::RequestBuilder,
    account: &CodexAccount,
) -> reqwest::RequestBuilder {
    let request = request
        .bearer_auth(&account.access_token)
        .header("Version", CLIENT_VERSION)
        .header("Originator", ORIGINATOR)
        .header("User-Agent", USER_AGENT);
    if account.chatgpt_account_id.is_empty() {
        request
    } else {
        request.header("Chatgpt-Account-Id", &account.chatgpt_account_id)
    }
}

pub(super) async fn get_models(
    client: &reqwest::Client,
    url: &str,
    account: &CodexAccount,
) -> reqwest::Result<reqwest::Response> {
    let request = client.get(format!("{url}?client_version={CLIENT_VERSION}"));
    with_codex_headers(request, account)
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(15))
        .send()
        .await
}

/// 对话请求专用头：事件流 + 会话标识
pub fn with_session_headers(
    request: reqwest::RequestBuilder,
    session_id: &str,
) -> reqwest::RequestBuilder {
    request
        .header("Accept", "text/event-stream")
        .header("X-Codex-Beta-Features", "remote_compaction_v2")
        .header("Session-Id", session_id)
        .header("Thread-Id", session_id)
        .header("X-Client-Request-Id", session_id)
}

/// 把 reasoning effort 钳到上游接受的取值
pub fn normalize_effort(effort: &str) -> Option<&'static str> {
    match effort.trim().to_lowercase().as_str() {
        "" => None,
        "none" => Some("none"),
        "minimal" => Some("minimal"),
        "low" => Some("low"),
        "medium" => Some("medium"),
        "xhigh" | "max" => Some("xhigh"),
        "ultra" => Some("ultra"),
        _ => Some("high"),
    }
}

/// 上游 /responses 不接受的顶层字段（采样参数、客户端元数据等）
const UNSUPPORTED_FIELDS: [&str; 24] = [
    "max_output_tokens",
    "max_tokens",
    "max_completion_tokens",
    "temperature",
    "top_p",
    "frequency_penalty",
    "presence_penalty",
    "logprobs",
    "top_logprobs",
    "n",
    "seed",
    "stop",
    "user",
    "logit_bias",
    "response_format",
    "serviceTier",
    "metadata",
    "stream_options",
    "reasoning_effort",
    "truncation",
    "context_management",
    "verbosity",
    "previous_response_id",
    "prompt_cache_retention",
];

/// 把任意来源的 Responses 请求规整成 Codex 上游能接受的形态
pub fn prepare_body(body: &mut Value, session_id: &str) {
    let Some(map) = body.as_object_mut() else {
        return;
    };
    for field in UNSUPPORTED_FIELDS {
        map.remove(field);
    }
    for field in ["safety_identifier", "disable_response_storage", "type"] {
        map.remove(field);
    }
    // 上游只接受 priority / ultrafast 两档，其余取值（auto、default、flex 等）一律去掉
    match map.get("service_tier").and_then(Value::as_str) {
        Some("fast" | "priority") => {
            map.insert("service_tier".into(), json!("priority"));
        }
        Some("ultrafast") => {}
        Some(_) => {
            map.remove("service_tier");
        }
        None => {}
    }
    map.insert("stream".into(), Value::Bool(true));
    map.insert("store".into(), Value::Bool(false));
    map.entry("instructions").or_insert_with(|| json!(""));
    map.insert("prompt_cache_key".into(), json!(session_id));
    if let Some(input) = map.get_mut("input")
        && let Some(text) = input.as_str()
    {
        *input = json!([{"role": "user", "content": text}]);
    }
    if let Some(effort) = map
        .get_mut("reasoning")
        .and_then(|r| r.get_mut("effort"))
        .filter(|e| e.is_string())
    {
        match normalize_effort(effort.as_str().unwrap_or_default()) {
            Some(normalized) => *effort = json!(normalized),
            None => {
                map.get_mut("reasoning")
                    .and_then(Value::as_object_mut)
                    .map(|r| r.remove("effort"));
            }
        }
    }
    let include = map.entry("include").or_insert_with(|| json!([]));
    if let Some(list) = include.as_array_mut()
        && !list.iter().any(|v| v.as_str() == Some(REASONING_INCLUDE))
    {
        list.push(json!(REASONING_INCLUDE));
    }
    if let Some(tools) = map.get_mut("tools").and_then(Value::as_array_mut) {
        tools.truncate(MAX_TOOLS);
    }
}

/// 没有显式会话标识时，用「API Key + 模型 + 首条用户消息」派生稳定 ID，让同一对话命中上游缓存
pub fn derive_session_id(api_key_id: u32, model: &str, first_user_text: &str) -> String {
    let digest = Sha256::digest(format!("{api_key_id}\0{model}\0{first_user_text}").as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_random_bytes(bytes)
        .into_uuid()
        .to_string()
}

/// 一个额度窗口的观测值
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowObservation {
    pub used_percent: f64,
    pub window_minutes: f64,
    pub reset_after_secs: Option<f64>,
}

/// 窗口属于 5h 还是 7d（以上）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Window {
    FiveHour,
    Weekly,
}

fn classify(window_minutes: f64) -> Option<Window> {
    if window_minutes >= 1440.0 {
        Some(Window::Weekly)
    } else if window_minutes >= 60.0 {
        Some(Window::FiveHour)
    } else {
        None
    }
}

fn header_f64(headers: &HeaderMap, name: &str) -> Option<f64> {
    headers
        .get(name)?
        .to_str()
        .ok()?
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
}

/// `now` 之后 `secs` 秒；非有限、负数或超过窗口上限时返回 None，绝不 panic
fn checked_reset_at(now: DateTime<Utc>, secs: f64) -> Option<DateTime<Utc>> {
    if !secs.is_finite() || !(0.0..=MAX_WINDOW_SECS).contains(&secs) {
        return None;
    }
    now.checked_add_signed(chrono::Duration::try_seconds(secs as i64)?)
}

fn observe_header_window(headers: &HeaderMap, prefix: &str) -> Option<WindowObservation> {
    let used_percent = header_f64(headers, &format!("{prefix}used-percent"))?;
    let window_minutes = header_f64(headers, &format!("{prefix}window-minutes"))?;
    let reset_after_secs =
        header_f64(headers, &format!("{prefix}reset-after-seconds")).or_else(|| {
            let reset_at = header_f64(headers, &format!("{prefix}reset-at"))?;
            Some((reset_at - Utc::now().timestamp() as f64).max(0.0))
        });
    Some(WindowObservation {
        used_percent,
        window_minutes,
        reset_after_secs,
    })
}

/// 把观测到的窗口写入额度快照。返回是否有任何窗口被更新。
fn apply_window(usage: &mut CodexUsage, obs: WindowObservation, now: DateTime<Utc>) -> bool {
    let Some(window) = classify(obs.window_minutes) else {
        return false;
    };
    let reset_at = match obs.reset_after_secs {
        Some(secs) => checked_reset_at(now, secs),
        None => checked_reset_at(now, obs.window_minutes * 60.0),
    };
    // 非法观测值：放弃本次窗口更新，不让账号被长期标记为用满
    let Some(reset_at) = reset_at else {
        return false;
    };
    let (percent, reset) = match window {
        Window::FiveHour => (&mut usage.percent_5h, &mut usage.reset_5h_at),
        Window::Weekly => (&mut usage.percent_7d, &mut usage.reset_7d_at),
    };
    *percent = Some(obs.used_percent);
    *reset = Some(reset_at);
    if window == Window::Weekly {
        usage.record_daily_percent_7d(obs.used_percent, now);
    }
    usage.updated_at = Some(now);
    true
}

/// 用响应头里的 primary / secondary 窗口刷新额度快照
pub fn apply_usage_headers(usage: &mut CodexUsage, headers: &HeaderMap) -> bool {
    let now = Utc::now();
    let observations: Vec<_> = ["x-codex-primary-", "x-codex-secondary-"]
        .into_iter()
        .filter_map(|prefix| observe_header_window(headers, prefix))
        .collect();
    observations
        .into_iter()
        .map(|obs| apply_window(usage, obs, now))
        .fold(false, |changed, applied| changed | applied)
}

/// 从 wham/usage 响应体取窗口并刷新额度快照，返回套餐类型
pub fn apply_wham_usage(usage: &mut CodexUsage, body: &Value) -> Option<String> {
    let now = Utc::now();
    let rate_limit = body.get("rate_limit");
    for key in ["primary_window", "secondary_window"] {
        let Some(window) = rate_limit.and_then(|r| r.get(key)) else {
            continue;
        };
        let num = |name: &str| window.get(name).and_then(Value::as_f64);
        let (Some(used_percent), Some(limit_seconds)) =
            (num("used_percent"), num("limit_window_seconds"))
        else {
            continue;
        };
        let reset_after_secs = num("reset_after_seconds")
            .or_else(|| num("reset_at").map(|at| (at - now.timestamp() as f64).max(0.0)));
        apply_window(
            usage,
            WindowObservation {
                used_percent,
                window_minutes: limit_seconds / 60.0,
                reset_after_secs,
            },
            now,
        );
    }
    usage.updated_at = Some(now);
    if let Some(reset) = body.get("rate_limit_reset_credits") {
        let count = |key: &str| {
            reset
                .get(key)
                .and_then(Value::as_u64)
                .map(|n| n.min(u64::from(u32::MAX)) as u32)
        };
        if let Some(available) = count("available_count") {
            usage.rate_limit_reset_credits = Some(available);
        }
        if let Some(applicable) = count("applicable_available_count") {
            usage.applicable_reset_credits = Some(applicable);
        }
    }
    body.get("plan_type")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty())
        .map(str::to_lowercase)
}

/// 解析 wham/usage 响应里的订阅到期时间：优先 subscription_expires_at，
/// 其次 subscription_active_until、chatgpt_subscription_active_until；
/// 兼容 RFC3339 字符串与秒/毫秒级 Unix 时间戳。
pub fn wham_subscription_expires_at(body: &Value) -> Option<DateTime<Utc>> {
    [
        "subscription_expires_at",
        "subscription_active_until",
        "chatgpt_subscription_active_until",
    ]
    .into_iter()
    .find_map(|key| {
        let raw = body.get(key)?;
        if let Some(text) = raw.as_str() {
            let text = text.trim();
            if text.is_empty() {
                return None;
            }
            return text.parse::<DateTime<Utc>>().ok();
        }
        let unix = raw.as_i64().filter(|n| *n > 0)?;
        let secs = if unix > 1_000_000_000_000 {
            unix / 1000
        } else {
            unix
        };
        DateTime::from_timestamp(secs, 0)
    })
}

/// wham/rate-limit-reset-credits 列表里的单张「主动重置次数」券
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ResetCreditItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub reset_type: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub granted_at: String,
    #[serde(default)]
    pub expires_at: String,
    /// 上游声明的实际可消费截止时间；旧版/兼容响应可能只带 expires_at
    #[serde(default)]
    pub consumable_until: String,
}

impl ResetCreditItem {
    pub fn effective_expires_at(&self) -> &str {
        let consumable = self.consumable_until.trim();
        if consumable.is_empty() {
            self.expires_at.trim()
        } else {
            consumable
        }
    }
}

/// wham/rate-limit-reset-credits 响应体
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ResetCreditsList {
    #[serde(default)]
    pub available_count: u32,
    #[serde(default)]
    pub credits: Vec<ResetCreditItem>,
}

impl ResetCreditsList {
    /// 可用的 codex 限流重置券：reset_type=codex_rate_limits 且 status=available 且带有效期
    pub fn available_codex_credits(&self) -> Vec<&ResetCreditItem> {
        self.credits
            .iter()
            .filter(|c| {
                c.reset_type == "codex_rate_limits"
                    && c.status == "available"
                    && !c.effective_expires_at().is_empty()
            })
            .collect()
    }
}

/// 查询账号的主动重置次数明细（零额度成本）
pub async fn get_reset_credits(
    client: &reqwest::Client,
    url: &str,
    account: &CodexAccount,
) -> reqwest::Result<reqwest::Response> {
    with_codex_headers(client.get(url), account)
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(15))
        .send()
        .await
}

/// 消耗 1 次主动重置次数立即重置账号限流窗口；`redeem_request_id` 为上游幂等键
pub async fn consume_reset_credit(
    client: &reqwest::Client,
    url: &str,
    account: &CodexAccount,
    redeem_request_id: &str,
) -> reqwest::Result<reqwest::Response> {
    with_codex_headers(client.post(url), account)
        .header("Accept", "application/json")
        .json(&json!({ "redeem_request_id": redeem_request_id }))
        .timeout(Duration::from_secs(30))
        .send()
        .await
}
/// 网页端 /backend-api/subscriptions 响应中本服务关心的字段
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ChatGPTSubscription {
    #[serde(default)]
    pub active_until: String,
    /// 自动续期标记（上游响应保留字段，当前仅用于测试与诊断）
    #[serde(default)]
    #[allow(dead_code)]
    pub will_renew: bool,
}

impl ChatGPTSubscription {
    /// 解析 active_until（RFC3339）；缺失或非法返回 None
    pub fn active_until_time(&self) -> Option<DateTime<Utc>> {
        self.active_until.trim().parse::<DateTime<Utc>>().ok()
    }
}

/// 查询账号订阅信息（按工作区返回 active_until）。`browser_headers=true` 时使用浏览器伪装头，
/// 否则使用与 wham 一致的 Codex 身份头（参考 codex2api：先 Codex，403 再回退浏览器）。
pub async fn get_subscription(
    client: &reqwest::Client,
    url: &str,
    account: &CodexAccount,
    account_id: &str,
    browser_headers: bool,
) -> reqwest::Result<reqwest::Response> {
    let request = client.get(format!("{url}?account_id={account_id}"));
    let request = if browser_headers {
        request
            .bearer_auth(&account.access_token)
            .header("Accept", "application/json")
            .header("Origin", "https://chatgpt.com")
            .header("Referer", "https://chatgpt.com/")
            .header("User-Agent", BROWSER_USER_AGENT)
    } else {
        with_codex_headers(request, account).header("Accept", "application/json")
    };
    request.timeout(Duration::from_secs(15)).send().await
}

pub fn cooldown_after_429(body: &str, headers: &HeaderMap) -> Duration {
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    let error = parsed.as_ref().and_then(|v| v.get("error"));
    let body_secs = error
        .and_then(|e| e.get("resets_at"))
        .and_then(Value::as_i64)
        .and_then(|at| at.checked_sub(Utc::now().timestamp()))
        .filter(|s| *s > 0)
        .or_else(|| {
            error
                .and_then(|e| e.get("resets_in_seconds"))
                .and_then(Value::as_i64)
                .filter(|s| *s > 0)
        });
    if let Some(secs) = body_secs {
        return Duration::from_secs(secs as u64).min(MAX_COOLDOWN);
    }
    ["x-codex-primary-", "x-codex-secondary-"]
        .into_iter()
        .filter_map(|prefix| observe_header_window(headers, prefix))
        .filter(|obs| obs.used_percent >= 100.0)
        .filter_map(|obs| obs.reset_after_secs)
        .filter(|secs| secs.is_finite() && *secs > 0.0)
        .fold(None, |best: Option<f64>, secs| {
            Some(best.map_or(secs, |b| b.max(secs)))
        })
        .and_then(|secs| Duration::try_from_secs_f64(secs).ok())
        .map_or(DEFAULT_COOLDOWN, |d| d.min(MAX_COOLDOWN))
}

/// 请求体里的 usage 汇总（Responses `response.usage`）
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TokenUsage {
    pub input: u64,
    pub output: u64,
    pub cached: u64,
    pub reasoning: u64,
}

impl TokenUsage {
    pub fn from_response_usage(usage: &Value) -> Self {
        let num = |path: &[&str]| {
            path.iter()
                .try_fold(usage, |v, k| v.get(k))
                .and_then(Value::as_u64)
                .unwrap_or(0)
        };
        Self {
            input: num(&["input_tokens"]),
            output: num(&["output_tokens"]),
            cached: num(&["input_tokens_details", "cached_tokens"]),
            reasoning: num(&["output_tokens_details", "reasoning_tokens"]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (k, v) in pairs {
            map.insert(*k, HeaderValue::from_str(v).unwrap());
        }
        map
    }

    #[test]
    fn prepare_body_forces_codex_shape_and_drops_unsupported_fields() {
        let mut body = json!({
            "model": "gpt-5.5", "input": "hi", "temperature": 0.2, "max_output_tokens": 10,
            "previous_response_id": "x", "reasoning": {"effort": "max"}, "tools": [],
        });
        prepare_body(&mut body, "sess");
        assert_eq!(body["stream"], true);
        assert_eq!(body["store"], false);
        assert_eq!(body["instructions"], "");
        assert_eq!(body["prompt_cache_key"], "sess");
        assert_eq!(body["input"][0]["content"], "hi");
        assert_eq!(body["reasoning"]["effort"], "xhigh");
        assert_eq!(body["include"], json!([REASONING_INCLUDE]));
        for field in ["temperature", "max_output_tokens", "previous_response_id"] {
            assert!(body.get(field).is_none(), "{field}");
        }
    }

    #[test]
    fn prepare_body_keeps_only_upstream_service_tiers() {
        for (given, expected) in [
            ("fast", Some("priority")),
            ("priority", Some("priority")),
            ("ultrafast", Some("ultrafast")),
            ("flex", None),
            ("auto", None),
        ] {
            let mut body = json!({"service_tier": given});
            prepare_body(&mut body, "s");
            assert_eq!(
                body.get("service_tier").and_then(Value::as_str),
                expected,
                "{given}"
            );
        }
    }

    #[test]
    fn prepare_body_keeps_client_instructions_and_existing_include() {
        let mut body = json!({"instructions": "be brief", "include": ["a", REASONING_INCLUDE]});
        prepare_body(&mut body, "s");
        assert_eq!(body["instructions"], "be brief");
        assert_eq!(body["include"], json!(["a", REASONING_INCLUDE]));
    }

    #[test]
    fn usage_headers_fill_matching_windows() {
        let map = headers(&[
            ("x-codex-primary-used-percent", "42.5"),
            ("x-codex-primary-window-minutes", "300"),
            ("x-codex-primary-reset-after-seconds", "600"),
            ("x-codex-secondary-used-percent", "10"),
            ("x-codex-secondary-window-minutes", "10080"),
        ]);
        let mut usage = CodexUsage::default();
        assert!(apply_usage_headers(&mut usage, &map));
        assert_eq!(usage.percent_5h, Some(42.5));
        assert_eq!(usage.percent_7d, Some(10.0));
        assert_eq!(usage.daily_percent_7d.len(), 1);
        assert_eq!(usage.daily_percent_7d.values().next(), Some(&10.0));
        let reset = usage.reset_5h_at.unwrap() - Utc::now();
        assert!((590..=610).contains(&reset.num_seconds()));
        assert!(!apply_usage_headers(
            &mut CodexUsage::default(),
            &HeaderMap::new()
        ));
    }

    #[test]
    fn wham_usage_maps_windows_and_plan() {
        let body = json!({
            "plan_type": "Plus",
            "rate_limit": {
                "primary_window": {"used_percent": 30.0, "limit_window_seconds": 18000, "reset_after_seconds": 100},
                "secondary_window": {"used_percent": 55.0, "limit_window_seconds": 604800, "reset_after_seconds": 5000}
            }
        });
        let mut usage = CodexUsage::default();
        assert_eq!(apply_wham_usage(&mut usage, &body).as_deref(), Some("plus"));
        assert_eq!(
            (usage.percent_5h, usage.percent_7d),
            (Some(30.0), Some(55.0))
        );
        assert_eq!(usage.daily_percent_7d.len(), 1);
        assert_eq!(usage.daily_percent_7d.values().next(), Some(&55.0));
    }

    #[test]
    fn wham_usage_reads_reset_credits_counts() {
        let body = json!({
            "plan_type": "plus",
            "rate_limit_reset_credits": {"available_count": 2, "applicable_available_count": 0}
        });
        let mut usage = CodexUsage::default();
        apply_wham_usage(&mut usage, &body);
        assert_eq!(usage.rate_limit_reset_credits, Some(2));
        assert_eq!(usage.applicable_reset_credits, Some(0));
        // 缺失时保持原值（旧响应不覆盖已被明细校准的次数）
        apply_wham_usage(&mut usage, &json!({"plan_type": "plus"}));
        assert_eq!(usage.rate_limit_reset_credits, Some(2));
    }

    #[test]
    fn chatgpt_subscription_parses_active_until() {
        let sub: ChatGPTSubscription = serde_json::from_value(json!({
            "plan_type": "team5x",
            "active_until": "2027-01-09T00:00:00Z",
            "will_renew": true
        }))
        .unwrap();
        assert!(sub.will_renew);
        assert_eq!(
            sub.active_until_time().unwrap().to_rfc3339(),
            "2027-01-09T00:00:00+00:00"
        );
        let empty: ChatGPTSubscription = serde_json::from_value(json!({})).unwrap();
        assert!(empty.active_until_time().is_none());
    }

    #[test]
    fn wham_subscription_expiry_prefers_first_available_field() {
        let parse = |v: Value| wham_subscription_expires_at(&v).map(|t| t.to_rfc3339());
        assert_eq!(
            parse(json!({"subscription_expires_at": "2027-01-09T00:00:00Z"})).as_deref(),
            Some("2027-01-09T00:00:00+00:00")
        );
        assert_eq!(
            parse(json!({
                "subscription_expires_at": "",
                "subscription_active_until": "2027-01-09T08:00:00Z"
            }))
            .as_deref(),
            Some("2027-01-09T08:00:00+00:00")
        );
        assert_eq!(
            parse(json!({"chatgpt_subscription_active_until": "2027-01-09T00:00:00Z"})).as_deref(),
            Some("2027-01-09T00:00:00+00:00")
        );
        assert_eq!(
            parse(json!({"subscription_expires_at": 1793750400})).as_deref(),
            Some("2026-11-04T00:00:00+00:00")
        );
        assert_eq!(
            parse(json!({"subscription_expires_at": 1_793_750_400_000_i64})).as_deref(),
            Some("2026-11-04T00:00:00+00:00")
        );
        assert!(parse(json!({"plan_type": "plus"})).is_none());
    }

    #[test]
    fn reset_credit_list_filters_available_codex_credits() {
        let list: ResetCreditsList = serde_json::from_value(json!({
            "available_count": 2,
            "credits": [
                {"id": "a", "reset_type": "codex_rate_limits", "status": "available", "granted_at": "2026-12-01T00:00:00Z", "expires_at": "2026-12-30T00:00:00Z"},
                {"id": "b", "reset_type": "codex_rate_limits", "status": "available", "granted_at": "2026-12-02T00:00:00Z", "expires_at": "2026-12-20T00:00:00Z", "consumable_until": "2026-12-25T00:00:00Z"},
                {"id": "c", "reset_type": "other", "status": "available", "expires_at": "2026-12-30T00:00:00Z"},
                {"id": "d", "reset_type": "codex_rate_limits", "status": "consumed", "expires_at": "2026-12-30T00:00:00Z"},
                {"id": "e", "reset_type": "codex_rate_limits", "status": "available"}
            ]
        })).unwrap();
        let credits = list.available_codex_credits();
        assert_eq!(
            credits.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        // consumable_until 优先于 expires_at
        assert_eq!(credits[1].effective_expires_at(), "2026-12-25T00:00:00Z");
        assert_eq!(credits[0].effective_expires_at(), "2026-12-30T00:00:00Z");
    }

    #[test]
    fn cooldown_prefers_error_body_then_exhausted_window() {
        let none = HeaderMap::new();
        let body = r#"{"error":{"type":"usage_limit_reached","resets_in_seconds":3600}}"#;
        assert_eq!(cooldown_after_429(body, &none), Duration::from_secs(3600));
        let map = headers(&[
            ("x-codex-primary-used-percent", "100"),
            ("x-codex-primary-window-minutes", "300"),
            ("x-codex-primary-reset-after-seconds", "900"),
        ]);
        assert_eq!(cooldown_after_429("{}", &map), Duration::from_secs(900));
        assert_eq!(cooldown_after_429("oops", &none), DEFAULT_COOLDOWN);
    }

    #[test]
    fn abnormal_header_numbers_neither_panic_nor_poison_windows() {
        for bad in ["inf", "1e400", "NaN", "-5", "1e18", "9e15"] {
            let map = headers(&[
                ("x-codex-primary-used-percent", "100"),
                ("x-codex-primary-window-minutes", "300"),
                ("x-codex-primary-reset-after-seconds", bad),
            ]);
            let mut usage = CodexUsage::default();
            // 非法重置时间：不 panic；非有限值丢弃后回退窗口时长，越界值不写入窗口
            apply_usage_headers(&mut usage, &map);
            if let Some(at) = usage.reset_5h_at {
                assert!(at <= Utc::now() + chrono::Duration::hours(6), "{bad}");
            }
            let cooldown = cooldown_after_429("{}", &map);
            assert!(cooldown <= MAX_COOLDOWN, "{bad}");
        }
        let map = headers(&[
            ("x-codex-primary-used-percent", "100"),
            ("x-codex-primary-window-minutes", "inf"),
        ]);
        let mut usage = CodexUsage::default();
        assert!(!apply_usage_headers(&mut usage, &map));
    }

    #[test]
    fn cooldown_from_error_body_is_capped() {
        let none = HeaderMap::new();
        let body = r#"{"error":{"resets_in_seconds":9000000000000000000}}"#;
        assert_eq!(cooldown_after_429(body, &none), MAX_COOLDOWN);
        let body = format!(r#"{{"error":{{"resets_at":{}}}}}"#, i64::MIN);
        assert_eq!(cooldown_after_429(&body, &none), DEFAULT_COOLDOWN);
    }

    #[test]
    fn derived_session_id_is_stable_per_conversation() {
        let a = derive_session_id(1, "gpt-5.5", "hello");
        assert_eq!(a, derive_session_id(1, "gpt-5.5", "hello"));
        assert_ne!(a, derive_session_id(2, "gpt-5.5", "hello"));
        assert!(uuid::Uuid::parse_str(&a).is_ok());
    }
}
