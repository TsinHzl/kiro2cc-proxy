//! thinking 标签处理：在 UTF-8 字符边界安全切分文本（find_char_boundary）、识别引号字符，支撑 thinking 标签的检测与重建。
/// 找到小于等于目标位置的最近有效UTF-8字符边界
///
/// UTF-8字符可能占用1-4个字节，直接按字节位置切片可能会切在多字节字符中间导致panic。
/// 这个函数从目标位置向前搜索，找到最近的有效字符边界。
pub(crate) fn find_char_boundary(s: &str, target: usize) -> usize {
    if target >= s.len() {
        return s.len();
    }
    if target == 0 {
        return 0;
    }
    // 从目标位置向前搜索有效的字符边界
    let mut pos = target;
    while pos > 0 && !s.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

/// 需要跳过的包裹字符
///
/// 仅当 thinking 标签被真正的引号/代码反引号/转义符包裹时，才认为是在引用标签而非真正的标签：
/// - 反引号 (`)：行内代码
/// - 双引号 (") / 单引号 (')：字符串
/// - 反斜杠 (\)：转义
///
/// （不把 `.?!()-_*#` 等正常正文标点纳入，防止思考以句号等结尾时误吞后续整篇正文）
pub(crate) const QUOTE_CHARS: &[u8] = b"`\"'\\";

/// 检查指定位置的字符是否是引用字符
pub(crate) fn is_quote_char(buffer: &str, pos: usize) -> bool {
    buffer
        .as_bytes()
        .get(pos)
        .map(|c| QUOTE_CHARS.contains(c))
        .unwrap_or(false)
}

/// 返回结束标签的位置及应消费的换行分隔符字节数。句末标点留给正文。
pub(crate) fn find_real_thinking_end_tag(buffer: &str) -> Option<(usize, usize)> {
    const TAG: &str = "</thinking>";
    for (pos, _) in buffer.match_indices(TAG) {
        let after = pos + TAG.len();
        if (pos > 0 && is_quote_char(buffer, pos - 1)) || is_quote_char(buffer, after) {
            continue;
        }
        let rest = &buffer[after..];
        if rest.starts_with("\r\n\r\n") {
            return Some((pos, 4));
        }
        if rest.starts_with("\n\n") {
            return Some((pos, 2));
        }
        if rest.starts_with(['.', '!', '?', '。', '！', '？']) {
            return Some((pos, 0));
        }
    }
    None
}

/// 开始标签两侧的成对包裹符。结束标签另有句末标点和换行规则。
fn closing_wrapper(open: u8) -> Option<u8> {
    match open {
        b'(' => Some(b')'),
        b'[' => Some(b']'),
        b'{' => Some(b'}'),
        b'*' | b'_' => Some(open),
        _ => None,
    }
}

/// 保留紧邻标签的包裹字符。否则续扫从 '<' 处开始时，会把同一字面量重新判为标签。
pub(crate) fn tag_buffer_boundary(buffer: &str, target: usize) -> usize {
    let cut = find_char_boundary(buffer, target);
    if cut > 0
        && buffer.as_bytes().get(cut) == Some(&b'<')
        && (is_quote_char(buffer, cut - 1) || closing_wrapper(buffer.as_bytes()[cut - 1]).is_some())
    {
        cut - 1
    } else {
        cut
    }
}

/// 查找缓冲区末尾的 thinking 结束标签（允许末尾只有空白字符）
///
/// 用于“边界事件”场景：例如 thinking 结束后立刻进入 tool_use，或流结束，
/// 此时 `</thinking>` 后面可能没有 `\n\n`，但结束标签依然应被识别并过滤。
///
/// 约束：只有当 `</thinking>` 之后全部都是空白字符时才认为是结束标签，
/// 以避免在 thinking 内容中提到 `</thinking>`（非结束标签）时误判。
pub(crate) fn find_real_thinking_end_tag_at_buffer_end(buffer: &str) -> Option<usize> {
    const TAG: &str = "</thinking>";
    let mut search_start = 0;

    while let Some(pos) = buffer[search_start..].find(TAG) {
        let absolute_pos = search_start + pos;

        // 检查前面是否有引用字符
        let has_quote_before = absolute_pos > 0 && is_quote_char(buffer, absolute_pos - 1);

        // 检查后面是否有引用字符
        let after_pos = absolute_pos + TAG.len();
        let has_quote_after = is_quote_char(buffer, after_pos);

        if has_quote_before || has_quote_after {
            search_start = absolute_pos + 1;
            continue;
        }

        // 只有当标签后面全部是空白字符时才认定为结束标签
        if buffer[after_pos..].trim().is_empty() {
            return Some(absolute_pos);
        }

        search_start = absolute_pos + 1;
    }

    None
}

/// 查找真正的 thinking 开始标签（不被引用字符包裹）
///
/// 与 `find_real_thinking_end_tag` 类似，跳过被引用字符包裹的开始标签。
pub(crate) fn find_real_thinking_start_tag(buffer: &str) -> Option<usize> {
    const TAG: &str = "<thinking>";
    let mut search_start = 0;

    while let Some(pos) = buffer[search_start..].find(TAG) {
        let absolute_pos = search_start + pos;

        // 检查前面是否有引用字符
        let has_quote_before = absolute_pos > 0 && is_quote_char(buffer, absolute_pos - 1);

        // 检查后面是否有引用字符
        let after_pos = absolute_pos + TAG.len();
        let has_quote_after = is_quote_char(buffer, after_pos);

        // 分片恰好在标签末尾结束时，保留左侧包裹符，等下一字节判定是否成对。
        let wrapped = absolute_pos
            .checked_sub(1)
            .and_then(|i| closing_wrapper(buffer.as_bytes()[i]))
            .is_some_and(|close| buffer.as_bytes().get(after_pos).is_none_or(|&b| b == close));
        if !has_quote_before && !has_quote_after && !wrapped {
            return Some(absolute_pos);
        }

        // 继续搜索下一个匹配
        search_start = absolute_pos + 1;
    }

    None
}

/// 从上游整段响应文本中分离 thinking 与可见内容（非流式路径专用）
///
/// Kiro 把推理内容内联在 `AssistantResponse.content` 的 `<thinking>...</thinking>`
/// 里，与请求是否流式无关（`converter::generate_thinking_prefix` 只看 `req.thinking`）。
/// 流式路径由 `process_content_with_thinking` 增量剥离；非流式路径此前直接把整段
/// content 当可见文本，导致 `<thinking>` 原文作为 `text` 块发给客户端、并混入
/// `output_tokens`。本函数复用同一组标签识别规则做一次性分离。
///
/// 返回 `(thinking, visible)`。未闭合的 `<thinking>` 视为其后全部属于 thinking。
pub(crate) fn split_thinking_and_visible(content: &str) -> (String, String) {
    let mut thinking = String::new();
    let mut visible = String::new();
    let mut rest = content;

    while let Some(start) = find_real_thinking_start_tag(rest) {
        visible.push_str(&rest[..start]);
        let body = &rest[start + "<thinking>".len()..];

        // 优先按 `</thinking>\n\n` 识别；末尾无 `\n\n` 时退化为"其后全空白"规则
        match find_real_thinking_end_tag(body).or_else(|| {
            find_real_thinking_end_tag_at_buffer_end(body)
                .map(|pos| (pos, body.len() - pos - "</thinking>".len()))
        }) {
            Some((end_pos, sep_len)) => {
                thinking.push_str(&body[..end_pos]);
                rest = &body[end_pos + "</thinking>".len() + sep_len..];
            }
            None => {
                thinking.push_str(body);
                return (thinking, visible);
            }
        }
    }

    visible.push_str(rest);
    (thinking, visible)
}
