//! 流结束收尾：flush 残留 thinking、补齐 stop 事件与 usage 入库（自 mod.rs 拆出，纯代码搬移）。

use std::time::Instant;

use super::StreamContext;
use crate::anthropic::stream::calib::cap_input_tokens;
use crate::anthropic::stream::state::SseEvent;
use crate::anthropic::stream::thinking::find_real_thinking_end_tag_at_buffer_end;

impl StreamContext {
    /// 生成最终事件序列
    pub fn generate_final_events(&mut self) -> Vec<SseEvent> {
        let events = self.generate_final_events_raw();
        self.render_outbound(events)
    }

    pub(super) fn generate_final_events_raw(&mut self) -> Vec<SseEvent> {
        let mut events = self.finish_native_thinking();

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

        // 不再用本地估算 ≥ 1M 改写 stop_reason（Issue #59）：估算值有误差且已被 clamp 到 1M，
        // 上游完整返回的响应不应被改写成"超窗"，否则 Claude Code 会把已完成的回复当成被截断而
        // 反复续写 / 压缩。真正超窗时上游会拒绝请求（见 handlers/error.rs 的
        // CONTENT_LENGTH_EXCEEDS_THRESHOLD 分支），Kiro contextUsage 100% 的上游信号仍保留。
        if raw_final_input_tokens >= 1_000_000 {
            tracing::warn!(
                estimated = raw_final_input_tokens,
                "本地估算 input_tokens 已达 1M，但上游正常完成，保持原 stop_reason"
            );
        }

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
                },
            );
        }
        // 已按完成落库：解除守卫，之后连接断开不再记为取消
        if let Some(guard) = self.request_guard.as_mut() {
            guard.settle();
        }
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
            &self.model,
        ));

        events
    }
}
