use super::*;
use crate::anthropic::stream::state::SseEvent;
use serde_json::json;

fn start(i: i32, ty: &str) -> SseEvent {
    SseEvent::new(
        "content_block_start",
        json!({"type":"content_block_start","index":i,"content_block":{"type":ty}}),
    )
}
fn delta(i: i32, kind: &str, field: &str, v: &str) -> SseEvent {
    SseEvent::new(
        "content_block_delta",
        json!({"type":"content_block_delta","index":i,"delta":{"type":kind,(field):v}}),
    )
}
fn stop(i: i32) -> SseEvent {
    SseEvent::new(
        "content_block_stop",
        json!({"type":"content_block_stop","index":i}),
    )
}

/// 去掉 dim 转义，便于断言可见文本
fn plain(s: &str) -> String {
    remove_ansi_style(s)
}

fn text_of(events: &[SseEvent]) -> String {
    events
        .iter()
        .filter_map(|e| e.data["delta"]["text"].as_str())
        .collect()
}

#[test]
fn thinking_block_becomes_quoted_text_block() {
    let mut r = ThinkingTextRewriter::new();
    let mut out = r.rewrite(vec![start(0, "thinking")]);
    out.extend(r.rewrite(vec![
        delta(0, "thinking_delta", "thinking", "first line\nsec"),
        delta(0, "thinking_delta", "thinking", "ond\n\nthird"),
        delta(0, "signature_delta", "signature", "SIG"),
        stop(0),
    ]));
    assert_eq!(out[0].data["content_block"]["type"], "text");
    // 统计行只含 token 数（不含耗时），数值随正文长度变化，故只断言形态
    let rendered = plain(&text_of(&out));
    assert!(
        rendered.starts_with("💭 Thinking\nfirst line\nsecond\n\nthird\n💭 "),
        "统计行前缀不符: {rendered}"
    );
    assert!(
        rendered.ends_with(" tokens\n"),
        "统计行后缀不符: {rendered}"
    );
    assert!(
        !rendered.contains("Thought for"),
        "不应再展示耗时: {rendered}"
    );
    assert!(
        out.iter()
            .all(|e| e.data["delta"]["type"] != "thinking_delta"
                && e.data["delta"]["type"] != "signature_delta"),
        "不得残留 thinking/signature delta"
    );
    assert_eq!(out.last().unwrap().event, "content_block_stop");
}

#[test]
fn non_thinking_blocks_pass_through_untouched() {
    let mut r = ThinkingTextRewriter::new();
    let input = vec![
        start(1, "text"),
        delta(1, "text_delta", "text", "hi"),
        stop(1),
        start(2, "tool_use"),
        delta(2, "input_json_delta", "partial_json", "{}"),
    ];
    let out = r.rewrite(input.clone());
    assert_eq!(out.len(), input.len());
    for (a, b) in out.iter().zip(input.iter()) {
        assert_eq!(a.data, b.data);
    }
}

#[test]
fn empty_thinking_emits_no_header() {
    let mut r = ThinkingTextRewriter::new();
    let out = r.rewrite(vec![
        start(0, "thinking"),
        delta(0, "thinking_delta", "thinking", ""),
        delta(0, "signature_delta", "signature", "SIG"),
        stop(0),
    ]);
    assert_eq!(out.len(), 2, "仅剩 start 与 stop");
    assert_eq!(text_of(&out), "");
}

/// 折叠开启时的完整事件序列：文本预览之后、stop 之前，同 index 覆写为原生 thinking 块
#[test]
fn collapse_overwrites_text_block_with_native_thinking_before_stop() {
    let mut r = ThinkingTextRewriter::with_style(ThinkingTextStyle::Ansi).with_collapse(true);
    let mut out = r.rewrite(vec![start(3, "thinking")]);
    out.extend(r.rewrite(vec![
        delta(3, "thinking_delta", "thinking", "first line\nsec"),
        delta(3, "thinking_delta", "thinking", "ond"),
        delta(3, "signature_delta", "signature", "SIG-"),
        delta(3, "signature_delta", "signature", "NATURE"),
        stop(3),
    ]));

    // 末尾四个事件：thinking start → thinking_delta(全文) → signature_delta(拼接) → stop
    let n = out.len();
    assert!(n >= 5);
    let tail = &out[n - 4..];
    assert_eq!(tail[0].event, "content_block_start");
    assert_eq!(tail[0].data["index"], 3);
    assert_eq!(
        tail[0].data["content_block"],
        json!({"type": "thinking", "thinking": "", "signature": ""})
    );
    assert_eq!(tail[1].data["delta"]["type"], "thinking_delta");
    // 正文末尾追加 token 摘要（展开后可见），原思考文本保持原样在前
    let body = tail[1].data["delta"]["thinking"].as_str().unwrap();
    assert!(body.starts_with("first line\nsecond\n\n*💭 "), "{body}");
    assert!(body.ends_with(" tokens*"), "{body}");
    assert_eq!(tail[2].data["delta"]["type"], "signature_delta");
    assert_eq!(tail[2].data["delta"]["signature"], "SIG-NATURE");
    assert_eq!(tail[3].event, "content_block_stop");
    assert!(tail.iter().all(|e| e.data["index"] == 3));

    // 之前是 text 块：恰好一个 text start 在最前，且 text 预览（含时长行）完整发出
    assert_eq!(out[0].data["content_block"]["type"], "text");
    let starts = out
        .iter()
        .filter(|e| e.event == "content_block_start")
        .count();
    assert_eq!(starts, 2, "text start + thinking start");
    let rendered = plain(&text_of(&out));
    assert!(rendered.starts_with("💭 Thinking\nfirst line\nsecond\n💭 "));
    // 覆写事件之前不得出现 thinking_delta/signature_delta（否则 CC 会在 text 块上报类型错误）
    let first_thinking = out
        .iter()
        .position(|e| {
            e.data["delta"]["type"] == "thinking_delta"
                || e.data["delta"]["type"] == "signature_delta"
        })
        .unwrap();
    let thinking_start = out
        .iter()
        .position(|e| e.data["content_block"]["type"] == "thinking")
        .unwrap();
    assert!(thinking_start < first_thinking);
}

/// 折叠不改变文本预览：开关前后文本事件逐字节一致
#[test]
fn collapse_does_not_change_text_preview() {
    let events = || {
        vec![
            start(0, "thinking"),
            delta(0, "thinking_delta", "thinking", "ab\n\ncd"),
            stop(0),
        ]
    };
    let text_events = |collapse: bool| {
        let mut r =
            ThinkingTextRewriter::with_style(ThinkingTextStyle::Ansi).with_collapse(collapse);
        let out = r.rewrite(events());
        out.iter()
            .filter(|e| e.data["delta"]["type"] == "text_delta")
            .map(|e| e.data["delta"]["text"].as_str().unwrap().to_string())
            // 时长行含 token 数但不含易变字段（耗时下限 1s），可直接比较
            .collect::<Vec<_>>()
    };
    assert_eq!(text_events(false), text_events(true));
}

/// 没有 signature 时不补发 signature_delta（CC 的 thinking 块 signature 初始即为空串）
#[test]
fn collapse_without_signature_emits_no_signature_delta() {
    let mut r = ThinkingTextRewriter::with_style(ThinkingTextStyle::Ansi).with_collapse(true);
    let mut out = r.rewrite(vec![start(0, "thinking")]);
    out.extend(r.rewrite(vec![
        delta(0, "thinking_delta", "thinking", "想法"),
        stop(0),
    ]));
    assert!(
        out.iter()
            .any(|e| e.data["delta"]["type"] == "thinking_delta")
    );
    assert!(
        out.iter()
            .all(|e| e.data["delta"]["type"] != "signature_delta")
    );
    assert_eq!(out.last().unwrap().event, "content_block_stop");
}

/// Plain 样式（Desktop / local-agent 等）同样折叠：stop 之前覆写为原生 thinking 块
#[test]
fn collapse_applies_to_plain_style() {
    let mut r = ThinkingTextRewriter::with_style(ThinkingTextStyle::Plain).with_collapse(true);
    let mut out = r.rewrite(vec![start(0, "thinking")]);
    out.extend(r.rewrite(vec![
        delta(0, "thinking_delta", "thinking", "想法"),
        delta(0, "signature_delta", "signature", "SIG"),
        stop(0),
    ]));
    let n = out.len();
    let tail = &out[n - 4..];
    assert_eq!(tail[0].data["content_block"]["type"], "thinking");
    assert_eq!(tail[1].data["delta"]["type"], "thinking_delta");
    let body = tail[1].data["delta"]["thinking"].as_str().unwrap();
    assert!(body.starts_with("想法\n\n*💭 "), "{body}");
    assert_eq!(tail[2].data["delta"]["signature"], "SIG");
    assert_eq!(tail[3].event, "content_block_stop");
}

/// 空思考块没有发过任何 text 事件，折叠不得补发 thinking 事件（保持 start/stop 配对）
#[test]
fn collapse_skips_empty_thinking_block() {
    let mut r = ThinkingTextRewriter::with_style(ThinkingTextStyle::Ansi).with_collapse(true);
    let out = r.rewrite(vec![
        start(0, "thinking"),
        delta(0, "thinking_delta", "thinking", ""),
        delta(0, "signature_delta", "signature", "SIG"),
        stop(0),
    ]);
    assert_eq!(out.len(), 2, "仅剩 text start 与 stop");
    assert_eq!(out[0].data["content_block"]["type"], "text");
}

/// 多个思考块各自独立覆写，signature 不串块
#[test]
fn collapse_keeps_signatures_per_block() {
    let mut r = ThinkingTextRewriter::with_style(ThinkingTextStyle::Ansi).with_collapse(true);
    let mut out = r.rewrite(vec![start(0, "thinking")]);
    out.extend(r.rewrite(vec![
        delta(0, "thinking_delta", "thinking", "一"),
        delta(0, "signature_delta", "signature", "S0"),
        stop(0),
        start(2, "thinking"),
        delta(2, "thinking_delta", "thinking", "二"),
        delta(2, "signature_delta", "signature", "S2"),
        stop(2),
    ]));
    let sig_of = |idx: i64| {
        out.iter()
            .find(|e| e.data["delta"]["type"] == "signature_delta" && e.data["index"] == idx)
            .map(|e| e.data["delta"]["signature"].as_str().unwrap().to_string())
    };
    assert_eq!(sig_of(0).as_deref(), Some("S0"));
    assert_eq!(sig_of(2).as_deref(), Some("S2"));
}

#[test]
fn strip_drops_whole_thinking_block_up_to_duration_line() {
    // 找到时长行：标记行 + 思考正文 + 时长行整块丢弃，上游上下文不含思考内容
    let with_duration = "💭 Thinking\na\n\nb\n💭 Thought for 12s\n";
    assert_eq!(strip_rendered_thinking(with_duration), "");
    // 带 token 统计后缀的新格式
    let with_tokens = "💭 Thinking\na\n\nb\n💭 Thought for 12s (1.23k tokens)\n";
    assert_eq!(strip_rendered_thinking(with_tokens), "");
    // M 档后缀同样可识别
    let with_mega = "💭 Thinking\na\n\n💭 Thought for 12s (1.23M tokens)\n";
    assert_eq!(strip_rendered_thinking(with_mega), "");
    // 带 token 后缀且与答案同行粘连（有 DIM_OFF）：只保留答案
    let with_tokens_merged = "💭 Thinking\na\n\n💭 Thought for 12s (999 tokens)\x1b[0manswer";
    assert_eq!(strip_rendered_thinking(with_tokens_merged), "answer");
    // 客户端把相邻 text 块合并的情形（时长行后换行再接答案）：去掉渲染器补的那个换行
    let merged = "💭 Thinking\na\n\nb\n💭 Thought for 12s\nanswer";
    assert_eq!(strip_rendered_thinking(merged), "answer");
    // ≥60s 的新格式「XmYs」同样可识别
    let with_minutes = "💭 Thinking\na\n\n💭 Thought for 1m15s\nanswer";
    assert_eq!(strip_rendered_thinking(with_minutes), "answer");
    // 旧格式时长行与答案同行粘连且带 DIM_OFF：只保留答案
    let legacy = "💭 Thinking\na\n\n💭 Thought for 12s\x1b[0manswer";
    assert_eq!(strip_rendered_thinking(legacy), "answer");
    // 思考块后答案自带多段内容：原样保留（仅去掉紧随时长行的一个换行）
    let multi = "💭 Thinking\na\n💭 Thought for 3s\n第一段\n\n第二段";
    assert_eq!(strip_rendered_thinking(multi), "第一段\n\n第二段");
}

#[test]
fn strip_drops_whole_thinking_block_up_to_tokens_line() {
    // 当前格式「💭 N tokens」：整块丢弃，三档计数都能识别
    for count in ["154", "1.23k", "1.23M"] {
        let text = format!("💭 Thinking\na\n\nb\n💭 {count} tokens\n");
        assert_eq!(strip_rendered_thinking(&text), "", "{count}");
    }
    // 与答案同行粘连（有 DIM_OFF）：只保留答案
    let merged = "💭 Thinking\na\n\n💭 999 tokens\x1b[0manswer";
    assert_eq!(strip_rendered_thinking(merged), "answer");
    // 客户端合并相邻 text 块：统计行后换行再接答案
    let nl = "💭 Thinking\na\n\n💭 12 tokens\nanswer";
    assert_eq!(strip_rendered_thinking(nl), "answer");
    // 无 DIM_OFF 且行尾有余文：不认定为统计行（首行标记正常剥除）
    let anchored = "💭 Thinking\n💭 5 tokens of context\n答案";
    assert_eq!(
        strip_rendered_thinking(anchored),
        "💭 5 tokens of context\n答案"
    );
    let lookalike = "💭 Thinking\n需 💭 5 tokens\n答案";
    assert_eq!(strip_rendered_thinking(lookalike), "需 💭 5 tokens\n答案");
    // Plain 样式（引用 + 斜体）
    let plain = "> *💭 Thinking*\n>\n> *思考*\n>\n> *💭 5 tokens*\n\n答案";
    assert_eq!(strip_rendered_thinking(plain), "答案");
}

#[test]
fn strip_falls_back_to_header_only_when_duration_line_missing() {
    // 无时长行（流被中断等）：无法判定思考正文范围，保守降级为只剥标记行、正文保留
    let rendered = "💭 Thinking\na\n\nb\n";
    assert_eq!(strip_rendered_thinking(rendered), "a\n\nb\n");
    // 行首即前缀但行尾锚定失败（无 DIM_OFF 且行尾有余文）：不认定为时长行
    let anchored = "💭 Thinking\n💭 Thought for 5s per step\n答案";
    assert_eq!(
        strip_rendered_thinking(anchored),
        "💭 Thought for 5s per step\n答案"
    );
    // 思考正文恰含相似句子但不带 DIM_OFF、未到行尾：不被误认（首行标记正常剥除）
    let lookalike = "💭 Thinking\n需 💭 Thought for 5s per step\n答案";
    assert_eq!(
        strip_rendered_thinking(lookalike),
        "需 💭 Thought for 5s per step\n答案"
    );
    // 普通文本（含普通引用）不受影响
    assert_eq!(strip_rendered_thinking("> quote\nx"), "> quote\nx");
    assert_eq!(strip_rendered_thinking("plain"), "plain");
}

#[test]
fn ansi_style_is_dim_italic_and_legacy_dim_only_is_still_stripped() {
    // 生成侧：dim + italic（SGR 2;3）
    assert_eq!(DIM_ON, "\x1b[2;3m");

    // 剥离侧：新格式与旧版本只变暗的格式（可能还留在客户端历史里）都要整块识别
    let render = |on: &str| {
        format!(
            "{on}{THOUGHT_HEADER}{DIM_OFF}\n{on}思考一{DIM_OFF}\n{on}思考二{DIM_OFF}\n\n\
                 {on}{THOUGHT_TOKENS_PREFIX}5{THOUGHT_TOKENS_SUFFIX}{DIM_OFF}\n答案"
        )
    };
    let new_fmt = render(DIM_ON);
    let old_fmt = render(LEGACY_DIM_ON);
    assert_eq!(strip_rendered_thinking(&new_fmt), "答案");
    assert_eq!(strip_rendered_thinking(&old_fmt), "答案");

    // 降级路径（流被中断、缺少时长行）：只剥标记行，两种格式都要认出标记行
    for on in [DIM_ON, LEGACY_DIM_ON] {
        let interrupted = format!("{on}{THOUGHT_HEADER}{DIM_OFF}\n{on}思考{DIM_OFF}\n");
        assert_eq!(
            strip_rendered_thinking(&interrupted),
            format!("{on}思考{DIM_OFF}\n"),
            "{on:?}"
        );
    }

    // 残留转义清理：新旧起始转义与复位都要去掉
    assert_eq!(
        strip_dim_markers("\x1b[2;3m推理一\x1b[0m\n\x1b[2m推理二\x1b[0m\n答案"),
        "推理一\n推理二\n答案"
    );
}

#[test]
fn strip_dim_markers_removes_real_escape_codes() {
    let t = "\x1b[2m推理一\x1b[0m\n\x1b[2m\x1b[0m\n\x1b[2m推理二\x1b[0m\n答案";
    assert_eq!(strip_dim_markers(t), "推理一\n\n推理二\n答案");
}

#[test]
fn strip_dim_markers_unwraps_model_imitated_literal_lines() {
    // 截图场景：模型写出的字面包裹行（无 ESC），含空行 `[2m[0m`
    let t = "[2m修改已成功完成。我需要：[0m\n[2m[0m\n[2m> 引用行[0m\n正常行";
    assert_eq!(
        strip_dim_markers(t),
        "修改已成功完成。我需要：\n\n> 引用行\n正常行"
    );
    // 真实 ESC 外层再套字面包裹（先剥 ESC，再剥整行包裹）
    assert_eq!(
        strip_dim_markers("\x1b[2m[2m内容一[0m\x1b[0m\n\x1b[2m[2m内容二[0m\x1b[0m"),
        "内容一\n内容二"
    );
}

#[test]
fn strip_dim_markers_unwraps_imitated_lines_outside_fence_only() {
    // 围栏外的多行污染被拆，围栏内同形态的行保留
    let t = "[2m推理一[0m\n[2m推理二[0m\n```\n[2mkeep[0m\n```\n[2m推理三[0m";
    assert_eq!(
        strip_dim_markers(t),
        "推理一\n推理二\n```\n[2mkeep[0m\n```\n推理三"
    );
    // 未闭合的围栏：其后内容视为代码，不拆
    let open = "[2ma[0m\n[2mb[0m\n```\n[2mc[0m\n[2md[0m";
    assert_eq!(strip_dim_markers(open), "a\nb\n```\n[2mc[0m\n[2md[0m");
}

#[test]
fn strip_dim_markers_leaves_unrelated_text_untouched() {
    for t in [
        "plain",
        "",
        "用 `[2m` 设置变暗，`[0m` 复位",
        "行内 [2m 不是整行包裹 [0m 之后还有字",
        "[2m只有开头没有结尾",
        "没有开头只有结尾[0m",
        // 孤立的一行整行包裹（低于门槛）：多半是示例，不动
        "示例输出：\n[2mhello[0m\n结束",
        // fenced 代码块内的整行包裹（即使有多行）：代码示例原样保留
        "```\n[2mhello[0m\n[2mworld[0m\n```",
        "~~~text\n[2ma[0m\n[2mb[0m\n~~~",
        // 缩进代码块行首不是 `[2m`
        "    [2mhello[0m\n    [2mworld[0m",
    ] {
        let out = strip_dim_markers(t);
        assert_eq!(out, t);
        assert!(matches!(out, std::borrow::Cow::Borrowed(_)), "{t}");
    }
}

#[test]
fn rendered_thinking_roundtrip_is_fully_dropped_from_history() {
    // 真实渲染产物（含 dim 转义、时长行、token 后缀）经历史剥离后不留任何思考内容
    let mut r = ThinkingTextRewriter::new();
    let mut out = r.rewrite(vec![start(0, "thinking")]);
    out.extend(r.rewrite(vec![
        delta(0, "thinking_delta", "thinking", "想一想\n\n再想想\n"),
        stop(0),
    ]));
    let raw = text_of(&out);
    assert!(raw.contains('\x1b'), "响应方向仍应带 dim 转义: {raw:?}");
    let stripped = strip_dim_markers(&strip_rendered_thinking(&raw)).into_owned();
    assert_eq!(stripped, "", "{stripped:?}");

    // 与答案 text 块被客户端合并拼接的形态同样只留答案
    let merged = format!("{raw}最终答案");
    let stripped = strip_dim_markers(&strip_rendered_thinking(&merged)).into_owned();
    assert_eq!(stripped, "最终答案");
}

#[test]
fn rendered_thinking_body_dropped_even_without_ansi() {
    // 客户端剥离全部 ANSI 后回传的形态（plain）也能整块识别
    let mut r = ThinkingTextRewriter::new();
    let mut out = r.rewrite(vec![start(0, "thinking")]);
    out.extend(r.rewrite(vec![
        delta(0, "thinking_delta", "thinking", "想一想\n\n再想想\n"),
        stop(0),
    ]));
    let rendered = plain(&text_of(&out));
    assert_eq!(strip_rendered_thinking(&rendered), "");
}

#[test]
fn stream_context_renders_native_reasoning_as_text_blocks() {
    use crate::anthropic::stream::StreamContext;
    use crate::kiro::model::events::{AssistantResponseEvent, Event, ReasoningContentEvent};

    let reasoning = |text: &str, sig: &str| {
        Event::ReasoningContent(
            serde_json::from_value::<ReasoningContentEvent>(
                json!({"text": text, "signature": sig}),
            )
            .unwrap(),
        )
    };
    let answer = Event::AssistantResponse(
        serde_json::from_value::<AssistantResponseEvent>(json!({"content": "最终答案"})).unwrap(),
    );

    for enabled in [false, true] {
        let mut ctx = StreamContext::new_with_thinking("claude-sonnet-4-6", 100, true)
            .with_thinking_as_text(enabled.then_some(ThinkingTextStyle::Ansi));
        let mut events = ctx.generate_initial_events();
        events.extend(ctx.process_kiro_event(&reasoning("第一行\n第二", "")));
        events.extend(ctx.process_kiro_event(&reasoning("行", "SIG")));
        events.extend(ctx.process_kiro_event(&answer));
        events.extend(ctx.generate_final_events());

        let has_thinking = events.iter().any(|e| {
            e.data["content_block"]["type"] == "thinking"
                || e.data["delta"]["type"] == "thinking_delta"
                || e.data["delta"]["type"] == "signature_delta"
        });
        let all_text: String = events
            .iter()
            .filter_map(|e| e.data["delta"]["text"].as_str())
            .collect();
        if enabled {
            assert!(!has_thinking, "开启后不应再出现 thinking 块/delta");
            // 历史剥离后思考块整块不回传，只剩答案
            let rendered = plain(&all_text);
            assert_eq!(strip_rendered_thinking(&rendered), "最终答案");
        } else {
            assert!(has_thinking, "关闭时保持原生 thinking 块");
            assert_eq!(all_text, "最终答案");
        }
    }
}

#[test]
fn dim_style_wraps_each_line_and_resets_at_block_end() {
    let mut r = ThinkingTextRewriter::new();
    let mut out = r.rewrite(vec![start(0, "thinking")]);
    out.extend(r.rewrite(vec![
        delta(0, "thinking_delta", "thinking", "ab\n\ncd"),
        stop(0),
    ]));
    let text = text_of(&out);
    // 尾行为统计行（前置 \n + dim 包裹 + 「N tokens」）
    assert!(
        text.contains(&format!("\n{DIM_ON}{THOUGHT_TOKENS_PREFIX}")),
        "统计行前缀不符: {text:?}"
    );
    assert!(
        text.ends_with(&format!("{THOUGHT_TOKENS_SUFFIX}{DIM_OFF}\n")),
        "统计行后缀不符: {text:?}"
    );
    // 行中结束 → 末尾补复位；stop 事件仍在最后
    assert_eq!(out.last().unwrap().event, "content_block_stop");
    // dim 渲染的内容同样能被历史剥离识别（整个思考块丢弃，仅留粘连的答案）
    assert_eq!(strip_rendered_thinking(&text), "");
    assert_eq!(strip_rendered_thinking(&format!("{text}answer")), "answer");
}

#[test]
fn format_token_count_tiers() {
    assert_eq!(format_token_count(0), "0");
    assert_eq!(format_token_count(999), "999");
    assert_eq!(format_token_count(1_234), "1.23k");
    assert_eq!(format_token_count(10_000), "10.0k");
    assert_eq!(format_token_count(123_456), "123k");
    assert_eq!(format_token_count(999_499), "999k");
    // 进位提升：999_500/1000 = 999.5 会舍入为 1000k，故改用 M 档
    assert_eq!(format_token_count(999_500), "1.00M");
    assert_eq!(format_token_count(1_234_567), "1.23M");
}

#[test]
fn claude_code_user_agent_detection() {
    let mut h = axum::http::HeaderMap::new();
    assert!(!is_claude_code_client(&h));
    h.insert(
        axum::http::header::USER_AGENT,
        "claude-cli/2.1.231 (external, cli)".parse().unwrap(),
    );
    assert!(is_claude_code_client(&h));
    h.insert(axum::http::header::USER_AGENT, "codex/1.0".parse().unwrap());
    assert!(!is_claude_code_client(&h));
}

fn headers_with_ua(ua: &str) -> axum::http::HeaderMap {
    let mut h = axum::http::HeaderMap::new();
    h.insert(axum::http::header::USER_AGENT, ua.parse().unwrap());
    h
}

fn style_of(ua: &str) -> Option<ThinkingTextStyle> {
    thinking_text_style(&headers_with_ua(ua))
}

#[test]
fn style_is_ansi_for_terminal_cli() {
    assert_eq!(
        style_of("claude-cli/2.1.231 (external, cli)"),
        Some(ThinkingTextStyle::Ansi)
    );
    // 入口大小写不敏感
    assert_eq!(
        style_of("claude-cli/2.1.231 (external, CLI)"),
        Some(ThinkingTextStyle::Ansi)
    );
}

#[test]
fn style_is_plain_for_claude_desktop() {
    // issue #48：Claude Desktop 不解析 ANSI，且原生 thinking 默认不展示
    assert_eq!(
        style_of("claude-cli/2.1.295 (external, claude-desktop-3p, agent-sdk/0.3.295)"),
        Some(ThinkingTextStyle::Plain)
    );
    assert_eq!(
        style_of("claude-cli/2.1.295 (external, claude-desktop, agent-sdk/0.3.295)"),
        Some(ThinkingTextStyle::Plain)
    );
}

#[test]
fn style_is_plain_for_every_non_cli_claude_code_entrypoint() {
    // 只有 cli 确认是终端渲染；其余入口用 Plain：既不回退原生 thinking
    // （issue #48 后续反馈：local-agent 因此看不到思考过程），也不显示 ANSI 乱码
    // （issue #54：Claude Desktop Cowork 模式入口为 local-agent，不解析 ANSI）
    for ua in [
        "claude-cli/2.1.295 (external, local-agent, agent-sdk/0.3.295)",
        "claude-cli/2.1.295 (external, claude-vscode, agent-sdk/0.3.295)",
        "claude-cli/2.1.295 (external, sdk-ts)",
        "claude-cli/2.1.295 (external, sdk-cli)",
        "claude-cli/2.1.295 (external, some-future-entrypoint)",
    ] {
        assert_eq!(style_of(ua), Some(ThinkingTextStyle::Plain), "{ua}");
    }
}

#[test]
fn style_keeps_legacy_behavior_when_entrypoint_unparseable() {
    // 无括号 / 字段不足：沿用原有“Claude Code 前缀即放行”（Ansi）
    for ua in [
        "claude-code/1.0",
        "claude-cli/2.1.231",
        "claude-cli/2.1.231 (external)",
        "claude-cli/2.1.231 (external, )",
    ] {
        assert_eq!(style_of(ua), Some(ThinkingTextStyle::Ansi), "{ua}");
    }
}

#[test]
fn style_is_none_for_non_claude_code_or_missing_ua() {
    assert_eq!(thinking_text_style(&axum::http::HeaderMap::new()), None);
    assert_eq!(style_of("codex/1.0 (external, cli)"), None);
}

/// 用 Plain 样式渲染一个完整思考块（按给定分片流入），返回客户端看到的文本
fn render_plain(chunks: &[&str]) -> String {
    let mut r = ThinkingTextRewriter::with_style(ThinkingTextStyle::Plain);
    let mut out = r.rewrite(vec![start(0, "thinking")]);
    let mut events: Vec<SseEvent> = chunks
        .iter()
        .map(|c| delta(0, "thinking_delta", "thinking", c))
        .collect();
    events.push(stop(0));
    out.extend(r.rewrite(events));
    text_of(&out)
}

#[test]
fn plain_style_renders_quote_italic_and_roundtrips_through_history_strip() {
    let rendered = render_plain(&["第一行\n第二", "行\n\n第三段"]);

    // 无任何 ANSI 转义
    assert!(!rendered.contains('\x1b'), "{rendered:?}");
    // 标记行、正文、时长行都在同一个引用块内（块内用 `>` 空行分段，不能有真空行）；
    // 每行斜体；正文换行使用 Markdown 硬换行
    assert!(
            rendered.starts_with(&format!(
                "> *{THOUGHT_HEADER}*\n>\n> *第一行*  \n> *第二行*  \n>\n> *第三段*\n>\n> *{THOUGHT_TOKENS_PREFIX}"
            )),
            "{rendered:?}"
        );
    let body = rendered.trim_end_matches('\n');
    assert!(!body.contains("\n\n"), "引用块内不得出现空行: {rendered:?}");
    // 时长行以空行收尾，结束引用块，使随后的答案不被并入引用
    assert!(rendered.ends_with(" tokens*\n\n"), "{rendered:?}");

    // 客户端把思考块与随后的答案拼成一个 assistant 文本回传：整块思考被剥离，只剩答案
    let history_text = format!("{rendered}最终答案");
    assert_eq!(strip_rendered_thinking(&history_text), "最终答案");
}

#[test]
fn plain_style_trims_and_escapes_markdown_hazards() {
    // 行首空白（会让 `> * x` 变列表）、行尾空白（会让结束 `*` 无法闭合）、
    // 跨分片的行内空白、`*` 与 `\`（会提前闭合斜体 / 吞掉后续字符）
    let rendered = render_plain(&["  缩进行  \n", "a ", "* b", " \\c  \n   \n- 列表\n"]);
    assert!(
        rendered.contains("> *缩进行*  \n"),
        "行首 / 行尾空白应被去掉: {rendered:?}"
    );
    assert!(
        rendered.contains("> *a \\* b \\\\c*  \n"),
        "行内空白保留，`*` 与 `\\` 应转义: {rendered:?}"
    );
    assert!(
        rendered.contains("*  \n>\n> *- 列表*  \n"),
        "纯空白行应变为空引用行，列表符号应被斜体包裹而非成为列表: {rendered:?}"
    );
    assert!(!rendered.contains("**"), "不得出现空斜体: {rendered:?}");
    let history_text = format!("{rendered}答案");
    assert_eq!(strip_rendered_thinking(&history_text), "答案");
}

#[test]
fn plain_style_closes_italic_when_block_ends_mid_line() {
    // 块在行中间结束：补结束 `*`，时长行前先换行 + 空引用行；行首结束则不多换行
    let mid = render_plain(&["没有换行结尾"]);
    assert!(
        mid.starts_with("> *💭 Thinking*\n>\n> *没有换行结尾*\n>\n> *💭 "),
        "{mid:?}"
    );
    let at_line_start = render_plain(&["有换行结尾\n"]);
    assert!(
        at_line_start.contains("> *有换行结尾*  \n>\n> *💭 "),
        "{at_line_start:?}"
    );
    for text in [mid, at_line_start] {
        assert_eq!(strip_rendered_thinking(&format!("{text}答案")), "答案");
    }
}

#[test]
fn plain_style_emits_no_empty_deltas() {
    let mut r = ThinkingTextRewriter::with_style(ThinkingTextStyle::Plain);
    let mut out = r.rewrite(vec![start(0, "thinking")]);
    out.extend(r.rewrite(vec![
        delta(0, "thinking_delta", "thinking", "没有换行结尾"),
        stop(0),
    ]));
    let deltas: Vec<&str> = out
        .iter()
        .filter_map(|e| e.data["delta"]["text"].as_str())
        .collect();
    assert!(deltas.iter().all(|t| !t.is_empty() && !t.contains('\x1b')));
}

#[test]
fn strip_still_handles_legacy_unquoted_plain_format() {
    // v3.4.24–v3.4.36 的 Plain 输出（无引用 / 斜体包裹，答案紧随一个换行）仍需整块剥离，
    // 客户端历史里可能还有这种格式
    let legacy = "💭 Thinking\n\n第一行  \n第二行  \n\n💭 Thought for 3s (41 tokens)\n最终答案";
    assert_eq!(strip_rendered_thinking(legacy), "最终答案");
}

#[test]
fn strip_does_not_match_quoted_body_line_that_merely_resembles_duration() {
    // 引用格式的时长行必须锚定行尾：正文里「> *💭 Thought for 5s 的结论…*」不应被当作边界
    let text = "> *💭 Thinking*\n>\n> *💭 Thought for 5s 的结论是错的*  \n>\n> *💭 Thought for 7s (9 tokens)*\n\n答案";
    assert_eq!(strip_rendered_thinking(text), "答案");
}

#[test]
fn interrupted_plain_block_is_unwrapped_when_stripped() {
    // 流被中断（无时长行）：只能剥标记行，但正文的 `> *…*` 包裹要拆掉，
    // 免得模型把「每行引用 + 斜体」当作自己的输出格式模仿
    let mut r = ThinkingTextRewriter::with_style(ThinkingTextStyle::Plain);
    let mut out = r.rewrite(vec![start(0, "thinking")]);
    out.extend(r.rewrite(vec![delta(
        0,
        "thinking_delta",
        "thinking",
        "第一行\n含*星\\号\n\n以星号结尾\\*\n未完",
    )]));
    let rendered = text_of(&out);
    assert!(rendered.contains("> *第一行*  \n"), "{rendered:?}");
    assert_eq!(
        strip_rendered_thinking(&rendered),
        "\n第一行\n含*星\\号\n\n以星号结尾\\*\n未完"
    );
}

#[test]
fn unwrap_leaves_non_matching_lines_untouched() {
    // 只在已确认首行是思考标记行时才进入降级拆包；不符合形态的行原样保留
    let text = "> *💭 Thinking*\n普通行\n> 普通引用\n";
    assert_eq!(strip_rendered_thinking(text), "普通行\n> 普通引用\n");
    // 首行不是标记行：整段原样返回
    let plain_text = "> *a*\n> *b*\n";
    assert_eq!(strip_rendered_thinking(plain_text), plain_text);
}

#[test]
fn strip_removes_only_the_newlines_the_renderer_added() {
    // Plain 补两个、ANSI 补一个；答案自己的前导空行必须保留
    let plain = "> *💭 Thinking*\n>\n> *思考*\n>\n> *💭 Thought for 2s (5 tokens)*\n\n\n答案";
    assert_eq!(strip_rendered_thinking(plain), "\n答案");
    let ansi = format!(
        "{DIM_ON}{THOUGHT_HEADER}{DIM_OFF}\n{DIM_ON}思考{DIM_OFF}\n\n{DIM_ON}{THOUGHT_TOKENS_PREFIX}5{THOUGHT_TOKENS_SUFFIX}{DIM_OFF}\n\n答案"
    );
    assert_eq!(strip_rendered_thinking(&ansi), "\n答案");
}

#[test]
fn unwrap_stops_at_end_of_leading_quote_run() {
    // 降级时只拆开头那段思考引用块；其后文本里自带的 `> *斜体*` 引用保持原样
    let text = "> *💭 Thinking*\n>\n> *思考*  \n\n答案如下\n> *用户引用*\n";
    assert_eq!(
        strip_rendered_thinking(text),
        "\n思考\n\n答案如下\n> *用户引用*\n"
    );
}
