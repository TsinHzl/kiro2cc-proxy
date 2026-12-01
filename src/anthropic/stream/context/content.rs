//! 助手正文处理：thinking 标签检测、text/thinking 增量事件生成与 credits 汇总尾注（自 mod.rs 拆出，纯代码搬移）。

use serde_json::json;

use super::StreamContext;
use crate::anthropic::stream::state::SseEvent;
use crate::anthropic::stream::thinking::{
    find_char_boundary, find_real_thinking_end_tag, find_real_thinking_start_tag,
};

impl StreamContext {
    /// 处理助手响应事件
    pub(crate) fn process_assistant_response(&mut self, content: &str) -> Vec<SseEvent> {
        if content.is_empty() {
            return Vec::new();
        }

        // 响应前缀防护：剔除模型偶发回声用户 `<system-reminder>` 块的情况（见模块
        // 文档 `echo_guard`）。放在最前面统一处理：命中时整段剥离后再继续走正常
        // 流程（含 thinking 标签解析），不命中/已决出结果后永久透传，不影响吞吐。
        let content = self.echo_guard.filter(content);
        let content = content.as_str();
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
    pub(super) fn process_content_with_thinking(&mut self, content: &str) -> Vec<SseEvent> {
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
                    // 没有找到 <thinking>，检查是否可能是部分标签
                    // 保留可能是部分标签的内容
                    let target_len = self
                        .thinking_buffer
                        .len()
                        .saturating_sub("<thinking>".len());
                    let safe_len = find_char_boundary(&self.thinking_buffer, target_len);
                    if safe_len > 0 {
                        let safe_content = self.thinking_buffer[..safe_len].to_string();
                        // 如果 thinking 尚未提取，且安全内容只是空白字符，
                        // 则不发送为 text_delta，继续保留在缓冲区等待更多内容。
                        // 这避免了 4.6 模型中 <thinking> 标签跨事件分割时，
                        // 前导空白（如 "\n\n"）被错误地创建为 text 块，
                        // 导致 text 块先于 thinking 块出现的问题。
                        if !safe_content.is_empty() && !safe_content.trim().is_empty() {
                            events.extend(self.create_text_delta_events(&safe_content));
                            self.thinking_buffer = self.thinking_buffer[safe_len..].to_string();
                        }
                    }
                    break;
                }
            } else if self.in_thinking_block {
                // 剥离 <thinking> 标签后紧跟的换行符（可能跨 chunk）
                if self.strip_thinking_leading_newline {
                    if self.thinking_buffer.starts_with('\n') {
                        self.thinking_buffer = self.thinking_buffer[1..].to_string();
                        self.strip_thinking_leading_newline = false;
                    } else if !self.thinking_buffer.is_empty() {
                        // buffer 非空但不以 \n 开头，不再需要剥离
                        self.strip_thinking_leading_newline = false;
                    }
                    // buffer 为空时保留标志，等待下一个 chunk
                }

                // 在 thinking 块内，查找 </thinking> 结束标签（跳过被反引号包裹的）
                if let Some(end_pos) = find_real_thinking_end_tag(&self.thinking_buffer) {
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

                    // 剥离 `</thinking>\n\n`（find_real_thinking_end_tag 已确认 \n\n 存在）
                    self.thinking_buffer =
                        self.thinking_buffer[end_pos + "</thinking>\n\n".len()..].to_string();
                } else {
                    // 没有找到结束标签，发送当前缓冲区内容作为 thinking_delta。
                    // 保留末尾可能是部分 `</thinking>\n\n` 的内容：
                    // find_real_thinking_end_tag 要求标签后有 `\n\n` 才返回 Some，
                    // 因此保留区必须覆盖 `</thinking>\n\n` 的完整长度（13 字节），
                    // 否则当 `</thinking>` 已在 buffer 但 `\n\n` 尚未到达时，
                    // 标签的前几个字符会被错误地作为 thinking_delta 发出。
                    let target_len = self
                        .thinking_buffer
                        .len()
                        .saturating_sub("</thinking>\n\n".len());
                    let safe_len = find_char_boundary(&self.thinking_buffer, target_len);
                    if safe_len > 0 {
                        let safe_content = self.thinking_buffer[..safe_len].to_string();
                        if !safe_content.is_empty()
                            && let Some(thinking_index) = self.thinking_block_index
                        {
                            events.push(
                                self.create_thinking_delta_event(thinking_index, &safe_content),
                            );
                        }
                        self.thinking_buffer = self.thinking_buffer[safe_len..].to_string();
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
    pub(super) fn create_text_delta_events(&mut self, text: &str) -> Vec<SseEvent> {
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
    pub(super) fn credits_footer_events(&mut self) -> Vec<SseEvent> {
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
    pub(super) fn create_thinking_delta_event(&mut self, index: i32, thinking: &str) -> SseEvent {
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
}
