//! StreamContext 主结构：聚合单次流式请求的全部状态（事件缓冲、块状态、usage 统计），是 SSE 状态机的上下文载体。
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use serde_json::json;
use uuid::Uuid;

use crate::cache::PromptCacheUsage;
use crate::kiro::model::events::Event;
use crate::model::usage::{RequestGuard, UsageTracker};

use super::calib::cap_input_tokens;
use super::state::{SseEvent, SseStateManager};
use super::thinking::{
    find_real_thinking_end_tag, find_real_thinking_end_tag_at_buffer_end,
    find_real_thinking_start_tag, tag_buffer_boundary,
};
use crate::model::client_token_scale::ClientTokenScale;

mod metrics;
mod native;
mod tool_use;

/// 流处理上下文
pub struct StreamContext {
    /// SSE 状态管理器
    pub state_manager: SseStateManager,
    client_scale: ClientTokenScale,
    /// 请求的模型名称
    pub model: String,
    /// 消息 ID
    pub message_id: String,
    /// 输入 tokens（估算值）
    pub input_tokens: i32,
    /// 从 contextUsageEvent 计算的实际输入 tokens
    pub context_input_tokens: Option<i32>,
    /// 计费口径的输出全文缓冲（含 thinking），收尾一次性 BPE 编码。见 `output_tokens()`
    pub output_full_text: String,
    /// 上报口径的输出全文缓冲（不含 thinking），收尾一次性 BPE 编码。见 `visible_output_tokens()`
    pub visible_full_text: String,
    /// 客户端实际收到的 thinking 全文缓存（BPE 真值统计口径，
    /// 落库时一次性 count_tokens）。见 `thinking_token_count()`
    pub thinking_full_text: String,
    /// 工具块索引映射 (tool_id -> block_index)
    pub tool_block_indices: HashMap<String, i32>,
    /// thinking 是否启用
    pub thinking_enabled: bool,
    /// thinking 内容缓冲区
    pub thinking_buffer: String,
    /// 是否在 thinking 块内
    pub in_thinking_block: bool,
    /// thinking 块是否已提取完成
    pub thinking_extracted: bool,
    /// thinking 块索引
    pub thinking_block_index: Option<i32>,
    /// 文本块索引（thinking 启用时动态分配）
    pub text_block_index: Option<i32>,
    /// 是否需要剥离 thinking 内容开头的换行符
    /// 模型输出 `<thinking>\n` 时，`\n` 可能与标签在同一 chunk 或下一 chunk
    strip_thinking_leading_newline: bool,
    /// signature_delta 是否已发送（签名只能在 content_block_stop 之前发送一次）
    signature_sent: bool,
    /// 原生推理块独立于旧文本标签状态。
    native_thinking_index: Option<i32>,
    native_thinking_seen: bool,
    /// 用量追踪器（可选）
    usage_tracker: Option<Arc<UsageTracker>>,
    /// API Key ID（用于用量记录）
    api_key_id: Option<u32>,
    /// 账号 ID（用于用量记录）
    credential_id: Option<u64>,
    /// 客户端 IP（用于用量记录）
    client_ip: Option<String>,
    /// 客户端 User-Agent（用于用量记录）
    user_agent: Option<String>,
    /// 模拟出的 prompt cache usage
    prompt_cache_usage: PromptCacheUsage,
    /// 从 meteringEvent 获取的真实 credits 消耗
    pub metering_usage: Option<f64>,
    /// 已成功接入桥接续流，累计输出不能与末轮积分用于反推。
    has_continuation: bool,
    /// 从 meteringEvent 获取的 cache read tokens（Kiro 透传时有值）
    metering_cache_read_tokens: Option<i32>,
    /// 从 meteringEvent 获取的 cache creation tokens（Kiro 透传时有值）
    metering_cache_creation_tokens: Option<i32>,
    /// 从 contextUsageEvent 获取的上下文使用百分比（0-100）
    context_usage_percentage: Option<f64>,
    /// 缓存前缀估算 token 数：system + tools + history[0..n-1] 的本地字符估算。
    /// cache_read 派生主路径 —— 优先级高于 PromptCacheUsage 模拟兜底。
    /// `Some(0)` 表示"已估算且无前缀"（首条请求且无 system/tools），cache_read=0；
    /// `None` 表示"未注入估算"，降级到模拟值。
    prefix_estimated_tokens: Option<i32>,
    /// 断点缓存记账（promptCacheAccounting 开启时注入）—— 优先级高于前缀估算
    cache_accounting: Option<crate::cache::breakpoint::CacheAccounting>,
    /// 请求的 effort 级别（output_config 存在时取值），随 usage 记录入库
    effort: Option<String>,
    /// 思考文本化转换器（None = 关闭，出站事件原样输出）
    thinking_text: Option<crate::anthropic::stream::ThinkingTextRewriter>,
    redactor: Option<crate::redact::StreamRestorer<'static>>,
    /// 响应前缀防护：剔除模型偶发回声用户 `<system-reminder>` 块的情况（见模块文档）
    echo_guard: super::echo_guard::ResponseEchoGuard,
    /// 请求计时起点（进入 handler 时注入；None = 未注入，落库时不计耗时）
    pub(crate) request_started_at: Option<Instant>,
    /// 首个上游业务事件时刻（keepalive 不计；None = 尚未收到或未注入起点）
    pub(crate) first_token_at: Option<Instant>,
    /// 会话 conversationId（cache-miss 诊断按会话计算结算间隔与凭据变化）
    conversation_id: Option<String>,
    /// 会话结束时追加 credits 汇总行（None = 关闭）
    credits_footer: Option<crate::anthropic::stream::CreditsFooterRequest>,
    /// 本请求的 credits 是否已计入会话累计（重复收尾不得重复记账、重复追加汇总行）
    credits_recorded: bool,
    /// 本请求是子代理请求：credits 计入主对话 turn，但不输出汇总行
    credits_is_sub: bool,
    /// 客户端入口协议（None = 未注入，落库缺省；正常路径均由 handler 注入）
    protocol: Option<crate::anthropic::types::ApiProtocol>,
    /// 请求结果守卫：正常落库时解除，未走到终点就被丢弃即记为客户端取消
    request_guard: Option<RequestGuard>,
    /// 多账号 Token 管理器（用于按轮次上报真实 credits 消耗，驱动保留额度保护）
    token_manager: Option<Arc<crate::kiro::token_manager::MultiTokenManager>>,
    /// 当前上游轮次实际使用的账号 ID（桥接续流换号时会更新）
    round_credential_id: Option<u64>,
    /// 当前上游轮次绑定账号的身份版本号（防止换身份后旧轮次扣减误作用于新身份）
    round_identity_version: Option<u64>,
    /// 当前上游轮次最新解码到的 metering credits（尚未向 token_manager 提交）
    round_metering_usage: Option<f64>,
    /// 已向 token_manager 提交的前序轮次 credits 累计和（供整轮展示汇总）
    settled_metering_total: f64,
    /// 各工具调用已收到的参数分片，stop 时校验是否为合法 JSON
    tool_input_buffers: HashMap<String, String>,
    /// 上游返回过非法工具参数，响应已按错误结束
    pub(crate) invalid_tool_input: bool,
}

impl StreamContext {
    #[cfg(test)]
    pub fn new_with_thinking(
        model: impl Into<String>,
        input_tokens: i32,
        thinking_enabled: bool,
    ) -> Self {
        Self::new_with_scale(model, input_tokens, thinking_enabled, ClientTokenScale::ONE)
    }

    pub(crate) fn new_with_scale(
        model: impl Into<String>,
        input_tokens: i32,
        thinking_enabled: bool,
        client_scale: ClientTokenScale,
    ) -> Self {
        Self {
            state_manager: SseStateManager::new(),
            client_scale,
            thinking_text: None,
            redactor: None,
            model: model.into(),
            message_id: format!("msg_{}", Uuid::new_v4().to_string().replace('-', "")),
            input_tokens,
            context_input_tokens: None,
            output_full_text: String::new(),
            visible_full_text: String::new(),
            thinking_full_text: String::new(),
            tool_block_indices: HashMap::new(),
            thinking_enabled,
            thinking_buffer: String::new(),
            in_thinking_block: false,
            thinking_extracted: false,
            thinking_block_index: None,
            text_block_index: None,
            strip_thinking_leading_newline: false,
            signature_sent: false,
            native_thinking_index: None,
            native_thinking_seen: false,
            usage_tracker: None,
            api_key_id: None,
            credential_id: None,
            client_ip: None,
            user_agent: None,
            prompt_cache_usage: PromptCacheUsage::uncached(input_tokens),
            metering_usage: None,
            has_continuation: false,
            metering_cache_read_tokens: None,
            metering_cache_creation_tokens: None,
            context_usage_percentage: None,
            prefix_estimated_tokens: None,
            cache_accounting: None,
            effort: None,
            echo_guard: super::echo_guard::ResponseEchoGuard::new(),
            request_started_at: None,
            first_token_at: None,
            conversation_id: None,
            credits_footer: None,
            credits_recorded: false,
            credits_is_sub: false,
            protocol: None,
            request_guard: None,
            token_manager: None,
            round_credential_id: None,
            round_identity_version: None,
            round_metering_usage: None,
            settled_metering_total: 0.0,
            tool_input_buffers: HashMap::new(),
            invalid_tool_input: false,
        }
    }

    /// 注入多账号 Token 管理器（用于在每轮结束或流中止时上报真实 credits 消耗，驱动保留额度保护）
    pub fn with_token_manager(
        mut self,
        token_manager: Arc<crate::kiro::token_manager::MultiTokenManager>,
    ) -> Self {
        self.token_manager = Some(token_manager);
        self
    }

    /// 绑定首轮实际执行请求时的账号 ID 与身份版本号（由 provider 在选号瞬间捕获并透传）
    pub fn with_round_identity(mut self, credential_id: u64, identity_version: u64) -> Self {
        self.round_credential_id = Some(credential_id);
        self.round_identity_version = Some(identity_version);
        self
    }

    /// 结算当前上游轮次已解码到的 credits 到 `MultiTokenManager`（幂等：每轮恰好提交一次）。
    ///
    /// 在桥接续请求发起前、流正常收尾、错误收尾及 `Drop` 时调用，
    /// 确保无论正常结束、超时、失败还是客户端中途断开都不丢账、不重复记账。
    pub fn flush_current_round_credits(&mut self) {
        let Some(credits) = self.round_metering_usage.take() else {
            return;
        };
        self.settled_metering_total += credits;
        if let (Some(tm), Some(cred_id)) = (&self.token_manager, self.round_credential_id) {
            tm.record_credits_used_for_identity(cred_id, self.round_identity_version, credits);
        }
    }

    /// 切换到桥接续流新轮次的实际账号 ID 与身份版本号（先结算上一轮未提交的 credits）
    pub fn set_round_credential(&mut self, credential_id: u64, identity_version: u64) {
        self.flush_current_round_credits();
        self.round_credential_id = Some(credential_id);
        self.round_identity_version = Some(identity_version);
    }

    /// 注入请求结果守卫（用于记录失败 / 客户端取消，见 `model::usage::RequestGuard`）
    pub fn with_request_guard(mut self, guard: Option<RequestGuard>) -> Self {
        self.request_guard = guard;
        self
    }

    /// 请求失败（上游流中断、空响应、超时等）：记录失败原因并解除守卫
    pub fn fail_request(&mut self, message: &str) {
        if let Some(guard) = self.request_guard.as_mut() {
            guard.fail(message);
        }
    }

    /// 注入请求计时起点（进入 handler 时调用；首个客户端可见 SSE 产出时计算首字延迟）
    pub fn with_request_started_at(mut self, started_at: Instant) -> Self {
        self.request_started_at = Some(started_at);
        self
    }

    /// 注入会话 conversationId（cache-miss 诊断按会话计算结算间隔与凭据变化）
    pub fn with_conversation_id(mut self, conversation_id: Option<String>) -> Self {
        self.conversation_id = conversation_id;
        self
    }

    /// 开启会话结束时的 credits 汇总行；需要已注入 conversationId（用于按会话累计）。
    /// 同时登记本请求的开始，新一轮会清零 turn 累计并以 `started_at` 作为 Time 起点。
    pub fn with_credits_footer(
        mut self,
        request: Option<crate::anthropic::stream::CreditsFooterRequest>,
        started_at: Instant,
    ) -> Self {
        if let (Some(req), Some(conv)) = (request, self.conversation_id.as_deref()) {
            self.credits_is_sub =
                crate::anthropic::stream::begin_request(conv, req.chain, req.new_turn, started_at);
            self.credits_footer = Some(req);
        }
        self
    }

    /// 标记首个客户端可见 SSE 产出的时刻（幂等：仅首次调用生效；空输出帧与
    /// keepalive 不经过此路径，调用侧按「本帧是否产出非空 SSE 事件」判定）
    pub fn mark_first_token(&mut self) {
        if self.first_token_at.is_none() {
            self.first_token_at = Some(Instant::now());
        }
        if let Some(guard) = self.request_guard.as_mut() {
            guard.mark_first_token();
        }
    }

    /// 设置 prompt cache usage
    pub fn with_prompt_cache_usage(mut self, usage: PromptCacheUsage) -> Self {
        self.prompt_cache_usage = usage;
        self
    }

    /// 设置缓存前缀估算 token 数（system + tools + history[0..n-1] 本地估算）。
    /// 显式注入后，即使前缀 = 0 也会被选用（cache_read=0，全部计为 new_input）。
    pub fn with_prefix_estimated_tokens(mut self, prefix: i32) -> Self {
        self.prefix_estimated_tokens = Some(prefix);
        self
    }

    pub(crate) fn mark_continuation(&mut self) {
        self.flush_current_round_credits();
        self.has_continuation = true;
    }

    /// 注入断点缓存记账（None 时维持前缀估算路径）
    pub fn with_cache_accounting(
        mut self,
        accounting: Option<crate::cache::breakpoint::CacheAccounting>,
    ) -> Self {
        self.cache_accounting = accounting;
        self
    }

    /// 开启思考文本化：出站 SSE 的 thinking 块改写为 text 块（见 `thinking_text` 模块）
    pub fn with_thinking_as_text(
        mut self,
        style: Option<crate::anthropic::stream::ThinkingTextStyle>,
    ) -> Self {
        // 折叠开关在构建改写器时读取一次：热切换只影响之后的新请求，同一请求内前后一致
        self.thinking_text = style.map(|style| {
            crate::anthropic::stream::ThinkingTextRewriter::with_style(style)
                .with_collapse(crate::anthropic::stream::thinking_collapse_enabled())
        });
        self
    }

    /// 按请求入口脱敏时的 Scope 快照启用流式还原器（不读构造时刻的全局开关）
    pub fn with_redactor_scope(mut self, scope: crate::redact::Scope) -> Self {
        self.redactor = crate::redact::StreamRestorer::from_scope(scope);
        self
    }

    /// 出站事件统一经此处理：开启文本化时改写 thinking 块，否则原样返回
    pub(crate) fn render_outbound(&mut self, events: Vec<SseEvent>) -> Vec<SseEvent> {
        let events = match self.thinking_text.as_mut() {
            Some(rewriter) => rewriter.rewrite(events),
            None => events,
        };
        match self.redactor.as_mut() {
            Some(restorer) => restorer.process(events),
            None => events,
        }
    }

    /// 设置 effort 级别（随 usage 记录入库）
    pub fn with_effort(mut self, effort: Option<String>) -> Self {
        self.effort = effort;
        self
    }

    /// 设置入口协议（随 usage 记录入库）
    pub fn with_protocol(mut self, protocol: crate::anthropic::types::ApiProtocol) -> Self {
        self.protocol = Some(protocol);
        self
    }

    /// 设置用量追踪
    pub fn with_usage_tracking(
        mut self,
        tracker: Option<Arc<UsageTracker>>,
        api_key_id: Option<u32>,
        credential_id: Option<u64>,
        client_ip: Option<String>,
        user_agent: Option<String>,
    ) -> Self {
        self.usage_tracker = tracker;
        self.api_key_id = api_key_id;
        self.credential_id = credential_id;
        if self.round_credential_id.is_none() {
            self.round_credential_id = credential_id;
        }
        self.client_ip = client_ip;
        self.user_agent = user_agent;
        self
    }

    /// 派生对客户端上报的 (non_cached_input, cache_creation, cache_read)。
    ///
    /// message_start 与末尾 message_delta 必须共用此逻辑：早前两者分别取
    /// `prompt_cache_usage` 随机模拟值与前缀估算，导致 message_start 报出
    /// cache_creation > 0 而 message_delta 报 0。客户端按字段取 max 记账，
    /// 于是每个请求都凭空多出一笔 cache write（实测 2.6k / 会话）。
    ///
    /// 优先级：
    ///   1. Kiro metering 透传 cache_read/creation（实测当前版本不透传，保留兜底；
    ///      message_start 阶段 metering 事件尚未到达，天然落到 2/3）
    ///   2. 断点缓存记账 cache_accounting（promptCacheAccounting 开启时）
    ///   3. 前缀估算混合校准 refine_prefix_cache_read（credits_used 仅传入落库路径）← 主路径
    ///   4. PromptCacheUsage 模拟值（仅当前缀未注入）
    ///
    /// `billed_output_tokens` 由调用方传入（BPE 全文编码 O(n)，收尾路径算一次复用，
    /// 避免重复编码；message_start 阶段传 0 —— 彼时全文为空，编码结果本就是 0）。
    pub(crate) fn derive_report_cache_usage(
        &self,
        input_tokens: i32,
        credits_used: Option<f64>,
        billed_output_tokens: i32,
    ) -> (i32, i32, i32) {
        if let (Some(read), Some(creation)) = (
            self.metering_cache_read_tokens,
            self.metering_cache_creation_tokens,
        ) {
            let usage = PromptCacheUsage {
                cache_read_input_tokens: read,
                cache_creation_input_tokens: creation,
                ..Default::default()
            }
            .clamp_to_total(input_tokens);
            (
                usage.input_tokens,
                usage.cache_creation_input_tokens,
                usage.cache_read_input_tokens,
            )
        } else if let Some(acc) = &self.cache_accounting {
            let u = acc.usage_for(input_tokens);
            (
                u.input_tokens,
                u.cache_creation_input_tokens,
                u.cache_read_input_tokens,
            )
        } else if let Some(prefix) = self.prefix_estimated_tokens {
            let credits = if self.has_continuation {
                None
            } else {
                credits_used
            };
            let refine = |c| {
                crate::model::usage::refine_prefix_cache_read(
                    &self.model,
                    prefix,
                    input_tokens,
                    billed_output_tokens,
                    c,
                )
            };
            let mut read = refine(credits);
            // thinking 的 credits 含上游不回传的思考 token，实测费率表（关闭 thinking）
            // 的无缓存基线因此偏低，会把真实命中压成 0；此时回落静态前缀估算
            if read == 0 && self.thinking_enabled && credits.is_some() {
                read = refine(None);
            }
            (input_tokens.saturating_sub(read), 0, read)
        } else {
            let sim = self.prompt_cache_usage.scale_to(input_tokens);
            (
                sim.input_tokens,
                sim.cache_creation_input_tokens,
                sim.cache_read_input_tokens,
            )
        }
    }

    /// 生成 message_start 事件
    pub fn create_message_start_event(&self) -> serde_json::Value {
        // 与末尾 message_delta 共用派生逻辑，避免 cache_* 口径不一致
        let input = cap_input_tokens(self.input_tokens, self.input_tokens, &self.model);
        let (non_cached, cache_creation, cache_read) =
            self.derive_report_cache_usage(input, None, 0);
        json!({
            "type": "message_start",
            "message": {
                "id": self.message_id,
                "type": "message",
                "role": "assistant",
                "content": [],
                "model": self.model,
                "stop_reason": null,
                "stop_sequence": null,
                "usage": {
                    "input_tokens": self.client_scale.apply(non_cached),
                    "output_tokens": 1,
                    "cache_creation_input_tokens": self.client_scale.apply(cache_creation),
                    "cache_read_input_tokens": self.client_scale.apply(cache_read)
                }
            }
        })
    }

    /// 生成初始事件序列 (message_start + 文本块 start)
    ///
    /// 当 thinking 启用时，不在初始化时创建文本块，而是等到实际收到内容时再创建。
    /// 这样可以确保 thinking 块（索引 0）在文本块（索引 1）之前。
    pub fn generate_initial_events(&mut self) -> Vec<SseEvent> {
        let mut events = Vec::new();

        // message_start
        let msg_start = self.create_message_start_event();
        if let Some(event) = self.state_manager.handle_message_start(msg_start) {
            events.push(event);
        }

        // 如果启用了 thinking，不在这里创建文本块
        // thinking 块和文本块会在 process_content_with_thinking 中按正确顺序创建
        if self.thinking_enabled {
            return events;
        }

        // 创建初始文本块（仅在未启用 thinking 时）
        let text_block_index = self.state_manager.next_block_index();
        self.text_block_index = Some(text_block_index);
        let text_block_events = self.state_manager.handle_content_block_start(
            text_block_index,
            "text",
            json!({
                "type": "content_block_start",
                "index": text_block_index,
                "content_block": {
                    "type": "text",
                    "text": ""
                }
            }),
        );
        events.extend(text_block_events);

        events
    }

    /// 处理 Kiro 事件并转换为 Anthropic SSE 事件
    pub fn process_kiro_event(&mut self, event: &Event) -> Vec<SseEvent> {
        if let Some(reason) = event.failure_message() {
            tracing::error!(%reason, "上游报告 EventStream 错误");
            self.fail_request(&reason);
            return vec![SseEvent::new(
                "error",
                json!({
                    "type": "error",
                    "error": {
                        "type": "api_error",
                        "message": "Upstream reported an error before the response finished. Please retry."
                    }
                }),
            )];
        }
        let events = self.process_kiro_event_raw(event);
        self.render_outbound(events)
    }

    fn process_kiro_event_raw(&mut self, event: &Event) -> Vec<SseEvent> {
        match event {
            Event::AssistantResponse(resp) => self.process_assistant_response(&resp.content),
            Event::ReasoningContent(reasoning) => self.process_native_reasoning(reasoning),
            Event::ToolUse(tool_use) => self.process_tool_use(tool_use),
            Event::ContextUsage(context_usage) => {
                // contextUsage 本地化：仅保留事件接收用于 stop_reason 兜底判定，
                // 不再用 percentage × window 反算 input_tokens。
                // final_input_tokens 来源改为：metering.inputTokens 真值 → 本地 count_all_tokens。
                self.context_usage_percentage = Some(context_usage.context_usage_percentage);
                if context_usage.context_usage_percentage >= 100.0 {
                    self.state_manager
                        .set_stop_reason("model_context_window_exceeded");
                }
                tracing::debug!(
                    "[deprecated] contextUsageEvent: {:.2}% (仅记录, 不参与 input_tokens 反算)",
                    context_usage.context_usage_percentage,
                );
                Vec::new()
            }
            Event::Metering(metering) => {
                let prev_round = self.round_metering_usage;
                // 同一轮次内重复收到 meteringEvent 以最新值覆盖（不重复累加），
                // 整轮展示口径 = 已结算前序轮次总和 + 本轮最新值
                self.round_metering_usage = Some(metering.usage);
                self.metering_usage = Some(self.settled_metering_total + metering.usage);
                self.metering_cache_read_tokens = metering.cache_read_input_tokens;
                self.metering_cache_creation_tokens = metering.cache_creation_input_tokens;
                if let Some(prev_val) = prev_round {
                    tracing::warn!(
                        "[metering] 同一请求收到第2次 meteringEvent: new={} {} prev={} model={}",
                        metering.usage,
                        metering.unit_plural,
                        prev_val,
                        self.model
                    );
                } else {
                    tracing::info!(
                        "[metering] meteringEvent: usage={} {} model={} cache_read={:?} cache_creation={:?}",
                        metering.usage,
                        metering.unit_plural,
                        self.model,
                        metering.cache_read_input_tokens,
                        metering.cache_creation_input_tokens
                    );
                }
                Vec::new()
            }

            // 输出触达长度上限：不是失败，按 max_tokens 正常收尾（failure_message 已放行）
            event if event.is_length_limit() => {
                self.state_manager.set_stop_reason("max_tokens");
                Vec::new()
            }
            Event::CodeReference(code_ref) => {
                for r in &code_ref.references {
                    tracing::debug!(
                        "[code_reference] license={} repo={} url={}",
                        r.license_name,
                        r.repository,
                        r.url
                    );
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// 处理助手响应事件
    pub(crate) fn process_assistant_response(&mut self, content: &str) -> Vec<SseEvent> {
        if content.is_empty() {
            return Vec::new();
        }

        // 响应前缀防护：剔除模型偶发回声用户 `<system-reminder>` 块的情况（见模块
        // 文档 `echo_guard`）。放在最前面统一处理：命中时整段剥离后再继续走正常
        // 流程（含 thinking 标签解析），不命中/已决出结果后永久透传，不影响吞吐。
        let content = self.echo_guard.filter(content);
        self.process_filtered_content(&content)
    }

    fn process_filtered_content(&mut self, content: &str) -> Vec<SseEvent> {
        if content.is_empty() {
            return Vec::new();
        }

        // 缓冲全文而非逐段编码 —— BPE 统一留到 output_tokens() 收尾做一次：
        // 跨 chunk 的 BPE 合并（如标签 `<th` + `inking>`）无法拆开分段累加
        self.output_full_text.push_str(content);

        let mut events = self.finish_native_thinking();
        // 如果启用了thinking，需要处理thinking块
        if self.thinking_enabled && !self.native_thinking_seen {
            events.extend(self.process_content_with_thinking(content));
            return events;
        }

        // 非 thinking 模式同样复用统一的 text_delta 发送逻辑，
        // 以便在 tool_use 自动关闭文本块后能够自愈重建新的文本块，避免“吞字”。
        events.extend(self.create_text_delta_events(content));
        events
    }

    /// 处理包含thinking块的内容
    fn process_content_with_thinking(&mut self, content: &str) -> Vec<SseEvent> {
        let mut events = Vec::new();

        // 将内容添加到缓冲区进行处理
        self.thinking_buffer.push_str(content);

        loop {
            if !self.in_thinking_block && !self.thinking_extracted {
                // 查找 <thinking> 开始标签（跳过被反引号包裹的）
                if let Some(start_pos) = find_real_thinking_start_tag(&self.thinking_buffer) {
                    // 发送 <thinking> 之前的内容作为 text_delta
                    // 注意：如果前面只是空白字符（如 adaptive 模式返回的 \n\n），则跳过，
                    // 避免在 thinking 块之前产生无意义的 text 块导致客户端解析失败
                    let before_thinking = self.thinking_buffer[..start_pos].to_string();
                    if !before_thinking.is_empty() && !before_thinking.trim().is_empty() {
                        events.extend(self.create_text_delta_events(&before_thinking));
                    }

                    // 进入 thinking 块
                    self.in_thinking_block = true;
                    self.strip_thinking_leading_newline = true;
                    self.thinking_buffer =
                        self.thinking_buffer[start_pos + "<thinking>".len()..].to_string();

                    // 创建 thinking 块的 content_block_start 事件
                    let thinking_index = self.state_manager.next_block_index();
                    self.thinking_block_index = Some(thinking_index);
                    let start_events = self.state_manager.handle_content_block_start(
                        thinking_index,
                        "thinking",
                        json!({
                            "type": "content_block_start",
                            "index": thinking_index,
                            "content_block": {
                                "type": "thinking",
                                "thinking": ""
                            }
                        }),
                    );
                    events.extend(start_events);
                } else {
                    // 没有找到 <thinking>，保留末尾可能是部分标签 + 1 字节前导引号保护，
                    // 防止被引用假标签的前导反引号先被切走导致下一个 chunk 误判为真标签
                    let target_len = self
                        .thinking_buffer
                        .len()
                        .saturating_sub("<thinking>".len() + 1);
                    let safe_len = tag_buffer_boundary(&self.thinking_buffer, target_len);
                    if safe_len > 0 {
                        let is_blank = self.thinking_buffer[..safe_len].trim().is_empty();
                        if !is_blank {
                            let safe_content = self.thinking_buffer[..safe_len].to_string();
                            events.extend(self.create_text_delta_events(&safe_content));
                            self.thinking_buffer.drain(..safe_len);
                        }
                    }
                    break;
                }
            } else if self.in_thinking_block {
                // 剥离 <thinking> 标签后紧跟的换行符（可能跨 chunk）
                if self.strip_thinking_leading_newline {
                    if self.thinking_buffer.starts_with('\n') {
                        self.thinking_buffer.drain(..1);
                        self.strip_thinking_leading_newline = false;
                    } else if !self.thinking_buffer.is_empty() {
                        // buffer 非空但不以 \n 开头，不再需要剥离
                        self.strip_thinking_leading_newline = false;
                    }
                    // buffer 为空时保留标志，等待下一个 chunk
                }

                // 在 thinking 块内，查找 </thinking> 结束标签（跳过被反引号包裹的）
                if let Some((end_pos, sep_len)) = find_real_thinking_end_tag(&self.thinking_buffer)
                {
                    // 提取 thinking 内容
                    let thinking_content = self.thinking_buffer[..end_pos].to_string();
                    if !thinking_content.is_empty()
                        && let Some(thinking_index) = self.thinking_block_index
                    {
                        events.push(
                            self.create_thinking_delta_event(thinking_index, &thinking_content),
                        );
                    }

                    // 结束 thinking 块
                    self.in_thinking_block = false;
                    self.thinking_extracted = true;

                    // 发送空的 thinking_delta 事件，然后发送 content_block_stop 事件
                    if let Some(thinking_index) = self.thinking_block_index {
                        // 先发送空的 thinking_delta
                        events.push(self.create_thinking_delta_event(thinking_index, ""));
                        // 注入 signature_delta（必须在 content_block_stop 之前）
                        events.extend(self.take_signature_events());
                        // 再发送 content_block_stop
                        if let Some(stop_event) =
                            self.state_manager.handle_content_block_stop(thinking_index)
                        {
                            events.push(stop_event);
                        }
                    }

                    // 剥离 `</thinking>\n\n` 或 `</thinking>\r\n\r\n`
                    let after_tag = end_pos + "</thinking>".len();
                    self.thinking_buffer.drain(..after_tag + sep_len);
                } else {
                    // 保留末尾可能是不完整的 `</thinking>\r\n\r\n` + 1 字节前导引号保护，
                    // 原地 drain 复用缓冲区容量
                    let target_len = self
                        .thinking_buffer
                        .len()
                        .saturating_sub("</thinking>\r\n\r\n".len() + 1);
                    let safe_len = tag_buffer_boundary(&self.thinking_buffer, target_len);
                    if safe_len > 0 {
                        let safe_content = self.thinking_buffer[..safe_len].to_string();
                        if !safe_content.is_empty()
                            && let Some(thinking_index) = self.thinking_block_index
                        {
                            events.push(
                                self.create_thinking_delta_event(thinking_index, &safe_content),
                            );
                        }
                        self.thinking_buffer.drain(..safe_len);
                    }
                    break;
                }
            } else {
                // thinking 已提取完成，剩余内容作为 text_delta
                if !self.thinking_buffer.is_empty() {
                    let remaining = self.thinking_buffer.clone();
                    self.thinking_buffer.clear();
                    events.extend(self.create_text_delta_events(&remaining));
                }
                break;
            }
        }

        events
    }

    /// 创建 text_delta 事件
    ///
    /// 如果文本块尚未创建，会先创建文本块。
    /// 当发生 tool_use 时，状态机会自动关闭当前文本块；后续文本会自动创建新的文本块继续输出。
    ///
    /// 返回值包含可能的 content_block_start 事件和 content_block_delta 事件。
    fn create_text_delta_events(&mut self, text: &str) -> Vec<SseEvent> {
        let mut events = Vec::new();

        // 如果当前 text_block_index 指向的块已经被关闭（例如 tool_use 开始时自动 stop），
        // 则丢弃该索引并创建新的文本块继续输出，避免 delta 被状态机拒绝导致“吞字”。
        if let Some(idx) = self.text_block_index
            && !self.state_manager.is_block_open_of_type(idx, "text")
        {
            self.text_block_index = None;
        }

        // 获取或创建文本块索引
        let text_index = if let Some(idx) = self.text_block_index {
            idx
        } else {
            // 文本块尚未创建，需要先创建
            let idx = self.state_manager.next_block_index();
            self.text_block_index = Some(idx);

            // 发送 content_block_start 事件
            let start_events = self.state_manager.handle_content_block_start(
                idx,
                "text",
                json!({
                    "type": "content_block_start",
                    "index": idx,
                    "content_block": {
                        "type": "text",
                        "text": ""
                    }
                }),
            );
            events.extend(start_events);
            idx
        };

        // 发送 content_block_delta 事件
        if let Some(delta_event) = self.state_manager.handle_content_block_delta(
            text_index,
            json!({
                "type": "content_block_delta",
                "index": text_index,
                "delta": {
                    "type": "text_delta",
                    "text": text
                }
            }),
        ) {
            // 只统计真正发出的文本 —— 被状态机拒绝的 delta 客户端收不到，不应计入上报
            self.visible_full_text.push_str(text);
            events.push(delta_event);
        }

        events
    }

    /// credits 汇总行：登记本请求的 credits，并在对话真正结束（end_turn）时把累计值
    /// 作为最后一行文本追加到回复末尾。
    ///
    /// - 每个带 metering 的请求都计入 turn / session 累计，包括以 tool_use 结束的中间请求；
    ///   只有 end_turn 且已有可见正文时才输出汇总行
    /// - 子代理请求（主对话 turn 进行中的陌生请求链）只记账，不输出汇总行，也不结束主对话的 turn
    /// - 汇总行不计入 `visible_full_text`：它不是模型输出，不能进入 output_tokens 上报与计费口径
    fn credits_footer_events(&mut self) -> Vec<SseEvent> {
        let (Some(footer), Some(conv)) = (self.credits_footer, self.conversation_id.as_deref())
        else {
            return Vec::new();
        };
        let end_turn = self.state_manager.get_stop_reason() == "end_turn";
        // turn 的生命周期与记账解耦：上游没返回 meteringEvent 的 end_turn 也要关闭 turn，
        // 否则 turn_open 残留，之后换链的请求（/compact 等）会被误判为子代理（finish_turn 幂等）
        if end_turn && !self.credits_is_sub {
            crate::anthropic::stream::finish_turn(conv);
        }
        let Some(credits) = self.metering_usage else {
            return Vec::new();
        };
        // 与 message_ended 同口径：桥接兜底路径可能再次收尾，只记账一次
        if self.credits_recorded {
            return Vec::new();
        }
        self.credits_recorded = true;
        let snapshot = crate::anthropic::stream::record_credits(conv, credits);
        if self.credits_is_sub || !end_turn || self.visible_full_text.is_empty() {
            return Vec::new();
        }
        let text = crate::anthropic::stream::render_footer(
            &snapshot,
            footer.style,
            &self.visible_full_text,
        );
        let visible_len = self.visible_full_text.len();
        let events = self.create_text_delta_events(&text);
        self.visible_full_text.truncate(visible_len);
        events
    }

    /// 客户端可见 thinking 文案入缓存（落库 thinking_token_count 统计口径）；
    /// 空串跳过（content_block_stop 前的收尾空事件不计数）。
    /// 流式两条发射路径（标签解析 / native reasoning）统一经此收敛，防第三发射点遗漏。
    pub(super) fn accumulate_thinking(&mut self, text: &str) {
        if !text.is_empty() {
            self.thinking_full_text.push_str(text);
        }
    }

    /// 创建 thinking_delta 事件
    ///
    /// 非空内容同时写入 thinking 全文缓存（落库为 thinking_token_count 的统计口径：
    /// 客户端实际收到的 thinking 文案 BPE 真值，与 visible_full_text 同语义）；空串事件（
    /// content_block_stop 前的收尾）不计数。
    fn create_thinking_delta_event(&mut self, index: i32, thinking: &str) -> SseEvent {
        self.accumulate_thinking(thinking);
        SseEvent::new(
            "content_block_delta",
            json!({
                "type": "content_block_delta",
                "index": index,
                "delta": {
                    "type": "thinking_delta",
                    "thinking": thinking
                }
            }),
        )
    }

    fn flush_echo_tail(&mut self) -> Vec<SseEvent> {
        let tail = self.echo_guard.flush();
        self.process_filtered_content(&tail)
    }

    pub(crate) fn flush_echo_before_eof(&mut self) -> Vec<SseEvent> {
        let events = self.flush_echo_tail();
        self.render_outbound(events)
    }

    pub(crate) fn finish_text_before_tool(&mut self) -> Vec<SseEvent> {
        let mut events = self.flush_echo_tail();
        events.extend(self.finish_native_thinking());

        // tool_use 必须发生在 thinking 结束之后。
        // 但当 `</thinking>` 后面没有 `\n\n`（例如紧跟 tool_use 或流结束）时，
        // thinking 结束标签会滞留在 thinking_buffer，导致后续 flush 时把 `</thinking>` 当作内容输出。
        // 这里在开始 tool_use block 前做一次“边界场景”的结束标签识别与过滤。
        if self.thinking_enabled
            && self.in_thinking_block
            && let Some(end_pos) = find_real_thinking_end_tag_at_buffer_end(&self.thinking_buffer)
        {
            let thinking_content = self.thinking_buffer[..end_pos].to_string();
            if !thinking_content.is_empty()
                && let Some(thinking_index) = self.thinking_block_index
            {
                events.push(self.create_thinking_delta_event(thinking_index, &thinking_content));
            }

            // 结束 thinking 块
            self.in_thinking_block = false;
            self.thinking_extracted = true;

            if let Some(thinking_index) = self.thinking_block_index {
                // 先发送空的 thinking_delta
                events.push(self.create_thinking_delta_event(thinking_index, ""));
                // 注入 signature_delta（必须在 content_block_stop 之前）
                events.extend(self.take_signature_events());
                // 再发送 content_block_stop
                if let Some(stop_event) =
                    self.state_manager.handle_content_block_stop(thinking_index)
                {
                    events.push(stop_event);
                }
            }

            // 把结束标签后的内容当作普通文本（通常为空或空白）
            let after_pos = end_pos + "</thinking>".len();
            let remaining = self.thinking_buffer[after_pos..].trim_start().to_string();
            self.thinking_buffer.clear();
            if !remaining.is_empty() {
                events.extend(self.create_text_delta_events(&remaining));
            }
        }

        // thinking 模式下，process_content_with_thinking 可能会为了探测 `<thinking>` 而暂存一小段尾部文本。
        // 如果此时直接开始 tool_use，状态机会自动关闭 text block，导致这段"待输出文本"看起来被 tool_use 吞掉。
        // 约束：只在尚未进入 thinking block、且 thinking 尚未被提取时，将缓冲区当作普通文本 flush。
        if self.thinking_enabled
            && !self.in_thinking_block
            && !self.thinking_extracted
            && !self.thinking_buffer.is_empty()
        {
            let buffered = std::mem::take(&mut self.thinking_buffer);
            events.extend(self.create_text_delta_events(&buffered));
        }

        events
    }

    /// 处理工具使用事件
    pub(crate) fn process_tool_use(
        &mut self,
        tool_use: &crate::kiro::model::events::ToolUseEvent,
    ) -> Vec<SseEvent> {
        let mut events = self.finish_text_before_tool();
        // 获取或分配块索引
        let block_index = if let Some(&idx) = self.tool_block_indices.get(&tool_use.tool_use_id) {
            idx
        } else {
            let idx = self.state_manager.next_block_index();
            self.tool_block_indices
                .insert(tool_use.tool_use_id.clone(), idx);
            idx
        };

        // 发送 content_block_start
        let start_events = self.state_manager.handle_content_block_start(
            block_index,
            "tool_use",
            json!({
                "type": "content_block_start",
                "index": block_index,
                "content_block": {
                    "type": "tool_use",
                    "id": tool_use.tool_use_id,
                    "name": crate::anthropic::converter::restore_tool_name(&tool_use.name),
                    "input": {}
                }
            }),
        );
        events.extend(start_events);

        // 发送参数增量 (ToolUseEvent.input 是 String 类型)
        if !tool_use.input.is_empty() {
            // 计费口径与 text 分支一致（`process_assistant_response` 也是无条件累加）：
            // 上游已生成这段内容即已计费，代理侧状态机是否转发不改变上游成本。
            self.output_full_text.push_str(&tool_use.input);

            if let Some(delta_event) = self.state_manager.handle_content_block_delta(
                block_index,
                json!({
                    "type": "content_block_delta",
                    "index": block_index,
                    "delta": {
                        "type": "input_json_delta",
                        "partial_json": tool_use.input
                    }
                }),
            ) {
                // 上报口径只统计真正发出的内容 —— 被状态机拒绝的 delta 客户端收不到
                // （如同一 tool_use_id 在 stop 之后又收到迟到帧）。
                self.visible_full_text.push_str(&tool_use.input);
                events.push(delta_event);
            }
        }

        // 工具块已关闭：迟到帧不参与参数校验，否则残缺分片会误判整条流
        if !self
            .state_manager
            .is_block_open_of_type(block_index, "tool_use")
        {
            return events;
        }

        self.tool_input_buffers
            .entry(tool_use.tool_use_id.clone())
            .or_default()
            .push_str(&tool_use.input);
        if tool_use.stop {
            let input = self
                .tool_input_buffers
                .remove(&tool_use.tool_use_id)
                .unwrap_or_default();
            if !input.is_empty() && serde_json::from_str::<serde::de::IgnoredAny>(&input).is_err() {
                self.invalid_tool_input = true;
                let message = "Upstream returned invalid tool input. Please retry.";
                self.fail_request(message);
                events.push(SseEvent::new(
                    "error",
                    json!({
                        "type": "error", "error": {"type": "api_error", "message": message}
                    }),
                ));
                return events;
            }
        }

        // 如果是完整的工具调用（stop=true），发送 content_block_stop
        if tool_use.stop
            && let Some(stop_event) = self.state_manager.handle_content_block_stop(block_index)
        {
            events.push(stop_event);
        }

        events
    }

    pub(crate) fn unfinished_tool_error(&mut self, unfinished_search: bool) -> Option<SseEvent> {
        if !unfinished_search && !self.state_manager.has_open_tool_use() {
            return None;
        }
        let message = "Upstream stream ended before the tool call finished. Please retry.";
        self.fail_request(message);
        Some(SseEvent::new(
            "error",
            json!({
                "type": "error", "error": {"type": "overloaded_error", "message": message}
            }),
        ))
    }

    /// 生成最终事件序列
    pub fn generate_final_events(&mut self) -> Vec<SseEvent> {
        let events = self.generate_final_events_raw();
        self.render_outbound(events)
    }

    fn generate_final_events_raw(&mut self) -> Vec<SseEvent> {
        let mut events = self.flush_echo_tail();
        if let Some(error) = self.unfinished_tool_error(false) {
            events.push(error);
            return events;
        }
        events.extend(self.finish_native_thinking());

        // Flush thinking_buffer 中的剩余内容
        if self.thinking_enabled && !self.thinking_buffer.is_empty() {
            if self.in_thinking_block {
                // 末尾可能残留 `</thinking>`（例如紧跟 tool_use 或流结束），需要在 flush 时过滤掉结束标签。
                if let Some(end_pos) =
                    find_real_thinking_end_tag_at_buffer_end(&self.thinking_buffer)
                {
                    let thinking_content = self.thinking_buffer[..end_pos].to_string();
                    if !thinking_content.is_empty()
                        && let Some(thinking_index) = self.thinking_block_index
                    {
                        events.push(
                            self.create_thinking_delta_event(thinking_index, &thinking_content),
                        );
                    }

                    // 关闭 thinking 块：先发送空的 thinking_delta，再发送 content_block_stop
                    if let Some(thinking_index) = self.thinking_block_index {
                        events.push(self.create_thinking_delta_event(thinking_index, ""));
                        // 注入 signature_delta（必须在 content_block_stop 之前）
                        events.extend(self.take_signature_events());
                        if let Some(stop_event) =
                            self.state_manager.handle_content_block_stop(thinking_index)
                        {
                            events.push(stop_event);
                        }
                    }

                    // 把结束标签后的内容当作普通文本（通常为空或空白）
                    let after_pos = end_pos + "</thinking>".len();
                    let remaining = self.thinking_buffer[after_pos..].trim_start().to_string();
                    self.thinking_buffer.clear();
                    self.in_thinking_block = false;
                    self.thinking_extracted = true;
                    if !remaining.is_empty() {
                        events.extend(self.create_text_delta_events(&remaining));
                    }
                } else {
                    // 如果还在 thinking 块内，发送剩余内容作为 thinking_delta
                    // （mem::take 解借用冲突：参数与 &mut self 同源；该分支块末
                    // self.thinking_buffer.clear() 无条件清空，take 后无需还回）
                    if let Some(thinking_index) = self.thinking_block_index {
                        let buffer = std::mem::take(&mut self.thinking_buffer);
                        events.push(self.create_thinking_delta_event(thinking_index, &buffer));
                    }
                    // 关闭 thinking 块：先发送空的 thinking_delta，再发送 content_block_stop
                    if let Some(thinking_index) = self.thinking_block_index {
                        // 先发送空的 thinking_delta
                        events.push(self.create_thinking_delta_event(thinking_index, ""));
                        // 注入 signature_delta（必须在 content_block_stop 之前）
                        events.extend(self.take_signature_events());
                        // 再发送 content_block_stop
                        if let Some(stop_event) =
                            self.state_manager.handle_content_block_stop(thinking_index)
                        {
                            events.push(stop_event);
                        }
                    }
                }
            } else {
                // 否则发送剩余内容作为 text_delta
                let buffer_content = self.thinking_buffer.clone();
                events.extend(self.create_text_delta_events(&buffer_content));
            }
            self.thinking_buffer.clear();
        }

        // 如果整个流中只产生了 thinking 块，没有 text 也没有 tool_use，
        // 则设置 stop_reason 为 max_tokens（表示模型耗尽了 token 预算在思考上），
        // 并补发一套完整的 text 事件（内容为一个空格），确保 content 数组中有 text 块
        if self.thinking_enabled
            && (self.thinking_block_index.is_some() || self.native_thinking_seen)
            && !self.state_manager.has_non_thinking_blocks()
        {
            self.state_manager.set_stop_reason("max_tokens");
            events.extend(self.create_text_delta_events(" "));
        }

        events.extend(self.credits_footer_events());

        // contextUsage 本地化：input_tokens 来源改为 metering 真值 → 本地估算（self.input_tokens）
        // self.context_input_tokens 已弃用（始终为 None），保留诊断字段
        let raw_final_input_tokens = self.input_tokens;
        let final_input_tokens =
            cap_input_tokens(raw_final_input_tokens, self.input_tokens, &self.model);

        tracing::info!(
            "[input_tokens] 本地化: estimated={} final={}",
            self.input_tokens,
            final_input_tokens
        );

        // 计费口径（含 thinking），派生一次复用
        let billed_output_tokens = self.output_tokens();
        // 对客户端上报：默认「可见输出」（已排除 thinking）；outputTokensIncludeThinking
        // 开启时与官方口径一致，上报含 thinking 的计费值
        let reported_output_tokens = if crate::anthropic::stream::output_tokens_include_thinking() {
            billed_output_tokens
        } else {
            self.visible_output_tokens()
        };

        // message_delta 与 message_start 共用静态口径；UsageTracker 落库采用 creditsUsed 校准值
        let (report_input, cache_creation, cache_read) =
            self.derive_report_cache_usage(final_input_tokens, None, billed_output_tokens);
        let (_, _, tracked_read) = self.derive_report_cache_usage(
            final_input_tokens,
            self.metering_usage,
            billed_output_tokens,
        );
        let (report_cache_creation, report_cache_read) = (Some(cache_creation), Some(cache_read));
        let tracked_cache_read = Some(tracked_read);

        // cache-miss 诊断：credits 反推实际生效（metering 真值未透传、无断点账本、
        // 非桥接续流）且命中率低于阈值时输出，量化本次结算并登记会话注册表
        crate::cache::cache_miss_diag::maybe_log(
            self.conversation_id.as_deref().unwrap_or(""),
            &self.model,
            self.prefix_estimated_tokens.unwrap_or(0),
            final_input_tokens,
            billed_output_tokens,
            self.metering_usage,
            // 与 derive_report_cache_usage 同口径：read+creation 双 Some 才算完整
            // metering 真值（任一缺失则反推实际生效，诊断不应被关闭）
            (self.metering_cache_read_tokens.is_none()
                || self.metering_cache_creation_tokens.is_none())
                && self.cache_accounting.is_none()
                && self.prefix_estimated_tokens.is_some()
                && !self.has_continuation,
            self.credential_id.unwrap_or(0),
            self.request_started_at.unwrap_or_else(Instant::now),
        );

        // 记录用量（内部记录使用真实值）
        if let (Some(tracker), Some(key_id)) = (&self.usage_tracker, self.api_key_id) {
            let credits_per_ktok = self.metering_usage.map(|c| {
                if final_input_tokens > 0 {
                    c / (final_input_tokens as f64) * 1000.0
                } else {
                    0.0
                }
            });
            let effective_rate = self.metering_usage.map(|c| {
                let denom = final_input_tokens as f64 + 5.0 * billed_output_tokens as f64;
                if denom > 0.0 { c / denom * 1000.0 } else { 0.0 }
            });
            tracing::info!(
                "[usage] 入库: model={} input={} output={} metering_credits={:?} credits_per_ktok={:?} effective_rate={:?} cache_read={:?} cache_creation={:?} api_key={} credential={:?}",
                self.model,
                final_input_tokens,
                billed_output_tokens,
                self.metering_usage,
                credits_per_ktok,
                effective_rate,
                tracked_cache_read,
                report_cache_creation,
                key_id,
                self.credential_id
            );
            // 计时口径：first_token_ms = 起点 → 首个客户端可见 SSE 产出（空输出帧
            // 与 keepalive 不计）；duration_ms = 起点 → 落库前。
            // 起点未注入（None）时二者均不计（等价旧数据）
            let (first_token_ms, duration_ms) = match self.request_started_at {
                Some(started) => (
                    self.first_token_at
                        .map(|t| (t - started).as_millis() as u64),
                    Some((Instant::now() - started).as_millis() as u64),
                ),
                None => (None, None),
            };
            // 无 thinking 时落 None，与「None = 未产生思考」语义统一（非流式同口径）
            let thinking_tokens = self.thinking_token_count();
            tracker.record(
                key_id,
                self.model.clone(),
                final_input_tokens,
                billed_output_tokens,
                crate::model::usage::RecordOptions {
                    credential_id: self.credential_id,
                    codex_account_label: None,
                    codex: None,
                    client_ip: self.client_ip.clone(),
                    credits_used: self.metering_usage,
                    cache_read_input_tokens: tracked_cache_read,
                    cache_creation_input_tokens: report_cache_creation,
                    effort: self.effort.clone(),
                    first_token_ms,
                    duration_ms,
                    thinking_token_count: (thinking_tokens > 0).then_some(thinking_tokens),
                    is_stream: Some(true),
                    user_agent: self.user_agent.clone(),
                    protocol: self.protocol.map(|p| p.as_str().to_string()),
                },
            );
        }
        // 已按完成落库：解除守卫，之后连接断开不再记为取消
        if let Some(guard) = self.request_guard.as_mut() {
            guard.settle();
        }
        // 结算本轮尚未提交的真实 credits 消耗（幂等，Drop 不会重复提交）
        self.flush_current_round_credits();
        // 断点记账：响应已完整产出，提交本请求的缓存写入；5m/1h 按断点 ttl 拆分。
        // 未开启时 cache_creation 全部归到 5m（与非流式 metering Layer 1 一致）
        // 本地写入的提交与上报口径解耦：即便本次用 metering 真值上报也要提交，
        // 否则后续请求回落到本地模拟时（如换到不返回缓存字段的端点）读不到这次的前缀
        if let Some(acc) = &self.cache_accounting {
            acc.commit();
        }
        let (report_creation_5m, report_creation_1h) = match &self.cache_accounting {
            Some(acc)
                if self.metering_cache_read_tokens.is_none()
                    || self.metering_cache_creation_tokens.is_none() =>
            {
                let u = acc.usage_for(final_input_tokens);
                (
                    Some(u.cache_creation_5m_input_tokens),
                    Some(u.cache_creation_1h_input_tokens),
                )
            }
            _ => (report_cache_creation, Some(0)),
        };

        events.extend(self.state_manager.generate_final_events(
            report_input,
            reported_output_tokens,
            report_cache_creation,
            report_cache_read,
            self.context_usage_percentage,
            report_creation_5m,
            report_creation_1h,
            self.metering_usage,
            self.client_scale,
        ));

        events
    }
}

impl Drop for StreamContext {
    fn drop(&mut self) {
        // 无论正常结束、上游错误、超时还是客户端中途断开，只要已解码到 meteringEvent，
        // 均在此兜底结算（与 finish_stream / 桥接续流前 flush 共用 take() 保证恰好一次）
        self.flush_current_round_credits();
    }
}
