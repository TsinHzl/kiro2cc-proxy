//! 思考块文本化改写器：把出站 SSE 中的 thinking 块事件逐行改写为 text 块事件（见父模块文档）。

use std::collections::{HashMap, HashSet};

use serde_json::json;

use super::{
    DIM_OFF, DIM_ON, QUOTE_ITALIC_CLOSE, QUOTE_ITALIC_OPEN, THOUGHT_HEADER, THOUGHT_TOKENS_PREFIX,
    THOUGHT_TOKENS_SUFFIX, ThinkingTextStyle, format_token_count,
};
use crate::anthropic::stream::state::SseEvent;
use crate::token::count_tokens;

/// 把 thinking 块事件改写为 text 块事件的有状态转换器
#[derive(Debug, Default)]
pub struct ThinkingTextRewriter {
    /// 渲染样式
    style: ThinkingTextStyle,
    /// 已被改写为 text 的块索引
    indices: HashSet<i32>,
    /// 已输出首行标记的块
    header_sent: HashSet<i32>,
    /// 各块当前是否位于行首（决定是否补 ANSI dim 起始转义，避免样式跨行）
    at_line_start: HashMap<i32, bool>,
    /// Plain 样式：各块行内待定的空白（仅当后面还有非空白字符才输出，避免 `*foo *` 无法闭合斜体）
    pending_ws: HashMap<i32, String>,
    /// 各思考块累计的思考正文原文（用于收尾统计 token 数；不含标记行与 ANSI 转义）
    thinking_text: HashMap<i32, String>,
    /// 思考块结束后是否在同一 index 上补发原生 thinking 块（见 [`Self::with_collapse`]）
    collapse: bool,
    /// 折叠开启时各思考块累计的 signature（仅 `collapse` 为真时才累积）
    signatures: HashMap<i32, String>,
}

impl ThinkingTextRewriter {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_style(style: ThinkingTextStyle) -> Self {
        Self {
            style,
            ..Self::default()
        }
    }

    /// 开启「结束后折叠」：思考块收尾时，在同一 index 上先补发原生 thinking 块
    /// （`content_block_start(thinking)` + `thinking_delta` 全文 + `signature_delta`），再放行原 stop。
    ///
    /// Claude Code 收到第二个 `content_block_start` 会清空流式文本预览，并把该 index 的块状态
    /// 原地替换为 thinking 块；`content_block_stop` 时只用最终的 thinking 块生成消息，
    /// 之前的 text 块从未落地。效果是：思考期间文本实时可见，结束后变成原生可折叠的 thinking
    /// 消息（默认折叠，Ctrl+O 展开），滚动区不再残留整段思考文本。
    ///
    /// 两种样式都生效：Plain 样式（Claude Desktop、`local-agent` 等入口）同样在收尾时覆写为
    /// 原生 thinking 块，由客户端自己的折叠控件展示。
    pub fn with_collapse(mut self, collapse: bool) -> Self {
        self.collapse = collapse;
        self
    }

    /// 样式起始 / 复位：Ansi 为 dim + italic 转义，Plain 为引用块 + 斜体的 Markdown 标记
    fn dim_on(&self) -> &'static str {
        match self.style {
            ThinkingTextStyle::Ansi => DIM_ON,
            ThinkingTextStyle::Plain => QUOTE_ITALIC_OPEN,
        }
    }

    fn dim_off(&self) -> &'static str {
        match self.style {
            ThinkingTextStyle::Ansi => DIM_OFF,
            ThinkingTextStyle::Plain => QUOTE_ITALIC_CLOSE,
        }
    }

    /// 标记行结尾：Plain 样式下补一个空引用行（`>`），使标记行与正文分成两段且仍在同一引用块内
    fn header_terminator(&self) -> &'static str {
        match self.style {
            ThinkingTextStyle::Ansi => "\n",
            ThinkingTextStyle::Plain => "\n>\n",
        }
    }

    /// 思考正文内的换行：Plain 样式下用 Markdown 硬换行（行尾两个空格），否则相邻行会被
    /// 渲染成同一段。仅影响正文展示，历史回传时整块思考正文都会被剥离。
    fn body_line_break(&self) -> &'static str {
        match self.style {
            ThinkingTextStyle::Ansi => "\n",
            ThinkingTextStyle::Plain => "  \n",
        }
    }

    /// 统计行前的分隔。Plain 样式下用空引用行（`>`）分段而不能用空行（空行会结束引用块）；
    /// 正文停在行中间时需先换行，已在行首（上一行已带换行）则不再多换一行。
    fn summary_leader(&self, mid_line: bool) -> &'static str {
        match (self.style, mid_line) {
            (ThinkingTextStyle::Ansi, _) => "\n",
            (ThinkingTextStyle::Plain, true) => "\n>\n",
            (ThinkingTextStyle::Plain, false) => ">\n",
        }
    }

    /// 统计行结尾：Plain 样式下空一行结束引用块，否则随后的答案会被并入引用块（lazy continuation）
    fn summary_trailer(&self) -> &'static str {
        match self.style {
            ThinkingTextStyle::Ansi => "\n",
            ThinkingTextStyle::Plain => "\n\n",
        }
    }

    /// 改写一批事件；非 thinking 块事件原样透传
    pub fn rewrite(&mut self, events: Vec<SseEvent>) -> Vec<SseEvent> {
        let mut out = Vec::with_capacity(events.len());
        for event in events {
            let index = event
                .data
                .get("index")
                .and_then(|v| v.as_i64())
                .map(|i| i as i32);
            match (event.event.as_str(), index) {
                ("content_block_start", Some(i))
                    if event.data["content_block"]["type"] == "thinking" =>
                {
                    self.indices.insert(i);
                    self.at_line_start.insert(i, true);
                    out.push(SseEvent::new(
                        "content_block_start",
                        json!({
                            "type": "content_block_start",
                            "index": i,
                            "content_block": {"type": "text", "text": ""}
                        }),
                    ));
                }
                ("content_block_delta", Some(i)) if self.indices.contains(&i) => {
                    match event.data["delta"]["type"].as_str() {
                        Some("thinking_delta") => {}
                        // signature_delta 对 text 块无意义，不转发；折叠开启时先累积，
                        // 收尾补发的原生 thinking 块需要它
                        Some("signature_delta") => {
                            if self.collapse
                                && let Some(sig) = event.data["delta"]["signature"].as_str()
                            {
                                self.signatures.entry(i).or_default().push_str(sig);
                            }
                            continue;
                        }
                        // 已是改写后的 text_delta 等：原样透传（幂等）
                        _ => {
                            out.push(event);
                            continue;
                        }
                    }
                    let text = event.data["delta"]["thinking"].as_str().unwrap_or("");
                    if text.is_empty() {
                        continue;
                    }
                    // 累计思考正文原文，供收尾统计 token（不含标记行与 ANSI 转义）
                    self.thinking_text.entry(i).or_default().push_str(text);
                    let mut rendered = String::new();
                    if self.header_sent.insert(i) {
                        // 首行：dim(💭 Thinking)，即 THOUGHT_HEADER + 换行
                        rendered.push_str(self.dim_on());
                        rendered.push_str(THOUGHT_HEADER);
                        rendered.push_str(self.dim_off());
                        rendered.push_str(self.header_terminator());
                    }
                    let (dim_on, dim_off, line_break) =
                        (self.dim_on(), self.dim_off(), self.body_line_break());
                    let plain_style = self.style == ThinkingTextStyle::Plain;
                    let at_start = self.at_line_start.entry(i).or_insert(true);
                    let pending_ws = self.pending_ws.entry(i).or_default();
                    for ch in text.chars() {
                        if plain_style {
                            // Plain：`> *内容*`。行首空白会让 `> * x` 变成列表项、行尾空白会让
                            // 结束的 `*` 无法闭合斜体，故丢弃行首空白、延迟行内空白到下一个
                            // 非空白字符前才输出；空行只输出空引用行 `>`（空斜体 `**` 会原样显示）
                            if ch == '\n' {
                                pending_ws.clear();
                                if *at_start {
                                    rendered.push_str(">\n");
                                } else {
                                    rendered.push_str(dim_off);
                                    rendered.push_str(line_break);
                                    *at_start = true;
                                }
                            } else if ch.is_whitespace() {
                                if !*at_start {
                                    pending_ws.push(ch);
                                }
                            } else {
                                if *at_start {
                                    rendered.push_str(dim_on);
                                    *at_start = false;
                                }
                                rendered.push_str(pending_ws);
                                pending_ws.clear();
                                // 转义 Markdown 强调符与转义符，避免思考文本里的 `*` 提前闭合斜体
                                if matches!(ch, '*' | '\\') {
                                    rendered.push('\\');
                                }
                                rendered.push(ch);
                            }
                            continue;
                        }
                        if *at_start {
                            rendered.push_str(dim_on);
                            *at_start = false;
                        }
                        if ch == '\n' {
                            // 换行前复位，样式不跨行
                            rendered.push_str(dim_off);
                            rendered.push_str(line_break);
                            *at_start = true;
                        } else {
                            rendered.push(ch);
                        }
                    }
                    out.push(SseEvent::new(
                        "content_block_delta",
                        json!({
                            "type": "content_block_delta",
                            "index": i,
                            "delta": {"type": "text_delta", "text": rendered}
                        }),
                    ));
                }
                ("content_block_stop", Some(i)) if self.indices.remove(&i) => {
                    // header_sent 的存在代表该块输出过标记行（即有实际思考文本）
                    let had_output = self.header_sent.remove(&i);
                    // 无论是否追加时长行都要取出并清理累计正文，避免空块残留占用内存
                    let thinking_text = self.thinking_text.remove(&i).unwrap_or_default();
                    let signature = self.signatures.remove(&i).unwrap_or_default();
                    self.pending_ws.remove(&i);
                    // 块在行中间结束时补一个复位（Ansi 的 DIM_OFF / Plain 的结束斜体 `*`），
                    // 避免样式泄漏到后续正文
                    let mid_line = self.at_line_start.remove(&i) == Some(false);
                    if mid_line {
                        out.push(SseEvent::new(
                            "content_block_delta",
                            json!({
                                "type": "content_block_delta",
                                "index": i,
                                "delta": {"type": "text_delta", "text": self.dim_off()}
                            }),
                        ));
                    }
                    // 收尾追加「💭 N tokens」统计行；空思考块（无任何输出）不追加。
                    // 前后各补 \n：思考正文可能不以换行结尾、答案文本块会与统计行直接拼接
                    // （客户端合并相邻 text 块），先换行确保统计行独立成行，尾换行让答案另起一行。
                    // 统计摘要（不含样式），折叠时也写进原生 thinking 块正文
                    let mut summary: Option<String> = None;
                    if had_output {
                        // token 数按思考正文原文统计（cl100k_base 原始值，不乘展示缩放系数）。
                        // 同步 BPE 编码在此处每思考块仅执行一次，且 cl100k_base_singleton 已全局
                        // 缓存词表；开销低于请求路径上的 cache/fingerprint.rs 逐段计数，无需异步化。
                        let line = format!(
                            "{}{}{}",
                            THOUGHT_TOKENS_PREFIX,
                            format_token_count(count_tokens(&thinking_text)),
                            THOUGHT_TOKENS_SUFFIX
                        );
                        out.push(SseEvent::new(
                            "content_block_delta",
                            json!({
                                "type": "content_block_delta",
                                "index": i,
                                "delta": {"type": "text_delta", "text": format!(
                                    "{}{}{}{}{}",
                                    self.summary_leader(mid_line),
                                    self.dim_on(),
                                    line,
                                    self.dim_off(),
                                    self.summary_trailer()
                                )}
                            }),
                        ));
                        summary = Some(line);
                    }
                    // 折叠：同 index 覆写为原生 thinking 块（必须在 stop 之前、文本预览全部发完之后）。
                    // 空思考块（had_output 为假）没有发过 text 事件，不补发，保持 start/stop 配对不变。
                    if self.collapse && had_output {
                        // CC 折叠态的标签是写死的「∴ Thinking (ctrl+o to expand)」，不显示块内容；
                        // token 数只能放进正文末尾，展开（Ctrl+O）后可见。
                        // 回传上游时原生 thinking 块整块丢弃，这行不会进入上游上下文。
                        let thinking_body = match &summary {
                            Some(line) => format!("{}\n\n*{line}*", thinking_text.trim_end()),
                            None => thinking_text,
                        };
                        out.push(SseEvent::new(
                            "content_block_start",
                            json!({
                                "type": "content_block_start",
                                "index": i,
                                "content_block": {"type": "thinking", "thinking": "", "signature": ""}
                            }),
                        ));
                        out.push(SseEvent::new(
                            "content_block_delta",
                            json!({
                                "type": "content_block_delta",
                                "index": i,
                                "delta": {"type": "thinking_delta", "thinking": thinking_body}
                            }),
                        ));
                        if !signature.is_empty() {
                            out.push(SseEvent::new(
                                "content_block_delta",
                                json!({
                                    "type": "content_block_delta",
                                    "index": i,
                                    "delta": {"type": "signature_delta", "signature": signature}
                                }),
                            ));
                        }
                    }
                    out.push(event);
                }
                _ => out.push(event),
            }
        }
        out
    }
}
