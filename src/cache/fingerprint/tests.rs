use super::*;
use crate::anthropic::types::{Message, SystemMessage};
use serde_json::json;

fn cfg(enabled: bool, ttl_5m: u64) -> CacheSimulationConfig {
    CacheSimulationConfig {
        fingerprint_enabled: enabled,
        fingerprint_ttl_5m: ttl_5m,
        fingerprint_ttl_1h: 3600,
        ephemeral_1h_ratio: 0.0,
        fingerprint_max_breakpoints_per_account: 256,
    }
}

fn umsg(role: &str, text: &str) -> Message {
    Message {
        role: role.to_string(),
        content: json!(text),
    }
}

fn sysm(text: &str) -> SystemMessage {
    SystemMessage {
        text: text.to_string(),
    }
}

#[test]
fn test_same_prefix_hits_on_second_request() {
    let tracker = FingerprintTracker::new_for_test(cfg(true, 300));
    let sys_msgs = vec![sysm("You are helpful")];
    let m1 = vec![umsg("user", "Hello"), umsg("assistant", "Hi")];
    let m2 = vec![
        umsg("user", "Hello"),
        umsg("assistant", "Hi"),
        umsg("user", "How are you?"),
    ];

    let p1 = FingerprintTracker::build_profile(Some(&sys_msgs), &m1);
    tracker.update("acct-1", p1);

    let p2 = FingerprintTracker::build_profile(Some(&sys_msgs), &m2);
    let u = tracker.compute("acct-1", &p2, 1000).unwrap();
    assert!(u.cache_read_input_tokens > 0, "expected cache hit");
    assert!(u.cache_read_input_tokens <= (1000.0 * 0.85) as i32);
    assert_eq!(
        u.input_tokens + u.cache_read_input_tokens + u.cache_creation_input_tokens,
        1000
    );
}

#[test]
fn test_no_prefix_match_first_request() {
    let tracker = FingerprintTracker::new_for_test(cfg(true, 300));
    let sys_msgs = vec![sysm("Sys A")];
    let m = vec![umsg("user", "totally different content")];
    let p = FingerprintTracker::build_profile(Some(&sys_msgs), &m);
    let u = tracker.compute("acct-x", &p, 500).unwrap();
    assert_eq!(u.cache_read_input_tokens, 0);
    assert_eq!(u.cache_creation_input_tokens, 500);
}

#[test]
fn test_partial_prefix_match() {
    let tracker = FingerprintTracker::new_for_test(cfg(true, 300));
    let sys_msgs = vec![sysm("shared system")];
    let m1 = vec![umsg("user", "shared user A"), umsg("assistant", "diff A")];
    let m2 = vec![umsg("user", "shared user A"), umsg("assistant", "diff B")];
    let p1 = FingerprintTracker::build_profile(Some(&sys_msgs), &m1);
    tracker.update("acct", p1);
    let p2 = FingerprintTracker::build_profile(Some(&sys_msgs), &m2);
    let u = tracker.compute("acct", &p2, 1000).unwrap();
    assert!(u.cache_read_input_tokens > 0);
    assert!(u.cache_read_input_tokens < 1000);
}

#[test]
fn test_completely_equal_requests() {
    let tracker = FingerprintTracker::new_for_test(cfg(true, 300));
    let sys_msgs = vec![sysm("sys")];
    let m = vec![umsg("user", "hi"), umsg("assistant", "hello")];
    let p = FingerprintTracker::build_profile(Some(&sys_msgs), &m);
    let cumulative_max = p.last().map(|s| s.cumulative_tokens).unwrap_or(0);
    tracker.update("acct", p.clone());
    // 选 total_input 远大于 cumulative_max，触发"完全匹配 < 85% 封顶"分支
    let total = (cumulative_max * 10).max(100);
    let u = tracker.compute("acct", &p, total).unwrap();
    // 完全相等：cache_read 应等于 min(matched_cumulative, 0.85 × total)
    let cap = (total as f64 * 0.85).floor() as i32;
    let expected_read = cumulative_max.min(cap);
    assert_eq!(u.cache_read_input_tokens, expected_read);
    assert_eq!(
        u.cache_read_input_tokens + u.cache_creation_input_tokens,
        total
    );
}

#[test]
fn test_ttl_expiry() {
    let tracker = FingerprintTracker::new_for_test(cfg(true, 0));
    let sys_msgs = vec![sysm("a")];
    let m = vec![umsg("user", "b")];
    let p = FingerprintTracker::build_profile(Some(&sys_msgs), &m);
    tracker.update("acct", p.clone());
    std::thread::sleep(Duration::from_millis(10));
    tracker.evict_expired();
    let u = tracker.compute("acct", &p, 200).unwrap();
    assert_eq!(u.cache_read_input_tokens, 0);
}

#[test]
fn test_account_isolation() {
    let tracker = FingerprintTracker::new_for_test(cfg(true, 300));
    let sys_msgs = vec![sysm("s")];
    let m = vec![umsg("user", "x")];
    let p = FingerprintTracker::build_profile(Some(&sys_msgs), &m);
    tracker.update("acct-A", p.clone());
    let u = tracker.compute("acct-B", &p, 100).unwrap();
    assert_eq!(u.cache_read_input_tokens, 0);
}

#[test]
fn test_disabled_returns_none() {
    let tracker = FingerprintTracker::new_for_test(cfg(false, 300));
    let p = FingerprintTracker::build_profile(None, &[umsg("user", "x")]);
    assert!(tracker.compute("a", &p, 100).is_none());
}

#[test]
fn test_tool_use_input_diff_breaks_match() {
    let tracker = FingerprintTracker::new_for_test(cfg(true, 300));
    let sys_msgs = vec![sysm("s")];
    let m1 = vec![Message {
        role: "assistant".into(),
        content: json!([{"type":"tool_use","name":"f","input":{"a":1}}]),
    }];
    let m2 = vec![Message {
        role: "assistant".into(),
        content: json!([{"type":"tool_use","name":"f","input":{"a":2}}]),
    }];
    tracker.update(
        "acct",
        FingerprintTracker::build_profile(Some(&sys_msgs), &m1),
    );
    let p2 = FingerprintTracker::build_profile(Some(&sys_msgs), &m2);
    let u = tracker.compute("acct", &p2, 1000).unwrap();
    assert!(u.cache_read_input_tokens < 100);
}

#[test]
fn test_image_source_diff_breaks_match() {
    let tracker = FingerprintTracker::new_for_test(cfg(true, 300));
    let m1 = vec![Message {
        role: "user".into(),
        content: json!([{"type":"image","source":{"media_type":"image/png","data":"AAA"}}]),
    }];
    let m2 = vec![Message {
        role: "user".into(),
        content: json!([{"type":"image","source":{"media_type":"image/png","data":"BBB"}}]),
    }];
    tracker.update("a", FingerprintTracker::build_profile(None, &m1));
    let p2 = FingerprintTracker::build_profile(None, &m2);
    let u = tracker.compute("a", &p2, 500).unwrap();
    assert_eq!(u.cache_read_input_tokens, 0);
}

#[test]
fn test_clamp_invariants() {
    let tracker = FingerprintTracker::new_for_test(cfg(true, 300));
    let sys_msgs = vec![sysm("s")];
    let m = vec![umsg("user", "x")];
    let p = FingerprintTracker::build_profile(Some(&sys_msgs), &m);
    tracker.update("a", p.clone());
    let u = tracker.compute("a", &p, 50).unwrap();
    assert!(u.cache_read_input_tokens + u.cache_creation_input_tokens <= 50);
    assert!(u.input_tokens >= 0);
}

/// 测试辅助：构造带可选 defer_loading 的 Anthropic Tool
fn tool(name: &str, description: &str, defer_loading: Option<bool>) -> Tool {
    use std::collections::HashMap;
    let mut schema = HashMap::new();
    schema.insert(
        "type".to_string(),
        serde_json::Value::String("object".to_string()),
    );
    Tool {
        tool_type: None,
        name: name.to_string(),
        description: description.to_string(),
        input_schema: schema,
        max_uses: None,
        defer_loading,
    }
}

/// Tool Search 契约：tools 数组追加 defer_loading=true 工具,
/// 且对应 user 消息含 tool_reference 锚点 → 前缀指纹保持稳定,
/// 且 deferred 工具的 schema 通过 message 段被锁入 cache 前缀。
#[test]
fn test_deferred_tool_via_reference_enters_cache() {
    let tracker = FingerprintTracker::new_for_test(cfg(true, 300));
    let sys_msgs = vec![sysm("sys")];

    // Round 1: 只有常驻工具
    let tools_r1 = vec![tool("Bash", "Run shell", None)];
    let msgs_r1 = vec![umsg("user", "想找点事做")];

    // Round 2: Tool Search 加载了 AskUserQuestion,
    //   tools[] 多了 defer_loading=true 工具,
    //   末尾 user 消息追加 tool_reference 锚点。
    let tools_r2 = vec![
        tool("Bash", "Run shell", None),
        tool("AskUserQuestion", "Ask user a question", Some(true)),
    ];
    let msgs_r2 = vec![
        umsg("user", "想找点事做"),
        Message {
            role: "user".into(),
            content: json!([
                { "type": "text", "text": "上一轮加载工具" },
                { "type": "tool_reference", "tool_name": "AskUserQuestion" }
            ]),
        },
    ];

    let p1 =
        FingerprintTracker::build_profile_with_tools(Some(&sys_msgs), &msgs_r1, Some(&tools_r1));
    tracker.update("acct", p1.clone());

    let p2 =
        FingerprintTracker::build_profile_with_tools(Some(&sys_msgs), &msgs_r2, Some(&tools_r2));

    // sys + tools(过滤后只剩 Bash) + msg[0] 共 3 段应整段命中 r1
    assert!(p1.len() >= 3);
    assert!(p2.len() >= 4);
    for i in 0..p1.len() {
        assert_eq!(
            p1[i].hash, p2[i].hash,
            "segment {} 应保持稳定 (deferred 工具不应进 T: 段)",
            i
        );
    }
    let u = tracker.compute("acct", &p2, 1000).unwrap();
    assert!(
        u.cache_read_input_tokens > 0,
        "deferred 工具不应破坏 cache prefix"
    );

    // Round 3: 同样 tools[] + 追加新 msg, msg[1] 的 tool_reference 锚点稳定
    //   → 通过 msg[1] 段把 AskUserQuestion 的 schema 锁入 cache
    tracker.update("acct", p2.clone());
    let msgs_r3 = {
        let mut m = msgs_r2.clone();
        m.push(umsg("assistant", "好的我帮你"));
        m
    };
    let p3 =
        FingerprintTracker::build_profile_with_tools(Some(&sys_msgs), &msgs_r3, Some(&tools_r2));
    // p2 的所有段应在 p3 头部完全命中（含 tool_reference 展开后的 msg[1] 段）
    for i in 0..p2.len() {
        assert_eq!(
            p2[i].hash, p3[i].hash,
            "segment {} tool_reference 展开后应跨轮稳定",
            i
        );
    }
    let u3 = tracker.compute("acct", &p3, 2000).unwrap();
    assert!(u3.cache_read_input_tokens > u.cache_read_input_tokens);
}

/// 边界：defer_loading=true 但 message 里无 tool_reference 锚点
/// → 工具既不入 T: 段也不入 msg 段，等同未声明此工具。
#[test]
fn test_deferred_tool_without_reference_stays_out_of_cache() {
    let sys_msgs = vec![sysm("sys")];
    let msgs = vec![umsg("user", "hello")];

    let tools_a = vec![tool("Bash", "Run shell", None)];
    let tools_b = vec![
        tool("Bash", "Run shell", None),
        // 客户端把 schema 塞进 tools 但 user message 没有 tool_reference
        tool("AskUserQuestion", "Ask user a question", Some(true)),
    ];

    let p_a = FingerprintTracker::build_profile_with_tools(Some(&sys_msgs), &msgs, Some(&tools_a));
    let p_b = FingerprintTracker::build_profile_with_tools(Some(&sys_msgs), &msgs, Some(&tools_b));

    assert_eq!(p_a.len(), p_b.len());
    for i in 0..p_a.len() {
        assert_eq!(
            p_a[i].hash, p_b[i].hash,
            "无 tool_reference 锚点时 deferred 工具不应影响任何段哈希",
        );
    }
}

/// 防回归：不带 defer_loading 标记的新工具应破坏前缀。
#[test]
fn test_non_deferred_tool_addition_breaks_prefix() {
    let tracker = FingerprintTracker::new_for_test(cfg(true, 300));
    let sys_msgs = vec![sysm("sys")];
    let msgs = vec![umsg("user", "hi")];

    let tools_v1 = vec![tool("Bash", "Run shell", None)];
    let tools_v2 = vec![
        tool("Bash", "Run shell", None),
        tool("AskUserQuestion", "Ask user", None), // 注意：未带 defer_loading
    ];

    let p1 = FingerprintTracker::build_profile_with_tools(Some(&sys_msgs), &msgs, Some(&tools_v1));
    tracker.update("acct", p1);
    let p2 = FingerprintTracker::build_profile_with_tools(Some(&sys_msgs), &msgs, Some(&tools_v2));

    let u = tracker.compute("acct", &p2, 1000).unwrap();
    // tools 段被破坏 → 仅 system 段（极少 token）命中
    assert!(
        u.cache_read_input_tokens < 50,
        "新增非 deferred 工具应破坏前缀, got read={}",
        u.cache_read_input_tokens
    );
}

/// 边界：同一 user 消息里出现多个 tool_reference 块（顺序加载多个 deferred 工具）。
/// → 每个块独立展开，整体 hash 跨轮稳定。
#[test]
fn test_multiple_tool_reference_blocks_stable() {
    let tracker = FingerprintTracker::new_for_test(cfg(true, 300));
    let sys_msgs = vec![sysm("sys")];
    let tools = vec![
        tool("Bash", "Run shell", None),
        tool("AskUserQuestion", "Ask user", Some(true)),
        tool("WebSearch", "Search web", Some(true)),
    ];
    let msgs = vec![Message {
        role: "user".into(),
        content: json!([
            { "type": "text", "text": "go" },
            { "type": "tool_reference", "tool_name": "AskUserQuestion" },
            { "type": "tool_reference", "tool_name": "WebSearch" }
        ]),
    }];

    let p1 = FingerprintTracker::build_profile_with_tools(Some(&sys_msgs), &msgs, Some(&tools));
    tracker.update("acct", p1.clone());

    let p2 = FingerprintTracker::build_profile_with_tools(Some(&sys_msgs), &msgs, Some(&tools));
    for i in 0..p1.len() {
        assert_eq!(p1[i].hash, p2[i].hash, "multi tool_reference 应跨轮稳定");
    }
    let u = tracker.compute("acct", &p2, 800).unwrap();
    assert!(u.cache_read_input_tokens > 0);
}

/// 边界：tools 为 None 但 message 含 tool_reference 块
/// → 走 fallback 分支输出 "tool_reference:<name>"，跨轮稳定。
#[test]
fn test_tool_reference_with_no_tools_param() {
    let tracker = FingerprintTracker::new_for_test(cfg(true, 300));
    let sys_msgs = vec![sysm("sys")];
    let msgs = vec![Message {
        role: "user".into(),
        content: json!([
            { "type": "text", "text": "hi" },
            { "type": "tool_reference", "tool_name": "AskUserQuestion" }
        ]),
    }];

    let p1 = FingerprintTracker::build_profile_with_tools(Some(&sys_msgs), &msgs, None);
    tracker.update("acct", p1.clone());

    let p2 = FingerprintTracker::build_profile_with_tools(Some(&sys_msgs), &msgs, None);
    for i in 0..p1.len() {
        assert_eq!(p1[i].hash, p2[i].hash);
    }
    let u = tracker.compute("acct", &p2, 300).unwrap();
    assert!(u.cache_read_input_tokens > 0);
}

/// 边界：tool_reference 引用 tools[] 里没有的工具
/// → 降级为 "tool_reference:<name>" 文本，跨轮位置稳定仍可命中。
#[test]
fn test_tool_reference_to_unknown_tool_falls_back() {
    let tracker = FingerprintTracker::new_for_test(cfg(true, 300));
    let sys_msgs = vec![sysm("sys")];
    let msgs = vec![Message {
        role: "user".into(),
        content: json!([
            { "type": "text", "text": "hi" },
            { "type": "tool_reference", "tool_name": "MissingTool" }
        ]),
    }];

    let tools = vec![tool("Bash", "Run shell", None)];

    let p1 = FingerprintTracker::build_profile_with_tools(Some(&sys_msgs), &msgs, Some(&tools));
    tracker.update("acct", p1.clone());

    let p2 = FingerprintTracker::build_profile_with_tools(Some(&sys_msgs), &msgs, Some(&tools));
    for i in 0..p1.len() {
        assert_eq!(p1[i].hash, p2[i].hash, "未知工具的 tool_reference 仍应稳定");
    }
    let u = tracker.compute("acct", &p2, 500).unwrap();
    assert!(u.cache_read_input_tokens > 0);
}
