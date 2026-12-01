use super::*;
use serde_json::json;

const T0: u64 = 1_000_000;

fn long(word: &str, n: usize) -> String {
    std::iter::repeat_n(word, n).collect::<Vec<_>>().join(" ")
}

/// Claude Code 形态：system 末块断点 + 最后一条消息末块断点
fn cc_body(turns: &[(&str, &str)], last_user: &str) -> serde_json::Value {
    let mut messages = Vec::new();
    for (u, a) in turns {
        messages.push(json!({"role":"user","content":[{"type":"text","text":u}]}));
        messages.push(json!({"role":"assistant","content":[{"type":"text","text":a}]}));
    }
    messages.push(json!({"role":"user","content":[
        {"type":"text","text":last_user,"cache_control":{"type":"ephemeral"}}
    ]}));
    json!({
        "model": "claude-opus-5-5",
        "system": [{"type":"text","text":long("system prompt", 800),"cache_control":{"type":"ephemeral"}}],
        "messages": messages,
    })
}

fn run(cache: &BreakpointCache, body: &serde_json::Value, now: u64) -> CachePlan {
    let profile = build_profile(body, "t", "claude-opus-5-5");
    let plan = cache.plan_at(&profile, now);
    cache.commit_at(&plan.pending, now);
    plan
}

#[test]
fn first_request_writes_then_next_turn_reads() {
    let cache = BreakpointCache::new(1024, None);
    let b1 = cc_body(&[], "hello");
    let p1 = run(&cache, &b1, T0);
    assert_eq!(p1.read, 0);
    assert_eq!(p1.creation_5m, p1.total, "首轮全部写入");

    let b2 = cc_body(&[("hello", "hi there")], "next question");
    let p2 = run(&cache, &b2, T0 + 1000);
    assert_eq!(p2.read, p1.total, "上一轮整个前缀命中");
    assert_eq!(p2.read + p2.creation_5m, p2.total, "增量部分写入");
    assert!(p2.creation_5m > 0);
}

#[test]
fn no_cache_control_is_plain_input() {
    let cache = BreakpointCache::new(1, None);
    let body = json!({"model":"m","system":"sys","messages":[{"role":"user","content":"hi"}]});
    let p = run(&cache, &body, T0);
    assert_eq!((p.read, p.creation_5m, p.creation_1h), (0, 0, 0));
    assert!(p.total > 0);
    let u = p.usage_for(p.total);
    assert_eq!(u.input_tokens, p.total);
}

#[test]
fn below_min_tokens_not_cached() {
    let cache = BreakpointCache::new(1024, None);
    let body = json!({"model":"m","messages":[{"role":"user","content":[
            {"type":"text","text":"short","cache_control":{"type":"ephemeral"}}]}]});
    let p = run(&cache, &body, T0);
    assert_eq!(p.creation_5m, 0);
    assert_eq!(cache.len(), 0);
}

#[test]
fn expired_entry_misses() {
    let cache = BreakpointCache::new(1024, None);
    let b1 = cc_body(&[], "hello");
    run(&cache, &b1, T0);
    let b2 = cc_body(&[("hello", "hi")], "again");
    let p = run(&cache, &b2, T0 + 6 * 60 * 1000);
    // system 断点条目同样过期 → 全部重新写入
    assert_eq!(p.read, 0);
}

#[test]
fn hit_refreshes_ttl() {
    let cache = BreakpointCache::new(1024, None);
    run(&cache, &cc_body(&[], "a"), T0);
    // 4 分钟后命中 system 前缀（不同的末条消息），刷新 TTL
    run(&cache, &cc_body(&[], "b"), T0 + 4 * 60 * 1000);
    // 距首次写入 8 分钟、距刷新 4 分钟：仍命中
    let p = run(&cache, &cc_body(&[], "c"), T0 + 8 * 60 * 1000);
    assert!(p.read > 0);
}

#[test]
fn one_hour_tier_split() {
    let cache = BreakpointCache::new(1, None);
    let body = json!({"model":"m",
            "system":[{"type":"text","text":long("sys", 300),"cache_control":{"type":"ephemeral","ttl":"1h"}}],
            "messages":[{"role":"user","content":[{"type":"text","text":long("q", 50),"cache_control":{"type":"ephemeral"}}]}]});
    let p = run(&cache, &body, T0);
    assert!(p.creation_1h > 0 && p.creation_5m > 0);
    assert_eq!(p.creation_1h + p.creation_5m, p.total);
}

#[test]
fn moving_breakpoint_does_not_change_hash() {
    let a = json!({"model":"m","messages":[{"role":"user","content":[{"type":"text","text":"x","cache_control":{"type":"ephemeral"}}]}]});
    let b =
        json!({"model":"m","messages":[{"role":"user","content":[{"type":"text","text":"x"}]}]});
    assert_eq!(
        build_profile(&a, "t", "m").blocks[0].hash,
        build_profile(&b, "t", "m").blocks[0].hash
    );
}

#[test]
fn model_partitions_cache() {
    let body = cc_body(&[], "hello");
    assert_ne!(
        build_profile(&body, "t", "claude-opus-5-5").blocks[0].hash,
        build_profile(&body, "t", "claude-sonnet-5").blocks[0].hash
    );
}

#[test]
fn tenant_partitions_cache() {
    // 评审意见：缓存按 API Key 隔离，B 不能通过 cache_read 探测 A 发过的前缀
    let cache = BreakpointCache::new(1, None);
    let body = cc_body(&[], "hello");
    let a = build_profile(&body, "key:1", "claude-opus-5.5");
    let pa = cache.plan_at(&a, T0);
    cache.commit_at(&pa.pending, T0);
    let b = build_profile(&body, "key:2", "claude-opus-5.5");
    assert_eq!(cache.plan_at(&b, T0 + 1000).read, 0, "其他 Key 不命中");
    assert!(cache.plan_at(&a, T0 + 1000).read > 0, "同一 Key 命中");
}

#[test]
fn nested_cache_control_in_schema_is_content_not_breakpoint() {
    // 评审意见：input_schema 里名为 cache_control 的属性不是断点
    let schema = json!({"type":"object","properties":{"cache_control":{"type":"string"}}});
    let body = json!({"model":"m",
            "tools":[{"name":"t","description":"d","input_schema":schema}],
            "messages":[{"role":"user","content":"hi"}]});
    assert!(!has_cache_control(&body));
    let mut injected = body.clone();
    ensure_auto_cache_control(&mut injected);
    assert_eq!(injected["cache_control"]["type"], "ephemeral");

    // 嵌套同名键参与哈希：schema 不同则前缀不同
    let other = json!({"model":"m",
            "tools":[{"name":"t","description":"d","input_schema":{"type":"object","properties":{"cache_control":{"type":"number"}}}}],
            "messages":[{"role":"user","content":"hi"}]});
    assert_ne!(
        build_profile(&body, "t", "m").blocks[0].hash,
        build_profile(&other, "t", "m").blocks[0].hash
    );
}

#[test]
fn object_keys_are_escaped_in_canonical_form() {
    // CR：键 "a:1,b" 与两个键 a、b 不能规范化成同一串
    let two_keys = json!({"type":"tool_use","id":"x","name":"n","input":{"a":1,"b":2}});
    let one_key = json!({"type":"tool_use","id":"x","name":"n","input":{"a:1,b":2}});
    assert_ne!(canonical_block(&two_keys), canonical_block(&one_key));
}

#[test]
fn deferred_tools_do_not_enter_top_level_prefix() {
    // CR：defer_loading=true 的工具不进顶层前缀；中途新增延迟工具不应使旧前缀失效
    let cache = BreakpointCache::new(1, None);
    let tool = |name: &str, deferred: bool| {
        let mut t = json!({"name":name,"description":"d","input_schema":{"type":"object"}});
        if deferred {
            t["defer_loading"] = json!(true);
        }
        t
    };
    let mut b1 = cc_body(&[], "hello");
    b1["tools"] = json!([tool("Read", false)]);
    let p1 = run(&cache, &b1, T0);
    assert_eq!(p1.read, 0);

    // 次轮：追加一个延迟加载工具，其余前缀不变
    let mut b2 = cc_body(&[("hello", "hi there")], "next question");
    b2["tools"] = json!([tool("Read", false), tool("mcp__x__search", true)]);
    let p2 = run(&cache, &b2, T0 + 1000);
    assert!(p2.read >= p1.total, "新增延迟工具后上一轮前缀仍应命中");

    // 对照：追加的是非延迟工具则必须破坏前缀
    let mut b3 = cc_body(&[("hello", "hi there")], "next question");
    b3["tools"] = json!([tool("Read", false), tool("Write", false)]);
    let p3 = cache.plan_at(&build_profile(&b3, "t", "claude-opus-5-5"), T0 + 2000);
    assert_eq!(p3.read, 0, "非延迟工具变更应使前缀失效");
}

#[test]
fn referenced_deferred_tool_definition_is_part_of_the_reference_block_key() {
    let build = |desc: &str, referenced: bool| {
        let mut ref_content = vec![json!({"type":"text","text":"loaded"})];
        if referenced {
            ref_content.push(json!({"type":"tool_reference","tool_name":"mcp__x__search"}));
        }
        let body = json!({
            "model": "claude-opus-5-5",
            "tools": [
                {"name":"Read","description":"d","input_schema":{"type":"object"}},
                {"name":"mcp__x__search","description":desc,"defer_loading":true,
                 "input_schema":{"type":"object"}}
            ],
            "messages": [
                {"role":"user","content":[{"type":"text","text":"hi"}]},
                {"role":"user","content":[
                    {"type":"tool_result","tool_use_id":"t1","content":ref_content}
                ]}
            ],
        });
        build_profile(&body, "t", "claude-opus-5-5")
    };
    let hashes = |p: &CacheProfile| p.blocks.iter().map(|b| b.hash).collect::<Vec<_>>();

    // 被引用的延迟工具改了描述：引用块（最后一段）哈希必须变，之前的段不变
    let (a, b) = (build("v1", true), build("v2", true));
    let (ha, hb) = (hashes(&a), hashes(&b));
    assert_eq!(ha.len(), hb.len());
    let last = ha.len() - 1;
    assert_eq!(ha[..last], hb[..last]);
    assert_ne!(ha[last], hb[last], "引用处必须带上延迟工具定义");

    // 没被引用的延迟工具改动：不影响任何段（Tool Search 契约）
    assert_eq!(hashes(&build("v1", false)), hashes(&build("v2", false)));
}

#[test]
fn min_cacheable_tokens_per_model() {
    assert_eq!(min_cacheable_tokens("claude-opus-5.5"), 512);
    assert_eq!(min_cacheable_tokens("claude-fable-5"), 512);
    assert_eq!(min_cacheable_tokens("claude-fable-5.1"), 512);
    assert_eq!(min_cacheable_tokens("claude-fable-5.2"), 512);
    assert_eq!(min_cacheable_tokens("claude-opus-4.7"), 2048);
    assert_eq!(min_cacheable_tokens("claude-opus-4.6"), 4096);
    assert_eq!(min_cacheable_tokens("claude-haiku-4.5"), 4096);
    assert_eq!(min_cacheable_tokens("claude-sonnet-4.6"), 1024);
    assert_eq!(min_cacheable_tokens("deepseek-3.2"), 1024);
}

#[test]
fn per_model_min_applies_without_override() {
    // ~2400 token 前缀：Opus 5.5（512）可缓存，Haiku 4.5（4096）不可缓存
    let cache = BreakpointCache::new(0, None);
    let body = cc_body(&[], "hello");
    let opus = cache.plan_at(&build_profile(&body, "t", "claude-opus-5.5"), T0);
    assert!(opus.creation_5m > 0);
    let haiku = cache.plan_at(&build_profile(&body, "t", "claude-haiku-4.5"), T0);
    assert_eq!(haiku.creation_5m, 0);
    // 显式覆盖优先于按模型取值
    let forced = BreakpointCache::new(1, None);
    assert!(
        forced
            .plan_at(&build_profile(&body, "t", "claude-haiku-4.5"), T0)
            .creation_5m
            > 0
    );
}

#[test]
fn top_level_cache_control_marks_last_block() {
    let body = json!({"model":"m","cache_control":{"type":"ephemeral"},
            "messages":[{"role":"user","content":"a"},{"role":"assistant","content":"b"},{"role":"user","content":"c"}]});
    let p = build_profile(&body, "t", "m");
    assert_eq!(p.blocks.last().unwrap().breakpoint, Some(Tier::FiveM));
    assert!(
        p.blocks[..p.blocks.len() - 1]
            .iter()
            .all(|b| b.breakpoint.is_none())
    );
}

#[test]
fn auto_cache_control_injected_only_when_absent() {
    let mut plain = json!({"model":"m","messages":[{"role":"user","content":"hi"}]});
    ensure_auto_cache_control(&mut plain);
    assert_eq!(plain["cache_control"]["type"], "ephemeral");

    let mut explicit = json!({"model":"m","messages":[{"role":"user","content":[
            {"type":"text","text":"hi","cache_control":{"type":"ephemeral","ttl":"1h"}}]}]});
    ensure_auto_cache_control(&mut explicit);
    assert!(explicit.get("cache_control").is_none());
}

#[test]
fn lookback_window_limits_hits() {
    let cache = BreakpointCache::new(1, None);
    // 首轮：单条消息带断点
    let mut msgs = vec![
        json!({"role":"user","content":[{"type":"text","text":long("w", 50),"cache_control":{"type":"ephemeral"}}]}),
    ];
    let p1 = run(&cache, &json!({"model":"m","messages":msgs.clone()}), T0);
    assert!(p1.creation_5m > 0);
    // 去掉旧断点，追加 25 个 block，只在末尾打断点 → 旧条目超出 20 block 回看窗口
    msgs[0] = json!({"role":"user","content":[{"type":"text","text":long("w", 50)}]});
    for i in 0..25 {
        let role = if i % 2 == 0 { "assistant" } else { "user" };
        msgs.push(json!({"role":role,"content":[{"type":"text","text":format!("t{i}")}]}));
    }
    let last = msgs.len() - 1;
    msgs[last]["content"][0]["cache_control"] = json!({"type":"ephemeral"});
    let p2 = run(&cache, &json!({"model":"m","messages":msgs}), T0 + 1000);
    assert_eq!(p2.read, 0);
}

#[test]
fn plan_without_commit_does_not_write() {
    let cache = BreakpointCache::new(1, None);
    let profile = build_profile(&cc_body(&[], "hello"), "t", "m");
    let p = cache.plan_at(&profile, T0);
    assert!(!p.pending.entries.is_empty());
    assert_eq!(cache.len(), 0);
}

#[test]
fn usage_for_keeps_invariants() {
    let plan = CachePlan {
        read: 800,
        creation_5m: 150,
        creation_1h: 0,
        total: 1000,
        ..Default::default()
    };
    let u = plan.usage_for(1000);
    assert_eq!(u.cache_read_input_tokens, 800);
    assert_eq!(u.cache_creation_input_tokens, 150);
    assert_eq!(u.input_tokens, 50);
    let scaled = plan.usage_for(2000);
    assert_eq!(scaled.total_input_tokens(), 2000);
    assert_eq!(scaled.cache_read_input_tokens, 1600);
}

#[test]
fn snapshot_roundtrip() {
    let dir = std::env::temp_dir().join(format!("kiro-pc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("prompt_cache.json");
    let _ = std::fs::remove_file(&path);
    {
        let cache = BreakpointCache::new(1024, Some(path.clone()));
        let profile = build_profile(&cc_body(&[], "hello"), "t", "claude-opus-5-5");
        let plan = cache.plan(&profile);
        cache.commit(&plan.pending);
        cache.save_snapshot();
    }
    let cache = BreakpointCache::new(1024, Some(path.clone()));
    assert!(cache.len() > 0, "重启后从快照恢复");
    let p = cache.plan(&build_profile(
        &cc_body(&[("hello", "hi")], "x"),
        "t",
        "claude-opus-5-5",
    ));
    assert!(p.read > 0);
    let _ = std::fs::remove_dir_all(&dir);
}
