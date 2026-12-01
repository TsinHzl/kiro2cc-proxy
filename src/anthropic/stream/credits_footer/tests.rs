use super::*;
use serde_json::json;

fn snap(turn: f64, session: f64, secs: u64) -> CreditsSnapshot {
    CreditsSnapshot {
        turn,
        session,
        elapsed: Duration::from_secs(secs),
    }
}

fn msg(role: &str, content: serde_json::Value) -> Message {
    Message {
        role: role.to_string(),
        content,
    }
}

#[test]
fn footer_matches_kiro_cli_format() {
    let body = footer_body(&snap(0.86, 8.73, 12));
    assert_eq!(body, "▸ Credits: turn 0.86 • session 8.73 | Time: 12s");
}

#[test]
fn credits_use_three_decimals_and_drop_last_zero() {
    assert_eq!(format_credits(0.06), "0.06");
    assert_eq!(format_credits(0.0), "0.00");
    assert_eq!(format_credits(1.0), "1.00");
    assert_eq!(format_credits(0.123), "0.123");
    assert_eq!(format_credits(8.7), "8.70");
    assert_eq!(format_credits(0.1234), "0.123");
    // 四舍五入后末位为 0 同样省略
    assert_eq!(format_credits(0.0596), "0.06");
    assert_eq!(format_credits(12.3456), "12.346");
}

#[test]
fn footer_with_three_decimals_is_still_stripped() {
    let text = format!(
        "答案{}",
        render_footer(&snap(0.123, 8.456, 5), ThinkingTextStyle::Plain, "答案")
    );
    assert!(text.contains("turn 0.123 • session 8.456"), "text={text:?}");
    assert_eq!(strip_credits_footer(&text), "答案");
}

#[test]
fn elapsed_formats_minutes_and_floors_seconds() {
    assert_eq!(format_elapsed(Duration::from_millis(900)), "0s");
    assert_eq!(format_elapsed(Duration::from_millis(59_999)), "59s");
    assert_eq!(format_elapsed(Duration::from_secs(60)), "1m0s");
    assert_eq!(format_elapsed(Duration::from_secs(135)), "2m15s");
}

#[test]
fn render_pads_to_exactly_one_blank_line() {
    let s = snap(1.0, 2.0, 3);
    let ansi = |prev: &str| render_footer(&s, ThinkingTextStyle::Ansi, prev);
    assert!(ansi("答案").starts_with("\n\n\x1b[2m▸ Credits"));
    assert!(ansi("答案\n").starts_with("\n\x1b[2m▸"));
    assert!(ansi("答案\n\n").starts_with("\x1b[2m▸"));
    assert!(ansi("答案\n\n\n").starts_with("\x1b[2m▸"));
    assert!(ansi("答案").ends_with("\x1b[0m"));
}

#[test]
fn render_plain_uses_italic_without_escapes() {
    let out = render_footer(&snap(1.0, 2.0, 3), ThinkingTextStyle::Plain, "答案");
    assert_eq!(out, "\n\n*▸ Credits: turn 1.00 • session 2.00 | Time: 3s*");
    assert!(!out.contains('\x1b'));
}

#[test]
fn strip_removes_footer_in_both_styles() {
    let s = snap(0.86, 8.73, 12);
    for style in [ThinkingTextStyle::Ansi, ThinkingTextStyle::Plain] {
        let text = format!(
            "最终答案\n第二行{}",
            render_footer(&s, style, "最终答案\n第二行")
        );
        assert_eq!(strip_credits_footer(&text), "最终答案\n第二行");
    }
}

#[test]
fn strip_handles_footer_only_and_trailing_whitespace() {
    let line = "\x1b[2m▸ Credits: turn 1.00 • session 2.00 | Time: 3s\x1b[0m";
    assert_eq!(strip_credits_footer(line), "");
    assert_eq!(strip_credits_footer(&format!("答案\n\n{line}\n")), "答案");
}

#[test]
fn strip_leaves_ordinary_text_untouched() {
    for t in [
        "",
        "普通文本",
        "提到 ▸ Credits: turn 但不是汇总行",
        // 汇总行出现在中间而不是末行：不动
        "▸ Credits: turn 1.00 • session 2.00 | Time: 3s\n后面还有正文",
        // 结构像但数值/时长不合法：不是汇总行
        "▸ Credits: turn x • session y | Time: z",
        "▸ Credits: turn 1.00 • session 2.00 | Time: soon",
        "结果如下\n▸ Credits: turn <n> • session <n> | Time: <t>",
    ] {
        assert_eq!(strip_credits_footer(t), t, "text={t:?}");
    }
}

#[test]
fn new_turn_requires_human_input_in_last_user_message() {
    let text = |t: &str| json!({"type": "text", "text": t});
    let reminder = |t: &str| text(&format!("<system-reminder>\n{t}\n</system-reminder>"));
    let tool_result = json!({"type": "tool_result", "tool_use_id": "t1", "content": "ok"});

    // 用户亲自输入：纯字符串、文本块数组、附件块 + 提示文本、纯图片
    assert!(is_new_user_turn(&[msg("user", json!("帮我改一下"))]));
    assert!(is_new_user_turn(&[msg("user", json!([text("新需求")]))]));
    assert!(is_new_user_turn(&[msg(
        "user",
        json!([reminder("date changed"), text("新需求")])
    )]));
    assert!(is_new_user_turn(&[msg(
        "user",
        json!([{"type": "image", "source": {}}])
    )]));
    assert!(is_new_user_turn(&[msg(
        "user",
        json!([{"type": "document", "source": {}}])
    )]));
    // 提醒与用户正文合并成同一段文本（字符串或单个文本块）：仍是新一轮
    let merged = "<system-reminder>规则</system-reminder>\n<system-reminder>日期</system-reminder>\n请修复代码。";
    assert!(is_new_user_turn(&[msg("user", json!(merged))]));
    assert!(is_new_user_turn(&[msg("user", json!([text(merged)]))]));
    // 仅有提醒、没有正文（含未闭合的提醒）：Claude Code 注入的续请求
    for only_reminder in [
        "<system-reminder>规则</system-reminder>",
        "<system-reminder>规则</system-reminder>\n<system-reminder>日期</system-reminder>\n",
        "<system-reminder>未闭合提醒也不能当作用户输入",
    ] {
        assert!(!is_new_user_turn(&[msg("user", json!(only_reminder))]));
        assert!(!is_new_user_turn(&[msg(
            "user",
            json!([text(only_reminder)])
        )]));
    }
    // 提醒之后紧跟注入的重试提示：仍不是用户输入
    assert!(!is_new_user_turn(&[msg(
        "user",
        json!("<system-reminder>x</system-reminder>\nOutput token limit hit. Resume directly.")
    )]));

    // 带 tool_result：工具往返续请求，旁边夹带的 system-reminder / 用户排队消息都不改变结论
    assert!(!is_new_user_turn(&[msg(
        "user",
        json!([tool_result.clone()])
    )]));
    assert!(!is_new_user_turn(&[msg(
        "user",
        json!([tool_result.clone(), reminder("task tools")])
    )]));
    assert!(!is_new_user_turn(&[msg(
        "user",
        json!([tool_result, text("顺便再加个需求")])
    )]));

    // 同一轮内 Claude Code 注入的纯文本 user 消息：Stop hook 反馈、后台任务通知、重试提示
    for injected in [
        "<system-reminder>\nStop hook blocking error from command \"x\": 先问是否 CR\n</system-reminder>",
        "<task-notification>\n<summary>done</summary>\n</task-notification>",
        "Output token limit hit. Resume directly — no apology, no recap of what you were doing.",
        "Your tool call was malformed and could not be parsed. Please retry.",
        "[Your previous response had no visible output. Please continue and produce a user-visible response.]",
    ] {
        assert!(
            !is_new_user_turn(&[msg("user", json!([text(injected)]))]),
            "{injected}"
        );
        assert!(
            !is_new_user_turn(&[msg("user", json!(injected))]),
            "{injected}"
        );
    }

    // 空文本、非 user、空列表
    assert!(!is_new_user_turn(&[msg("user", json!([text("  ")]))]));
    assert!(!is_new_user_turn(&[msg(
        "assistant",
        json!([{"type": "text", "text": "x"}])
    )]));
    assert!(!is_new_user_turn(&[]));
}

#[test]
fn new_turn_looks_at_trailing_user_run_not_only_last_message() {
    let text = |t: &str| json!({"type": "text", "text": t});
    let reminder = |t: &str| text(&format!("<system-reminder>\n{t}\n</system-reminder>"));
    let tool_result = json!({"type": "tool_result", "tool_use_id": "t1", "content": "ok"});

    // 用户输入与其后新注入的附件被拆成两条 user 消息：最后一条只有附件，仍是新一轮
    assert!(is_new_user_turn(&[
        msg("user", json!("hi")),
        msg("assistant", json!("你好")),
        msg("user", json!("你是什么模型")),
        msg("user", json!([reminder("deferred tools")])),
    ]));
    // 附件是内联 system 消息（排在用户输入之后）：仍是新一轮
    assert!(is_new_user_turn(&[
        msg("user", json!("hi")),
        msg("assistant", json!("你好")),
        msg("user", json!("你是什么模型")),
        msg("system", json!([reminder("deferred tools")])),
    ]));
    // 内联 system 消息夹在工具往返之后：仍是续请求
    assert!(!is_new_user_turn(&[
        msg("user", json!("查一下")),
        msg("assistant", json!([{"type": "tool_use", "id": "t1"}])),
        msg("user", json!([tool_result.clone()])),
        msg("system", json!("动态提示")),
    ]));
    // system 之前隔着 assistant：不跨过 assistant 回看
    assert!(!is_new_user_turn(&[
        msg("user", json!("你好")),
        msg("assistant", json!("回复")),
        msg("system", json!([reminder("mcp")])),
    ]));
    // 附件在用户输入之前的同一段内：仍是新一轮
    assert!(is_new_user_turn(&[
        msg("assistant", json!("你好")),
        msg("user", json!([reminder("mcp")])),
        msg("user", json!("你是谁")),
    ]));

    // 工具往返：assistant(tool_use) 之后的 user 段含 tool_result，附件拆分不改变结论
    assert!(!is_new_user_turn(&[
        msg("user", json!("查一下")),
        msg("assistant", json!([{"type": "tool_use", "id": "t1"}])),
        msg("user", json!([tool_result.clone()])),
        msg("user", json!([reminder("deferred tools")])),
    ]));
    // Stop hook 等注入的纯提醒段：不是新一轮
    assert!(!is_new_user_turn(&[
        msg("user", json!("你好")),
        msg("assistant", json!("回复")),
        msg("user", json!([reminder("Stop hook blocking error")])),
    ]));
    // 最后是 assistant：没有待处理的用户输入
    assert!(!is_new_user_turn(&[
        msg("user", json!("你好")),
        msg("assistant", json!("回复")),
    ]));
}

#[test]
fn turn_resets_on_new_turn_but_session_accumulates() {
    let conv = "test-conv-accumulate";
    let t0 = Instant::now();

    begin_request(conv, 1, true, t0);
    let a = record_credits(conv, 0.5);
    assert_eq!((a.turn, a.session), (0.5, 0.5));

    // 同一轮的续请求（工具回传）：turn 与 session 同步累加
    begin_request(conv, 1, false, Instant::now());
    let b = record_credits(conv, 0.25);
    assert_eq!((b.turn, b.session), (0.75, 0.75));

    // 新一轮：turn 清零，session 保留
    begin_request(conv, 1, true, Instant::now());
    let c = record_credits(conv, 1.0);
    assert_eq!((c.turn, c.session), (1.0, 1.75));
}

#[test]
fn continuation_after_turn_closed_keeps_accumulating() {
    let conv = "test-conv-reopen";
    let started = Instant::now() - Duration::from_secs(5);
    begin_request(conv, 1, true, started);
    record_credits(conv, 0.5);
    finish_turn(conv);

    // end_turn 之后同链又来了非用户输入的请求（Stop hook 拦截后的反馈）：仍是同一轮，
    // turn 沿用已有累计与计时起点，汇总行覆盖到 `Brewed for` 的整段
    assert!(!begin_request(conv, 1, false, Instant::now()));
    let s = record_credits(conv, 0.25);
    assert_eq!((s.turn, s.session), (0.75, 0.75));
    assert!(s.elapsed >= Duration::from_secs(5));

    // 再收尾后用户发新消息：才清零
    finish_turn(conv);
    begin_request(conv, 1, true, Instant::now());
    let n = record_credits(conv, 1.0);
    assert_eq!((n.turn, n.session), (1.0, 1.75));
}

#[test]
fn continuation_with_other_chain_after_turn_closed_starts_new_turn() {
    let conv = "test-conv-reopen-other-chain";
    begin_request(conv, 1, true, Instant::now());
    record_credits(conv, 0.5);
    finish_turn(conv);

    // 链不同（如会话恢复、首条消息被改写）：不属于刚结束的那一轮
    assert!(!begin_request(conv, 2, false, Instant::now()));
    let s = record_credits(conv, 0.25);
    assert_eq!((s.turn, s.session), (0.25, 0.75));
}

#[test]
fn subagent_requests_merge_into_main_turn() {
    let conv = "test-conv-subagent";
    assert!(!begin_request(conv, 1, true, Instant::now()));
    record_credits(conv, 0.5);
    // 子代理首个请求：陌生请求链，不清零 turn
    assert!(begin_request(conv, 2, true, Instant::now()));
    record_credits(conv, 0.25);
    // 子代理工具回传
    assert!(begin_request(conv, 2, false, Instant::now()));
    record_credits(conv, 0.25);
    // 主对话续请求
    assert!(!begin_request(conv, 1, false, Instant::now()));
    let s = record_credits(conv, 1.0);
    assert_eq!((s.turn, s.session), (2.0, 2.0));

    // 主对话 end_turn 后，陌生请求链是新一轮
    finish_turn(conv);
    assert!(!begin_request(conv, 3, true, Instant::now()));
    let n = record_credits(conv, 0.5);
    assert_eq!((n.turn, n.session), (0.5, 2.5));
}

#[test]
fn same_chain_new_turn_resets_when_previous_turn_never_ended() {
    let conv = "test-conv-interrupted";
    begin_request(conv, 1, true, Instant::now());
    record_credits(conv, 0.5);
    // 上一轮未 end_turn（用户中断后重新提问）：同一请求链的新消息仍清零 turn
    assert!(!begin_request(conv, 1, true, Instant::now()));
    let s = record_credits(conv, 0.25);
    assert_eq!((s.turn, s.session), (0.25, 0.75));
}

#[test]
fn chain_key_follows_first_message_text() {
    let m = |t: &str| msg("user", json!(t));
    let a = chain_key(&[m("A"), m("后续1")]);
    assert_eq!(a, chain_key(&[m("A"), m("后续2")]));
    assert_ne!(a, chain_key(&[m("B")]));
}

#[test]
fn sessions_are_isolated_by_conversation() {
    let t0 = Instant::now();
    begin_request("test-conv-iso-a", 1, true, t0);
    begin_request("test-conv-iso-b", 1, true, t0);
    record_credits("test-conv-iso-a", 2.0);
    let b = record_credits("test-conv-iso-b", 3.0);
    assert_eq!((b.turn, b.session), (3.0, 3.0));
}

#[test]
fn new_turn_time_starts_at_request_start() {
    let conv = "test-conv-time";
    let started = Instant::now() - Duration::from_secs(7);
    begin_request(conv, 1, true, started);
    let s = record_credits(conv, 0.1);
    assert!(s.elapsed >= Duration::from_secs(7));
    assert!(s.elapsed < Duration::from_secs(10));
}

#[test]
fn eviction_keeps_table_bounded() {
    let mut map: HashMap<String, SessionEntry> = HashMap::new();
    let now = Instant::now();
    for i in 0..MAX_SESSIONS {
        map.insert(format!("k{i}"), SessionEntry::new(now));
    }
    evict_if_full(&mut map);
    assert!(map.len() < MAX_SESSIONS);
}

#[test]
fn request_gating_by_switch_tools_client_and_structured_output() {
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        axum::http::header::USER_AGENT,
        "claude-cli/2.1.231 (external, cli)".parse().unwrap(),
    );
    let msgs = [msg("user", json!("hi"))];
    let other = axum::http::HeaderMap::new();

    set_show_session_credits(false);
    assert!(credits_footer_request(&headers, &msgs, true, false).is_none());
    assert!(credits_footer_request(&other, &msgs, true, false).is_none());

    set_show_session_credits(true);
    // Claude Code 无工具定义：辅助请求，不追加
    assert!(credits_footer_request(&headers, &msgs, false, false).is_none());
    let req = credits_footer_request(&headers, &msgs, true, false).unwrap();
    assert_eq!(req.style, ThinkingTextStyle::Ansi);
    assert!(req.new_turn);

    // 其他客户端：带不带工具都追加，固定无转义的 Markdown 样式
    for has_tools in [true, false] {
        let req = credits_footer_request(&other, &msgs, has_tools, false).unwrap();
        assert_eq!(req.style, ThinkingTextStyle::Plain);
        assert!(req.new_turn);
    }
    let mut codex = axum::http::HeaderMap::new();
    codex.insert(axum::http::header::USER_AGENT, "codex/1.0".parse().unwrap());
    assert!(credits_footer_request(&codex, &msgs, true, false).is_some());

    // 结构化输出：任何客户端都不追加
    assert!(credits_footer_request(&headers, &msgs, true, true).is_none());
    assert!(credits_footer_request(&other, &msgs, true, true).is_none());

    // openai 层标记的结构化输出：任何客户端都不追加
    let mut marked = codex.clone();
    marked.insert(NO_CREDITS_FOOTER_HEADER, "1".parse().unwrap());
    assert!(credits_footer_request(&marked, &msgs, true, false).is_none());
    assert!(credits_footer_request(&codex, &msgs, true, false).is_some());

    set_show_session_credits(false);
}
