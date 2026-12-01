use super::content::{count_thinking_tokens, drop_thinking_blocks};
use super::*;
use crate::token;

#[test]
fn test_native_reasoning_nonstream_keeps_signatures_per_block() {
    let mut pending = ReasoningContentEvent::default();
    let mut blocks = Vec::new();
    for (text, signature) in [("第一轮", "sig-1"), ("第二轮", "sig-2")] {
        collect_native_reasoning(
            &Event::ReasoningContent(ReasoningContentEvent {
                text: text.into(),
                signature: String::new(),
            }),
            &mut pending,
            &mut blocks,
        );
        collect_native_reasoning(
            &Event::ReasoningContent(ReasoningContentEvent {
                text: String::new(),
                signature: signature.into(),
            }),
            &mut pending,
            &mut blocks,
        );
        flush_native_reasoning(&mut pending, &mut blocks);
    }
    let (content, thinking_only) =
        build_non_stream_content_with_native(blocks, "", "答案", Vec::new());
    assert!(!thinking_only);
    assert_eq!(content.len(), 3);
    assert_eq!(content[0]["thinking"], "第一轮");
    assert_eq!(content[0]["signature"], "sig-1");
    assert_eq!(content[1]["thinking"], "第二轮");
    assert_eq!(content[1]["signature"], "sig-2");
    assert_eq!(content[2]["text"], "答案");

    let (content, thinking_only) =
        build_non_stream_content_with_native(vec![content[0].clone()], "", "", Vec::new());
    assert!(thinking_only);
    assert_eq!(content[1]["text"], " ");
}

#[test]
fn test_native_reasoning_nonstream_preserves_body_tags() {
    let body = "<thinking>\n正文中的标签示例</thinking>\n\n答案";
    let native = json!({
        "type": "thinking",
        "thinking": "真实推理",
        "signature": "真实签名"
    });
    let (thinking, text) = split_non_stream_thinking(body, true);
    let (content, thinking_only) =
        build_non_stream_content_with_native(vec![native.clone()], &thinking, &text, Vec::new());
    assert!(!thinking_only);
    assert_eq!(content, vec![native, json!({"type": "text", "text": body})]);

    let (thinking, text) = split_non_stream_thinking(body, false);
    assert_eq!(thinking.trim(), "正文中的标签示例");
    assert_eq!(text.trim(), "答案");
}

#[test]
fn test_suppressed_thinking_only_response_keeps_placeholder_and_max_tokens_flag() {
    // 账号关闭 thinking + 上游只返回推理：过滤发生在构建之后，
    // 必须保留占位正文与 thinking_only 兜底标志，而不是变成 content=[]
    let native = json!({"type": "thinking", "thinking": "推理", "signature": "sig"});
    let (mut content, thinking_only) =
        build_non_stream_content_with_native(vec![native], "", "", Vec::new());
    drop_thinking_blocks(&mut content);
    assert!(thinking_only);
    assert_eq!(content, vec![json!({"type": "text", "text": " "})]);

    // 旧文本标签协议同理
    let (mut content, thinking_only) =
        build_non_stream_content_with_native(Vec::new(), "推理", "", Vec::new());
    drop_thinking_blocks(&mut content);
    assert!(thinking_only);
    assert_eq!(content, vec![json!({"type": "text", "text": " "})]);
}

#[test]
fn test_suppressed_drops_thinking_but_keeps_text_and_tools() {
    let native = json!({"type": "thinking", "thinking": "推理", "signature": "sig"});
    let tool = json!({"type": "tool_use", "id": "t1", "name": "Bash", "input": {}});
    let (mut content, _) =
        build_non_stream_content_with_native(vec![native], "", "答案", vec![tool.clone()]);
    drop_thinking_blocks(&mut content);
    assert_eq!(content, vec![json!({"type": "text", "text": "答案"}), tool]);
}

/// 任务 2：非流式 thinking token 统计（剔除后存留块才计入；无 thinking 返回 None）
#[test]
fn test_nonstream_thinking_token_stats() {
    // 含 thinking 块 → Some(>0)
    let native = json!({"type": "thinking", "thinking": "Let me think about this problem carefully.", "signature": "sig"});
    let (content, _) = build_non_stream_content_with_native(vec![native], "", "答案", Vec::new());
    let count = count_thinking_tokens(&content);
    assert!(
        count.unwrap_or(0) > 0,
        "存留 thinking 块应统计出 >0 的 token 数"
    );

    // 剔除后（账号关闭 thinking）→ None（被剔除内容不计）
    let native = json!({"type": "thinking", "thinking": "推理内容", "signature": "sig"});
    let (mut content, _) =
        build_non_stream_content_with_native(vec![native], "", "答案", Vec::new());
    drop_thinking_blocks(&mut content);
    assert_eq!(
        count_thinking_tokens(&content),
        None,
        "剔除后无存留 thinking 块应返回 None"
    );

    // 无 thinking 的普通响应 → None
    let (content, _) = build_non_stream_content_with_native(Vec::new(), "", "普通回复", Vec::new());
    assert_eq!(count_thinking_tokens(&content), None);

    // signature-only 空块（text 空、signature 非空，flush_native_reasoning 会 push）
    // → None（0 token 不落 Some(0)，与流式「未产生有效思考 → None」对齐）
    let signature_only = json!({"type": "thinking", "thinking": "", "signature": "sig-only"});
    let (content, _) =
        build_non_stream_content_with_native(vec![signature_only], "", "答案", Vec::new());
    assert_eq!(
        count_thinking_tokens(&content),
        None,
        "signature-only 空块应落 None 而非 Some(0)"
    );
}

#[test]
fn test_nonstream_prefix_estimated_refined_with_thinking_billed_output() {
    let final_input_tokens = 53_776;
    let prefix_estimated_tokens = 53_650;
    for native in [false, true] {
        let thinking = "reasoning ".repeat(146);
        let native_blocks = if native {
            vec![json!({"type": "thinking", "thinking": thinking, "signature": "sig"})]
        } else {
            Vec::new()
        };
        let (content, _) = build_non_stream_content_with_native(
            native_blocks,
            if native { "" } else { &thinking },
            "answer",
            Vec::new(),
        );
        let intercepted = "hello hello"; // BPE 2 tokens
        let visible =
            token::estimate_output_tokens(&content) + token::count_tokens(intercepted) as i32;
        let billed = visible + count_thinking_tokens(&content).unwrap();
        let credits = crate::model::usage::credits_for_cache_read(
            "claude-haiku-5-5",
            final_input_tokens,
            billed,
            20_000,
        );
        for suppressed in [false, true] {
            for include_thinking in [false, true] {
                let (filtered, output, billed_output, observed) = finalize_non_stream_output_usage(
                    content.clone(),
                    suppressed,
                    intercepted,
                    include_thinking,
                );
                assert_eq!(billed_output, billed);
                assert_eq!(
                    observed,
                    if suppressed {
                        None
                    } else {
                        Some(billed - visible)
                    }
                );
                assert_eq!(
                    output,
                    if include_thinking && !suppressed {
                        billed
                    } else {
                        visible
                    }
                );
                assert_eq!(
                    filtered.iter().any(|block| block["type"] == "thinking"),
                    !suppressed
                );
                assert_eq!(
                    crate::model::usage::refine_prefix_cache_read(
                        "claude-haiku-5-5",
                        prefix_estimated_tokens,
                        final_input_tokens,
                        billed_output,
                        Some(credits),
                    ),
                    20_000
                );
            }
        }
    }
}
