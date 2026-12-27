// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! KiroProvider 结构体、常量与基础方法
//!
//! 核心组件，负责与 Kiro API 通信
//! 支持流式和非流式请求
//! 支持多账号故障转移和重试

use reqwest::Client;
use std::collections::HashMap;
use std::sync::Arc;

use crate::http_client::{ProxyConfig, client_builder};
#[cfg(test)]
use crate::kiro::endpoint::EndpointName;
use crate::kiro::endpoint::{Endpoint, EndpointBucketRegistry};
use crate::kiro::model::credentials::KiroCredentials;
use crate::kiro::token_manager::MultiTokenManager;
use crate::model::config::TlsBackend;
use crate::model::failure_log::FailureLogStore;
use crate::model::rpm::RpmTracker;
use crate::model::throttle_log::ThrottleLogStore;
use parking_lot::Mutex;
use tokio::sync::Semaphore;

/// 每个账号的最大重试次数
pub(crate) const MAX_RETRIES_PER_CREDENTIAL: usize = 3;

/// 总重试次数硬上限（避免无限重试）
pub(crate) const MAX_TOTAL_RETRIES: usize = 9;

/// 最大并发请求数（同时发往上游的请求上限）
pub(crate) const MAX_CONCURRENT_REQUESTS: usize = 50;

/// 单账号最大并发请求数
pub(crate) const MAX_CONCURRENT_PER_CREDENTIAL: usize = 20;

/// 所有上游 API 请求统一使用的 HTTP 总超时（秒）。
///
/// 历史上曾按请求类型分档：压缩请求 1000s（历史修复 commit 9338888，大上下文
/// 非流式 502），普通请求 180s（commit d669fb6，意图是让网络异常时报错更快）。
/// 但 `reqwest::Client::timeout` 是覆盖「发请求到读完整个响应体」的总超时，
/// 流式响应的持续生成阶段同样受它约束——100K+ 输入的长生成请求实测可超过 180s，
/// 会被该超时在中途掐断（表现为 `error decoding response body` / 502），
/// 生产日志已实证（三次流式失败 + 一次非流式 502 耗时全部 ≈180s）。
/// 故统一回 1000s：上游正常生成耗时不受影响（超时只是上限），
/// 真正挂死的连接由 TCP keepalive 与客户端自身重试兜底。
pub(crate) const UPSTREAM_TIMEOUT_SECS: u64 = 1000;

/// 上游 Client：总超时之外再加读空闲超时（`read_timeout_secs` 为 0 时不加）
fn build_upstream_client(
    proxy: Option<&ProxyConfig>,
    tls_backend: TlsBackend,
    read_timeout_secs: u64,
) -> anyhow::Result<Client> {
    let mut builder = client_builder(proxy, UPSTREAM_TIMEOUT_SECS, tls_backend)?;
    if read_timeout_secs > 0 {
        builder = builder.read_timeout(std::time::Duration::from_secs(read_timeout_secs));
    }
    Ok(builder.build()?)
}

/// Kiro API Provider
///
/// 核心组件，负责与 Kiro API 通信
/// 支持多账号故障转移和重试机制
pub struct KiroProvider {
    pub(crate) token_manager: Arc<MultiTokenManager>,
    /// 全局代理配置（用于账号无自定义代理时的回退）
    pub(crate) global_proxy: Option<ProxyConfig>,
    /// Client 缓存：key = effective proxy config，value = reqwest::Client
    /// 流式与非流式统一复用同一连接池（超时均为 UPSTREAM_TIMEOUT_SECS），避免连接池无故劈半。
    pub(crate) client_cache: Mutex<HashMap<Option<ProxyConfig>, Client>>,
    /// TLS 后端配置
    pub(crate) tls_backend: TlsBackend,
    /// 并发控制信号量，限制同时发往上游的请求数
    pub(crate) concurrency_limit: Arc<Semaphore>,
    /// 单账号并发信号量：限制每个账号的同时请求数
    pub(crate) credential_semaphores: Mutex<HashMap<u64, Arc<tokio::sync::Semaphore>>>,
    /// RPM 追踪器（可选，用于记录账号维度的 RPM）
    pub(crate) rpm_tracker: Option<Arc<RpmTracker>>,
    /// 限流日志存储（可选）
    pub(crate) throttle_log_store: Option<Arc<ThrottleLogStore>>,
    /// 失败日志存储（可选）
    pub(crate) failure_log_store: Option<Arc<FailureLogStore>>,
    /// 端点级 429 状态注册表（多端点 LB 使用）
    pub(crate) endpoint_registry: Arc<EndpointBucketRegistry>,
}

impl KiroProvider {
    /// 创建新的 KiroProvider 实例
    #[cfg(test)]
    pub fn new(token_manager: Arc<MultiTokenManager>) -> Self {
        Self::with_proxy(token_manager, None)
    }

    /// 创建带代理配置的 KiroProvider 实例
    pub fn with_proxy(token_manager: Arc<MultiTokenManager>, proxy: Option<ProxyConfig>) -> Self {
        let tls_backend = token_manager.config().tls_backend;
        let read_timeout = token_manager.config().upstream_read_timeout_secs;
        let initial_client = build_upstream_client(proxy.as_ref(), tls_backend, read_timeout)
            .expect("创建 HTTP 客户端失败");
        let mut cache = HashMap::new();
        cache.insert(proxy.clone(), initial_client);

        Self {
            token_manager,
            global_proxy: proxy,
            client_cache: Mutex::new(cache),
            tls_backend,
            concurrency_limit: Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS)),
            credential_semaphores: Mutex::new(HashMap::new()),
            rpm_tracker: None,
            throttle_log_store: None,
            failure_log_store: None,
            endpoint_registry: Arc::new(EndpointBucketRegistry::new()),
        }
    }

    /// 设置 RPM 追踪器
    pub fn with_rpm_tracker(mut self, tracker: Arc<RpmTracker>) -> Self {
        self.rpm_tracker = Some(tracker);
        self
    }

    /// 设置限流日志存储
    pub fn with_throttle_log_store(mut self, store: Arc<ThrottleLogStore>) -> Self {
        self.throttle_log_store = Some(store);
        self
    }

    /// 设置失败日志存储
    pub fn with_failure_log_store(mut self, store: Arc<FailureLogStore>) -> Self {
        self.failure_log_store = Some(store);
        self
    }

    /// 根据账号的代理配置获取（或创建并缓存）对应的 reqwest::Client。
    ///
    /// - 合并流式/非流式连接池（忽略已废弃的 `use_long_timeout`）；
    /// - 绝不在持有 `client_cache` Mutex 期间调用 `build_client`（避免系统根证书扫描阻塞并发查表）；
    /// - 设上限 64 条防止动态修改代理导致旧连接池无界驻留。
    pub(crate) fn client_for(
        &self,
        credentials: &KiroCredentials,
        _use_long_timeout: bool,
    ) -> anyhow::Result<Client> {
        const MAX_CLIENT_CACHE_ENTRIES: usize = 64;
        let effective = credentials.effective_proxy(self.global_proxy.as_ref());
        if let Some(client) = self.client_cache.lock().get(&effective) {
            return Ok(client.clone());
        }
        let client = build_upstream_client(
            effective.as_ref(),
            self.tls_backend,
            self.token_manager.config().upstream_read_timeout_secs,
        )?;
        let mut cache = self.client_cache.lock();
        if let Some(existing) = cache.get(&effective) {
            return Ok(existing.clone());
        }
        if cache.len() >= MAX_CLIENT_CACHE_ENTRIES
            && let Some(evict) = cache.keys().find(|k| **k != self.global_proxy).cloned()
        {
            cache.remove(&evict);
        }
        cache.insert(effective, client.clone());
        Ok(client)
    }

    /// 获取指定账号的并发信号量（懒初始化）
    pub(crate) fn semaphore_for(&self, credential_id: u64) -> Arc<tokio::sync::Semaphore> {
        let mut map = self.credential_semaphores.lock();
        map.entry(credential_id)
            .or_insert_with(|| Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_PER_CREDENTIAL)))
            .clone()
    }

    /// 重试预算使用的账号池大小：只统计未禁用账号，绑定 Key 时只统计绑定范围内的未禁用账号。
    /// 至少为 1，全部禁用时仍进入循环，由 acquire_context 返回明确的“无可用账号”错误。
    pub(crate) fn retry_pool_size(&self, bound_ids: &[u64]) -> usize {
        if bound_ids.is_empty() {
            self.token_manager.available_count().max(1)
        } else {
            self.token_manager.available_count_in(bound_ids).max(1)
        }
    }

    /// 获取 token_manager 的引用
    pub fn token_manager(&self) -> &MultiTokenManager {
        &self.token_manager
    }

    pub fn token_manager_arc(&self) -> Arc<MultiTokenManager> {
        Arc::clone(&self.token_manager)
    }

    /// 获取 API 基础 URL（使用 config 级 api_region + 默认 Ide 端点）
    #[cfg(test)]
    pub fn base_url(&self) -> String {
        let region = self.token_manager.config().effective_api_region();
        let endpoint = Endpoint::by_name(EndpointName::Ide, region);
        format!("https://{}/generateAssistantResponse", endpoint.host)
    }

    /// 获取 API 基础域名（使用 config 级 api_region + 默认 Ide 端点）
    #[cfg(test)]
    pub fn base_domain(&self) -> String {
        Endpoint::by_name(
            EndpointName::Ide,
            self.token_manager.config().effective_api_region(),
        )
        .host
    }

    /// 获取 API 基础 URL（按指定 endpoint；`cli` 为 true 则使用 kiro-cli 的根路径 + x-amz-target 形态）
    pub(crate) fn base_url_for(&self, endpoint: &Endpoint, cli: bool) -> String {
        if cli {
            format!("https://{}/", endpoint.host)
        } else {
            format!("https://{}/generateAssistantResponse", endpoint.host)
        }
    }

    /// 获取账号级 MCP API URL（MCP 端点不走多端点 LB）
    pub(crate) fn mcp_url_for(&self, credentials: &KiroCredentials) -> String {
        format!(
            "https://q.{}.amazonaws.com/mcp",
            credentials.effective_api_region(self.token_manager.config())
        )
    }

    /// 获取账号级 API 基础域名（按指定 endpoint）
    pub(crate) fn base_domain_for(
        &self,
        _credentials: &KiroCredentials,
        endpoint: &Endpoint,
    ) -> String {
        endpoint.host.clone()
    }

    /// 完整校验请求后再使用已提取的元数据进行路由。
    pub(crate) fn extract_request_meta(
        request_body: &str,
    ) -> (Option<String>, Option<String>, &'static str) {
        if let Some(scan) = scan_request(request_body) {
            return (scan.model, scan.continuation, scan.mode);
        }
        Self::request_meta_from_dom(request_body)
    }

    pub(super) fn request_meta_from_dom(
        body: &str,
    ) -> (Option<String>, Option<String>, &'static str) {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
            return (None, None, "vibe");
        };
        let state = &value["conversationState"];
        (
            state
                .pointer("/currentMessage/userInputMessage/modelId")
                .and_then(|v| v.as_str())
                .map(str::to_owned),
            state["agentContinuationId"].as_str().map(str::to_owned),
            if state["agentTaskType"] == "spectask" {
                "spectask"
            } else {
                "vibe"
            },
        )
    }

    /// 从请求体中提取模型信息（零 DOM 轻量反序列化）
    #[cfg(test)]
    pub(crate) fn extract_model_from_request(request_body: &str) -> Option<String> {
        Self::extract_request_meta(request_body).0
    }

    /// 从请求体中提取 agentTaskType（零 DOM 轻量反序列化）
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn extract_agent_task_type_from_request(request_body: &str) -> &'static str {
        Self::extract_request_meta(request_body).2
    }

    /// 提取 conversationState.agentContinuationId（零 DOM 轻量反序列化）
    pub(crate) fn extract_continuation_id_from_request(request_body: &str) -> Option<String> {
        Self::extract_request_meta(request_body).1
    }
}

/// 同一遍扫描中借用顶层字段并提取路由元数据。整包通过校验后才能使用扫描结果。
pub(super) struct ScannedRequest<'a> {
    pub fields: Vec<(&'a str, &'a str)>,
    pub model: Option<String>,
    continuation: Option<String>,
    mode: &'static str,
}

#[derive(Clone, Copy)]
enum ObjectPath {
    Root,
    Conversation,
    CurrentMessage,
    UserInput,
    Other,
}

struct Scanner<'a> {
    input: &'a str,
    pos: usize,
    found: ScannedRequest<'a>,
}

pub(super) fn scan_request(input: &str) -> Option<ScannedRequest<'_>> {
    let mut scanner = Scanner {
        input,
        pos: 0,
        found: ScannedRequest {
            fields: Vec::with_capacity(4),
            model: None,
            continuation: None,
            mode: "vibe",
        },
    };
    if scanner.token()? != b'{' {
        return None;
    }
    scanner.object(ObjectPath::Root, 1)?;
    scanner.skip_whitespace();
    (scanner.pos == input.len()).then_some(scanner.found)
}

impl<'a> Scanner<'a> {
    fn skip_whitespace(&mut self) {
        while matches!(
            self.input.as_bytes().get(self.pos),
            Some(b' ' | b'\t' | b'\r' | b'\n')
        ) {
            self.pos += 1;
        }
    }

    fn token(&mut self) -> Option<u8> {
        self.skip_whitespace();
        self.input.as_bytes().get(self.pos).copied()
    }

    fn object(&mut self, path: ObjectPath, depth: usize) -> Option<()> {
        self.pos += 1;
        if self.token()? == b'}' {
            self.pos += 1;
            return Some(());
        }
        let mut seen = std::collections::HashSet::new();
        loop {
            if self.token()? != b'"' {
                return None;
            }
            let start = self.pos + 1;
            self.string()?;
            let key = &self.input[start..self.pos - 1];
            if key.contains('\\') || !seen.insert(key) || self.token()? != b':' {
                return None;
            }
            self.pos += 1;
            self.token()?;
            let start = self.pos;
            let child = match (path, key) {
                (ObjectPath::Root, "conversationState") => ObjectPath::Conversation,
                (ObjectPath::Conversation, "currentMessage") => ObjectPath::CurrentMessage,
                (ObjectPath::CurrentMessage, "userInputMessage") => ObjectPath::UserInput,
                _ => ObjectPath::Other,
            };
            self.value(child, depth + 1)?;
            let raw = &self.input[start..self.pos];
            match (path, key) {
                (ObjectPath::Root, _) => self.found.fields.push((key, raw)),
                (ObjectPath::Conversation, "agentContinuationId") => {
                    self.found.continuation = serde_json::from_str::<String>(raw).ok()
                }
                (ObjectPath::Conversation, "agentTaskType") if raw == r#""spectask""# => {
                    self.found.mode = "spectask"
                }
                (ObjectPath::UserInput, "modelId") => {
                    self.found.model = serde_json::from_str::<String>(raw).ok()
                }
                _ => {}
            }
            match self.token()? {
                b'}' => {
                    self.pos += 1;
                    return Some(());
                }
                b',' => self.pos += 1,
                _ => return None,
            }
        }
    }

    fn value(&mut self, path: ObjectPath, depth: usize) -> Option<()> {
        // 深层嵌套由 serde 按其递归上限解释。
        if depth > 64 {
            return None;
        }
        match self.token()? {
            b'{' => self.object(path, depth),
            b'[' => {
                self.pos += 1;
                if self.token()? != b']' {
                    loop {
                        self.value(ObjectPath::Other, depth + 1)?;
                        match self.token()? {
                            b']' => break,
                            b',' => self.pos += 1,
                            _ => return None,
                        }
                    }
                }
                self.pos += 1;
                Some(())
            }
            b'"' => self.string(),
            _ => {
                let start = self.pos;
                while let Some(&c) = self.input.as_bytes().get(self.pos) {
                    if matches!(c, b' ' | b'\t' | b'\r' | b'\n' | b',' | b']' | b'}') {
                        break;
                    }
                    self.pos += 1;
                }
                match &self.input[start..self.pos] {
                    "true" | "false" | "null" => Some(()),
                    number => serde_json::from_str::<serde_json::Number>(number)
                        .ok()
                        .map(|_| ()),
                }
            }
        }
    }

    fn string(&mut self) -> Option<()> {
        let bytes = self.input.as_bytes();
        self.pos += 1;
        loop {
            // 并行校验 64 字节正文及常见转义。遇闭合引号、连续反斜杠或其他
            // 特殊字节时，从当前块起点逐字节解析。
            if let Some(block) = bytes.get(self.pos - 1..self.pos + 64) {
                // 前一字节可能属于刚消费的反斜杠对，保守地交给标量分支。
                // 使用按位布尔运算，便于编译器将整个块向量化。
                let mut special = block[0] == b'\\';
                for i in 0..64 {
                    let prev_slash = block[i] == b'\\';
                    let c = block[i + 1];
                    let quote = c == b'"';
                    let simple_escape = quote | (c == b'n') | (c == b'r') | (c == b't');
                    special |= (c < 0x20) | (quote & !prev_slash) | (prev_slash & !simple_escape);
                }
                if !special {
                    self.pos += 64 - usize::from(block[64] == b'\\');
                    continue;
                }
            }
            let end = (self.pos + 64).min(bytes.len());
            while self.pos < end {
                match bytes[self.pos] {
                    b'"' => {
                        self.pos += 1;
                        return Some(());
                    }
                    b'\\' => match bytes.get(self.pos + 1)? {
                        // 保守处理双重编码的 Unicode 前缀（如工具返回的内层 JSON）。
                        b'\\' if bytes.get(self.pos + 2) == Some(&b'u') => return None,
                        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => self.pos += 2,
                        // Unicode 转义也能表达键名和 thinking 标签，统一回退 DOM。
                        _ => return None,
                    },
                    0..=0x1f => return None,
                    _ => self.pos += 1,
                }
            }
            if self.pos == bytes.len() {
                return None;
            }
        }
    }
}
