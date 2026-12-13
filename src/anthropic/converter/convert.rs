// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! convert_request 主入口与触发类型判定

use uuid::Uuid;

use crate::anthropic::types::{Message, MessagesRequest, SystemMessage};
use crate::kiro::model::requests::conversation::{
    ConversationState, CurrentMessage, UserInputMessage, UserInputMessageContext,
};

use super::fields::build_additional_model_request_fields;
use super::history::{
    BuiltHistory, EMPTY_USER_CONTENT_PLACEHOLDER, InlineAnchor, SysBlock, build_history,
    wrap_system_reminder,
};
use super::message::{process_message_content, process_message_content_with_tool_filter};
use super::model::map_model;
use super::prompt::{append_output_format_instruction, append_recent_knowledge_hints};
use super::result::{ConversionError, ConversionResult};
use super::session::{
    derive_agent_continuation_id, derive_fallback_conversation_id, extract_session_id,
    is_compact_request,
};
use super::tools::{
    convert_tools, has_content_writing_tool, remove_orphaned_tool_uses, validate_tool_pairing,
    write_chunking_max_lines, write_chunking_system_note,
};
use super::websearch::{
    collect_history_tool_names, create_placeholder_tool, create_web_search_bridge_tool,
    split_web_search_tool,
};

fn inline_text(block: &serde_json::Value, index: usize) -> Result<Option<&str>, ConversionError> {
    let invalid = ConversionError::InvalidSystemContent { index };
    match block.get("type").and_then(|v| v.as_str()) {
        Some("tool_addition" | "tool_removal") => Ok(None),
        Some("text") => block
            .get("text")
            .and_then(|v| v.as_str())
            .map(Some)
            .ok_or(invalid),
        _ => Err(invalid),
    }
}

pub(crate) fn replace_system(
    system: &mut Option<Vec<SystemMessage>>,
    messages: &mut Vec<Message>,
    preset: &str,
) -> Result<(), ConversionError> {
    for (index, msg) in messages.iter().enumerate() {
        match msg.role.as_str() {
            "user" | "assistant" => continue,
            "system" => {}
            _ => return Err(ConversionError::UnsupportedRole { index }),
        }
        match &msg.content {
            serde_json::Value::String(_) => (),
            serde_json::Value::Array(blocks) => {
                for block in blocks {
                    inline_text(block, index)?;
                }
            }
            _ => return Err(ConversionError::InvalidSystemContent { index }),
        }
    }
    messages.retain(|m| m.role != "system");
    *system = Some(vec![SystemMessage {
        text: preset.into(),
    }]);
    Ok(())
}

/// 将 Anthropic 请求转换为 Kiro 请求
pub fn convert_request(req: &MessagesRequest) -> Result<ConversionResult, ConversionError> {
    convert_request_with_chunking(req, write_chunking_max_lines())
}

/// 同 [`convert_request`]，但显式指定分块写入行数上限（0 = 不追加约束）。
/// 测试用它避免读写全局设置。
pub(super) fn convert_request_with_chunking(
    req: &MessagesRequest,
    chunk_max_lines: u32,
) -> Result<ConversionResult, ConversionError> {
    convert_effective(req, chunk_max_lines, false)
}

pub(crate) fn convert_effective(
    req: &MessagesRequest,
    chunk_max_lines: u32,
    fixed_system: bool,
) -> Result<ConversionResult, ConversionError> {
    // 1. 映射模型
    let model_id = map_model(&req.model)
        .ok_or_else(|| ConversionError::UnsupportedModel(req.model.clone()))?;

    // 2. 检查消息列表
    if req.messages.is_empty() {
        return Err(ConversionError::EmptyMessages);
    }

    // 2.5. 内联 system 按原顺序追加到系统区，先校验全部角色，避免 prefill 掩盖无效输入。
    // 只借用原文；会话 ID、诊断仍使用原始 req，不复制图片或工具结果。
    // 会话中途（已有 user/assistant 消息之后）的内联 system 记下它当时的位置，
    // 循环结束后据此解析锚点（需要看到后面的消息，见 `resolve_inline_anchor`）。
    let mut system: Option<Vec<SysBlock>> = req.system.as_ref().map(|blocks| {
        blocks
            .iter()
            .map(|block| SysBlock::plain(block.text.as_str()))
            .collect::<Vec<_>>()
    });
    let mut messages = Vec::with_capacity(req.messages.len());
    // (块在 system 中的下标, 它出现时已收集的消息数)
    let mut mid_session_blocks: Vec<(usize, usize)> = Vec::new();
    for (index, message) in req.messages.iter().enumerate() {
        match message.role.as_str() {
            "user" | "assistant" => messages.push(message),
            "system" => {
                let seen = messages.len();
                match &message.content {
                    serde_json::Value::String(text) => {
                        push_inline_system(&mut system, &mut mid_session_blocks, seen, text)
                    }
                    serde_json::Value::Array(blocks) => {
                        for block in blocks {
                            if let Some(text) = inline_text(block, index)? {
                                push_inline_system(
                                    &mut system,
                                    &mut mid_session_blocks,
                                    seen,
                                    text,
                                );
                            } else {
                                tracing::info!(index, block_type = ?block["type"], "跳过内联 system 中的工具变更事件");
                            }
                        }
                    }
                    _ => return Err(ConversionError::InvalidSystemContent { index }),
                }
            }
            _ => return Err(ConversionError::UnsupportedRole { index }),
        }
    }
    if let Some(blocks) = system.as_mut() {
        let roles: Vec<&str> = messages.iter().map(|m| m.role.as_str()).collect();
        for (block_index, seen) in mid_session_blocks {
            blocks[block_index].anchor = resolve_inline_anchor(&roles, seen);
        }
    }
    // Kiro 不支持末尾 assistant prefill；system 已归并，不能再按“非 user”裁剪。
    let message_count = messages.len();
    while messages
        .last()
        .is_some_and(|message| message.role == "assistant")
    {
        messages.pop();
    }
    if messages.is_empty() {
        return Err(ConversionError::MissingUserMessage);
    }
    if message_count != messages.len() {
        tracing::info!(
            discarded_messages = message_count - messages.len(),
            "丢弃末尾 assistant prefill"
        );
    }

    // 3. 生成会话 ID 和代理 ID
    // 优先级：
    //   1. metadata.user_id 中的 session UUID（Claude Code 标准格式 / 纯 UUID 直通）
    //   2. system + 工具名 + 首条消息的 SHA-256 派生（含裸请求，全部走首条消息 seed）
    //   3. 完全随机 UUID（仅防御路径：messages 为空时 fallback 不可用，实际不可达）
    let (conversation_id, id_source) = req
        .metadata
        .as_ref()
        .and_then(|m| m.user_id.as_ref())
        .and_then(|user_id| extract_session_id(user_id))
        .map(|id| (id, "metadata"))
        .or_else(|| derive_fallback_conversation_id(req).map(|id| (id, "fallback")))
        .unwrap_or_else(|| (Uuid::new_v4().to_string(), "random"));
    // agentContinuationId 基于 conversationId 派生，保持同一会话内稳定
    // 这样 Kiro 后端能识别连续请求，对历史消息做跨请求 prompt caching
    let agent_continuation_id = derive_agent_continuation_id(&conversation_id);
    tracing::info!(
        "[session] conversationId={} agentContinuationId={} source={} (同一会话的连续请求这两个值应保持不变)",
        conversation_id,
        agent_continuation_id,
        id_source
    );

    // 4. 确定触发类型
    let chat_trigger_type = determine_chat_trigger_type(req);

    // 5. 处理最后一条消息作为 current_message（经过 prefill 预处理，末尾必为 user）
    let last_message = messages.last().unwrap();
    let (text_content, images, tool_results) = process_message_content(&last_message.content)?;
    let text_content = append_recent_knowledge_hints(text_content);
    let text_content = append_output_format_instruction(text_content, &req.output_config);

    // 6. 转换工具定义
    // web_search server tool 不发给 Kiro（Kiro 不识别该格式），由 handlers 层桥接到
    // Kiro MCP 执行；未命中时 split_web_search_tool 返回 None，与直接转换逐字节一致。
    // 借用实现：未命中路径直接引用 req.tools，避免每个请求深拷贝全部工具定义
    let split_owned;
    let (web_search_max_uses, split_tools) = match split_web_search_tool(req) {
        Some((max_uses, ordinary)) => {
            split_owned = Some(ordinary);
            (Some(max_uses), &split_owned)
        }
        None => (None, &req.tools),
    };
    let mut tools = convert_tools(split_tools);

    // 6b. web_search server tool 命中时注入桥接工具定义（普通 tool spec 格式）
    // 剔除 server tool 后若不在 context.tools 中补一份 Kiro 可识别的普通定义，
    // 模型不知道自己具备搜索能力，不会发起 web_search toolUse，桥接永不触发
    // （表现为模型回复"我没有 websearch 工具可用"）。
    // collect_history_tool_names 会跳过历史中的 web_search toolUse，因此该
    // 定义不会被占位符逻辑重复生成。
    // 有效 max_uses（未声明默认 5）为 0 时桥接层不会截获任何轮次，注入反而
    // 会让 toolUse 按普通 tool_use 透传给客户端，故跳过注入。
    if web_search_max_uses.is_some_and(|max_uses| max_uses.unwrap_or(5) > 0) {
        tools.push(create_web_search_bridge_tool());
    }

    // 6c. 带 Write / Edit / MultiEdit 工具的请求在系统提示末尾追加分块写入约束（issue #46：上游对静默约 240s 的
    // 大块工具参数生成会 Reset）。放在会话 ID 派生之后，不改变既有会话/缓存标识的计算输入。
    // 延迟初始化：仅在需要追加时才格式化文案；声明在分支外，保证借用不短于 `system`
    let chunking_note;
    if chunk_max_lines > 0 && has_content_writing_tool(&tools) {
        chunking_note = write_chunking_system_note(chunk_max_lines);
        system
            .get_or_insert_with(Vec::new)
            .push(SysBlock::plain(chunking_note.as_str()));
    }

    // 7. 构建历史消息（需要先构建，以便收集历史中使用的工具）
    let BuiltHistory {
        mut history,
        dynamic_content: dynamic_system,
        current_attach,
        prefix_cached,
    } = build_history(
        req,
        &messages,
        system.as_deref(),
        &model_id,
        &conversation_id,
        fixed_system,
    )?;
    // 会话中途内联 system 通知就地挂回当前消息前后（issue #59），再叠加放不下去的动态块。
    let text_content = match &current_attach {
        Some(attach) => attach.render(text_content),
        None => text_content,
    };
    // 被分流出 history[0] 的动态块放到当前消息文本**开头**（请求无动态块时为空，
    // 不改动 text_content）。放开头而非末尾：当前消息末尾通常是 skill / 用户指令正文，
    // 末尾追加 "deferred tools / MCP 连接中" 之类通知会抢走模型对本轮指令的注意力；
    // 当前消息本身不进缓存前缀，放哪里都不影响缓存命中。
    // 必须遮蔽 text_content（第 12 步 current_message 由它构建），
    // 不能改写 messages 末条——末条消息不进 history，改写等于丢弃。
    let text_content = if dynamic_system.is_empty() {
        text_content
    } else if text_content.is_empty() {
        wrap_system_reminder(&dynamic_system)
    } else {
        format!(
            "{}\n\n{text_content}",
            wrap_system_reminder(&dynamic_system)
        )
    };

    // 8. 验证并过滤 tool_use/tool_result 配对
    // 移除孤立的 tool_result（没有对应的 tool_use）
    // 同时返回孤立的 tool_use_id 集合，用于后续清理
    let (validated_tool_results, orphaned_tool_use_ids) =
        validate_tool_pairing(&history, &tool_results);

    // 图片与其所属 tool_result 一起接受或丢弃。仅在配对校验过滤了结果时
    // 重建 images；从集合中移除已接受的 ID，也能排除当前消息内的重复结果。
    // 重建时 tool_result 文本也要取重建后的版本：其中的图片序号依赖前面保留了哪些图片。
    let (images, validated_tool_results) = if validated_tool_results.len() != tool_results.len() {
        let mut accepted_ids: std::collections::HashSet<_> = validated_tool_results
            .iter()
            .map(|result| result.tool_use_id.as_str())
            .collect();
        let (_, images, rebuilt_results) =
            process_message_content_with_tool_filter(&last_message.content, 0, |id| {
                accepted_ids.remove(id)
            })?;
        (images, rebuilt_results)
    } else {
        (images, validated_tool_results)
    };

    // 9. 从历史中移除孤立的 tool_use（Kiro API 要求 tool_use 必须有对应的 tool_result）
    remove_orphaned_tool_uses(&mut history, &orphaned_tool_use_ids);

    // 10. 收集历史中使用的工具名称，为缺失的工具生成占位符定义
    // Kiro API 要求：历史消息中引用的工具必须在 tools 列表中有定义
    // 注意：Kiro 匹配工具名称时忽略大小写，所以这里也需要忽略大小写比较
    let history_tool_names = collect_history_tool_names(&history);
    let mut existing_tool_names: std::collections::HashSet<_> = tools
        .iter()
        .map(|t| t.tool_specification.name.to_lowercase())
        .collect();

    for tool_name in history_tool_names {
        if existing_tool_names.insert(tool_name.to_lowercase()) {
            tools.push(create_placeholder_tool(&tool_name));
        }
    }

    // 10b. 前缀漂移诊断：此时 tools 与 history 已是最终发往上游的内容，
    // 与同会话上一次请求比较，history[1..] / tools 变化会在这里留下 INFO 日志
    super::prefix_diag::observe(&conversation_id, &tools, &history);

    // 11b. 构建 UserInputMessageContext —— tools 完整定义直接写入 context.tools（与 Kiro 官方 CLI 一致）
    let mut context = UserInputMessageContext::new();
    if !tools.is_empty() {
        context.tools = tools;
    }
    if !validated_tool_results.is_empty() {
        context = context.with_tool_results(validated_tool_results);
    }

    // 12. 构建当前消息
    // 保留文本内容，即使有工具结果也不丢弃用户文本
    // 空 content 兜底：Kiro 后端不接受空字符串。
    // 注意：此前用 "Continue" 会让模型把 tool_result-only 的 user 消息误判为
    // "用户让我继续" → 仅简短回 "已完成" 不复述工具结果（如 LS 输出）。
    // 改用中性提示词，明确告知"上方为工具结果"，让模型基于结果回复用户。
    let content = if text_content.is_empty() {
        EMPTY_USER_CONTENT_PLACEHOLDER.to_string()
    } else {
        text_content
    };

    let mut user_input = UserInputMessage::new(content, &model_id)
        .with_context(context)
        .with_origin("AI_EDITOR");

    if !images.is_empty() {
        user_input = user_input.with_images(images);
    }

    let current_message = CurrentMessage::new(user_input);

    // 13. 构建 ConversationState
    let agent_task_type = determine_agent_task_type(req);
    tracing::debug!("[session] agentTaskType={}", agent_task_type);

    let conversation_state = ConversationState::new(conversation_id)
        .with_agent_continuation_id(agent_continuation_id)
        .with_agent_task_type(agent_task_type)
        .with_chat_trigger_type(chat_trigger_type)
        .with_current_message(current_message)
        .with_history(history);

    let additional_model_request_fields = build_additional_model_request_fields(req, &model_id);
    let is_compact = is_compact_request(&req.messages);
    if is_compact {
        tracing::info!(
            "[COMPACT] 检测到 /compact 压缩请求，将使用压缩超时（见 provider::COMPACT_TIMEOUT_SECS）"
        );
    }

    Ok(ConversionResult {
        conversation_state,
        additional_model_request_fields,
        is_compact_request: is_compact,
        web_search_max_uses,
        thinking_adaptive_requested: req
            .thinking
            .as_ref()
            .map(|t| t.thinking_type == "adaptive")
            .unwrap_or(false),
        prefix_cached,
    })
}

/// 追加一个内联 system 文本块。
///
/// 惰性创建系统区：只有真正贡献文本时才从 None 变为 Some，否则仅含被跳过
/// 事件的消息会造出空的 Some，让 build_history 误判为「有 system 但为空」而漏注 thinking 前缀。
/// `seen > 0`（前面已有 user/assistant 消息）的块记入 `mid_session`，后面再解析锚点。
fn push_inline_system<'a>(
    system: &mut Option<Vec<SysBlock<'a>>>,
    mid_session: &mut Vec<(usize, usize)>,
    seen: usize,
    text: &'a str,
) {
    let blocks = system.get_or_insert_with(Vec::new);
    if seen > 0 {
        mid_session.push((blocks.len(), seen));
    }
    blocks.push(SysBlock::plain(text));
}

/// 解析会话中途内联 system 消息的锚点：它出现时前面已有 `seen` 条 user/assistant 消息。
///
/// 通知属于它出现的那个时刻，所以优先挂到紧随其后的 user 消息开头（工具结果前的通知
/// 与该 tool_result 同处一条消息）；后面不是 user 时挂到紧邻的前一条 user 消息末尾；
/// 都不满足（夹在两条 assistant 之间）再就近找后面、前面的 user 消息。
/// 会话开头（`seen == 0`）的内联 system 属于系统指令，不挂靠，由调用方保留在系统区。
pub(super) fn resolve_inline_anchor(roles: &[&str], seen: usize) -> Option<InlineAnchor> {
    if seen == 0 {
        return None;
    }
    let is_user = |i: &usize| roles.get(*i).is_some_and(|r| *r == "user");
    if is_user(&seen) {
        return Some(InlineAnchor {
            msg: seen,
            after: false,
        });
    }
    if is_user(&(seen - 1)) {
        return Some(InlineAnchor {
            msg: seen - 1,
            after: true,
        });
    }
    if let Some(msg) = (seen..roles.len()).find(is_user) {
        return Some(InlineAnchor { msg, after: false });
    }
    (0..seen)
        .rev()
        .find(is_user)
        .map(|msg| InlineAnchor { msg, after: true })
}

/// 确定聊天触发类型
/// "AUTO" 模式可能会导致 400 Bad Request 错误
pub(super) fn determine_chat_trigger_type(_req: &MessagesRequest) -> String {
    "MANUAL".to_string()
}

/// 确定代理任务类型
///
/// - 请求携带任意工具 → "spectask"：触发 Kiro 原生 toolUseEvent 响应
/// - 无工具 → "vibe"
pub(super) fn determine_agent_task_type(req: &MessagesRequest) -> &'static str {
    match &req.tools {
        Some(tools) if !tools.is_empty() => "spectask",
        _ => "vibe",
    }
}
