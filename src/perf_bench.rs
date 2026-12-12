//! Release 性能基准测试套件（Before / After 同口径对比）。
//!
//! 运行方式：
//! `cargo test --release perf_bench::run_all_benchmarks -- --ignored --nocapture`

use std::collections::HashMap;
use std::time::Instant;

use chrono::{Duration as ChronoDuration, Utc};
use serde_json::json;

use crate::anthropic::types::{Message, SystemMessage, Tool};
use crate::cache::breakpoint::{BreakpointCache, build_profile};
use crate::cache::fingerprint::FingerprintTracker;
use crate::kiro::model::credentials::KiroCredentials;
use crate::kiro::parser::crc::crc32;
use crate::kiro::parser::decoder::EventStreamDecoder;
use crate::kiro::provider::KiroProvider;
use crate::log_capture::{LogCapture, LogEntry};
use crate::model::api_key::ApiKeyManager;
use crate::model::geo::GeoResolver;
use crate::model::throttle_log::ThrottleLogStore;
use crate::model::usage::{RecordOptions, UsageFilter, UsageTracker};
use crate::openai::sse::SseParser;
use crate::token;

/// 构造真实的 Claude Code 多轮上下文（50 轮、约 60K–100K tokens、含 15 个 tools + system + tool_use/result + cache_control）
fn build_realistic_cc_payload(
    turns: usize,
) -> (
    serde_json::Value,
    Vec<SystemMessage>,
    Vec<Message>,
    Vec<Tool>,
) {
    let sys_text = "You are Claude Code, an interactive CLI coding agent. ".repeat(180);
    let system = vec![SystemMessage {
        text: sys_text.clone(),
    }];

    let mut tools_typed = Vec::new();
    let mut tools_json = Vec::new();
    for i in 0..15 {
        let mut schema = HashMap::new();
        schema.insert("type".to_string(), json!("object"));
        schema.insert(
            "properties".to_string(),
            json!({
                "file_path": { "type": "string", "description": "Absolute path to the target source file in the repository" },
                "offset": { "type": "integer", "description": "Line number to start reading from" },
                "limit": { "type": "integer", "description": "Maximum number of lines to read" },
                "pattern": { "type": "string", "description": "Optional regex filter pattern for matching lines" }
            }),
        );
        schema.insert("required".to_string(), json!(["file_path"]));
        let desc = format!(
            "Tool #{i}: Inspect, search, edit, or validate workspace files and build artifacts safely. {}",
            "Ensure strict adherence to formatting and error handling guidelines. ".repeat(6)
        );
        tools_typed.push(Tool {
            tool_type: None,
            name: format!("WorkspaceTool{i}"),
            description: desc.clone(),
            input_schema: schema.clone(),
            max_uses: None,
            defer_loading: None,
        });
        tools_json.push(json!({
            "name": format!("WorkspaceTool{i}"),
            "description": desc,
            "input_schema": schema,
        }));
    }

    let mut messages_typed = Vec::new();
    let mut messages_json = Vec::new();
    let code_snippet = "fn process_frame(buf: &[u8]) -> Result<usize, Error> {\n    let mut sum = 0usize;\n    for b in buf { sum = sum.wrapping_add(*b as usize); }\n    Ok(sum)\n}\n".repeat(12);

    for t in 0..turns {
        let user_content = json!([{
            "type": "text",
            "text": format!("Turn {t}: Please inspect module_{t}.rs and explain any race condition or memory copy overhead in detail.\n{}", code_snippet)
        }]);
        messages_typed.push(Message {
            role: "user".into(),
            content: user_content.clone(),
        });
        messages_json.push(json!({ "role": "user", "content": user_content }));

        let assistant_content = json!([
            {
                "type": "text",
                "text": format!("Analyzing module_{t}.rs... Found potential lock contention and redundant buffer clones.")
            },
            {
                "type": "tool_use",
                "id": format!("toolu_{t:04}"),
                "name": format!("WorkspaceTool{}", t % 15),
                "input": { "file_path": format!("/workspace/src/module_{t}.rs"), "offset": 1, "limit": 200 }
            }
        ]);
        messages_typed.push(Message {
            role: "assistant".into(),
            content: assistant_content.clone(),
        });
        messages_json.push(json!({ "role": "assistant", "content": assistant_content }));

        let tool_result_content = json!([{
            "type": "tool_result",
            "tool_use_id": format!("toolu_{t:04}"),
            "content": format!("// file module_{t}.rs\n{}", code_snippet)
        }]);
        messages_typed.push(Message {
            role: "user".into(),
            content: tool_result_content.clone(),
        });
        messages_json.push(json!({ "role": "user", "content": tool_result_content }));
    }

    // 最后一条带 cache_control 断点
    let last_user_json = json!([{
        "type": "text",
        "text": "Now summarize the root causes and propose a concrete patch.",
        "cache_control": { "type": "ephemeral" }
    }]);
    messages_typed.push(Message {
        role: "user".into(),
        content: last_user_json.clone(),
    });
    messages_json.push(json!({ "role": "user", "content": last_user_json }));

    let raw_body = json!({
        "model": "claude-opus-4-6",
        "max_tokens": 8192,
        "stream": true,
        "system": [{ "type": "text", "text": sys_text, "cache_control": { "type": "ephemeral" } }],
        "tools": tools_json,
        "messages": messages_json,
    });

    (raw_body, system, messages_typed, tools_typed)
}

/// 构造一个真实的 AWS EventStream assistantResponseEvent 二进制帧
pub(crate) fn build_event_stream_frame(event_type: &str, payload: &[u8]) -> Vec<u8> {
    build_typed_event_stream_frame("event", ":event-type", event_type, payload)
}

pub(crate) fn build_typed_event_stream_frame(
    message_type: &str,
    type_header: &str,
    type_value: &str,
    payload: &[u8],
) -> Vec<u8> {
    let mut headers = Vec::new();
    let write_str_header = |buf: &mut Vec<u8>, name: &str, val: &str| {
        buf.push(name.len() as u8);
        buf.extend_from_slice(name.as_bytes());
        buf.push(7u8); // String type
        buf.extend_from_slice(&(val.len() as u16).to_be_bytes());
        buf.extend_from_slice(val.as_bytes());
    };
    write_str_header(&mut headers, ":message-type", message_type);
    write_str_header(&mut headers, type_header, type_value);
    write_str_header(&mut headers, ":content-type", "application/json");

    let header_len = headers.len() as u32;
    let total_len = 12 + header_len + payload.len() as u32 + 4;
    let mut frame = Vec::with_capacity(total_len as usize);
    frame.extend_from_slice(&total_len.to_be_bytes());
    frame.extend_from_slice(&header_len.to_be_bytes());
    let prelude_crc = crc32(&frame[0..8]);
    frame.extend_from_slice(&prelude_crc.to_be_bytes());
    frame.extend_from_slice(&headers);
    frame.extend_from_slice(payload);
    let msg_crc = crc32(&frame);
    frame.extend_from_slice(&msg_crc.to_be_bytes());
    frame
}

#[test]
#[ignore]
fn run_all_benchmarks() {
    // 预热 tiktoken BPE
    let _ = token::count_tokens("warmup");

    println!("\n================ KIRO2CC-PROXY PERFORMANCE BENCHMARKS ================");

    // ---------- Bench 1: 代理入口预处理热路径 (Token BPE + BreakpointCache + 冗余 fp_profile) ----------
    {
        let (raw_body, system, messages, tools) = build_realistic_cc_payload(25);
        let cache = BreakpointCache::new(512, None);
        // 第 1 轮热身（写入缓存），模拟多轮后续请求（典型缓存命中场景）
        let p0 = build_profile(&raw_body, "key:1", "claude-opus-4.6");
        let plan0 = cache.plan(&p0);
        cache.commit(&plan0.pending);

        let iterations = 10;
        let t0 = Instant::now();
        let mut checksum = 0u64;
        for _ in 0..iterations {
            // 原版 post_messages_inner 流式请求必做 3 件 CPU 大户：
            // 1) BreakpointCache::build_profile + plan
            let prof = build_profile(&raw_body, "key:1", "claude-opus-4.6");
            let plan = cache.plan(&prof);
            checksum += plan.read as u64;
            // 2) 原版流式请求同步白算 fp_profile（优化后流式分支会移除此步骤，这里先分开打印）
            let fp = FingerprintTracker::build_profile_with_tools(
                Some(&system),
                &messages,
                Some(&tools),
            );
            checksum += fp.len() as u64;
            // 3) count_prefix_tokens + last_msg
            let prior = &messages[..messages.len() - 1];
            let prefix = token::count_prefix_tokens(Some(&system), prior, Some(&tools));
            checksum += prefix;
        }
        let elapsed_all = t0.elapsed();

        // 单独测纯 token + breakpoint（不含死代码 fp_profile，便于对比每项收益）
        let t1 = Instant::now();
        for _ in 0..iterations {
            let prof = build_profile(&raw_body, "key:1", "claude-opus-4.6");
            let plan = cache.plan(&prof);
            checksum += plan.read as u64;
            let prior = &messages[..messages.len() - 1];
            let prefix = token::count_prefix_tokens(Some(&system), prior, Some(&tools));
            checksum += prefix;
        }
        let elapsed_no_fp = t1.elapsed();

        println!(
            "[Bench 1a] Entry Preprocess (Breakpoint + dead FP + Prefix BPE) x{iterations}: {:.2} ms ({:.2} ms/req) [sum={}]",
            elapsed_all.as_secs_f64() * 1000.0,
            elapsed_all.as_secs_f64() * 1000.0 / iterations as f64,
            checksum
        );
        println!(
            "[Bench 1b] Entry Preprocess (Breakpoint + Prefix BPE, no FP)   x{iterations}: {:.2} ms ({:.2} ms/req)",
            elapsed_no_fp.as_secs_f64() * 1000.0,
            elapsed_no_fp.as_secs_f64() * 1000.0 / iterations as f64,
        );
    }

    // ---------- Bench 2: KiroProvider 请求体 4 次 DOM 解析 + 重序列化 ----------
    {
        let mut history = Vec::new();
        let big_text = "fn example() { println!(\"hello world\"); }\n".repeat(400);
        for i in 0..40 {
            history.push(json!({
                "userInputMessage": {
                    "content": format!("msg {i}: {big_text}"),
                    "modelId": "claude-opus-4.6",
                    "origin": "AI_EDITOR"
                }
            }));
        }
        let kiro_body = serde_json::to_string(&json!({
            "profileArn": "arn:aws:codewhisperer:us-east-1:000000000000:profile/OLD",
            "conversationState": {
                "conversationId": "conv-1234",
                "agentContinuationId": "cont-5678",
                "agentTaskType": "vibe",
                "currentMessage": {
                    "userInputMessage": {
                        "content": "final prompt",
                        "modelId": "claude-opus-4.6",
                        "origin": "AI_EDITOR"
                    }
                },
                "history": history
            },
            "additionalModelRequestFields": {
                "thinking": { "type": "adaptive" }
            }
        }))
        .unwrap();
        let body_kb = kiro_body.len() as f64 / 1024.0;
        let creds = KiroCredentials {
            profile_arn: Some("arn:aws:codewhisperer:us-east-1:111111111111:profile/NEW".into()),
            thinking_adaptive: true,
            ..Default::default()
        };

        let iterations = 20;
        let t0 = Instant::now();
        let mut out_len = 0usize;
        for _ in 0..iterations {
            let m = KiroProvider::extract_model_from_request(&kiro_body);
            let c = KiroProvider::extract_continuation_id_from_request(&kiro_body);
            let rewritten = KiroProvider::rewrite_request_body(&kiro_body, &creds, true, false);
            let mode = KiroProvider::extract_agent_task_type_from_request(&rewritten);
            out_len +=
                rewritten.len() + mode.len() + m.map_or(0, |s| s.len()) + c.map_or(0, |s| s.len());
        }
        let elapsed = t0.elapsed();
        println!(
            "[Bench 2a] KiroProvider 4x API calls ({body_kb:.0} KB) x{iterations}: {:.2} ms ({:.2} ms/req) [out={out_len}]",
            elapsed.as_secs_f64() * 1000.0,
            elapsed.as_secs_f64() * 1000.0 / iterations as f64,
        );

        // 优化后生产热路径：一次早停 SIMD 顶层切片扫描 + 单次拷贝重写（跳过解析 multi-MB history）
        let t_opt = Instant::now();
        let mut opt_len = 0usize;
        for _ in 0..iterations {
            let (m, c, mode) = KiroProvider::extract_request_meta(&kiro_body);
            let rewritten = KiroProvider::rewrite_request_body(&kiro_body, &creds, true, false);
            opt_len +=
                rewritten.len() + mode.len() + m.map_or(0, |s| s.len()) + c.map_or(0, |s| s.len());
        }
        let elapsed_opt = t_opt.elapsed();
        println!(
            "[Bench 2b] KiroProvider Production Path (SIMD extract_meta + slice rewrite, {body_kb:.0} KB) x{iterations}: {:.2} ms ({:.2} ms/req) [out={opt_len}]",
            elapsed_opt.as_secs_f64() * 1000.0,
            elapsed_opt.as_secs_f64() * 1000.0 / iterations as f64,
        );
    }

    // ---------- Bench 3: AWS EventStream 二进制解码器 ----------
    {
        let payload =
            br#"{"content":"Here is a streaming token chunk with realistic JSON payload text."}"#;
        let one_frame = build_event_stream_frame("assistantResponseEvent", payload);
        let frame_count = 20_000;
        let mut stream_bytes = Vec::with_capacity(one_frame.len() * frame_count);
        for _ in 0..frame_count {
            stream_bytes.extend_from_slice(&one_frame);
        }

        let t0 = Instant::now();
        let mut decoder = EventStreamDecoder::new();
        let mut decoded = 0usize;
        for chunk in stream_bytes.chunks(4096) {
            for res in decoder.decode_chunk(chunk) {
                let frame = res.unwrap();
                decoded += frame.payload.len();
            }
        }
        let elapsed = t0.elapsed();
        let fps = frame_count as f64 / elapsed.as_secs_f64();
        println!(
            "[Bench 3]  EventStreamDecoder ({frame_count} frames): {:.2} ms ({:.0} frames/s) [bytes={decoded}]",
            elapsed.as_secs_f64() * 1000.0,
            fps,
        );
    }

    // ---------- Bench 4: OpenAI SseParser 批量解析 ----------
    {
        let mut sse_chunk = Vec::new();
        let frames = 500;
        for i in 0..frames {
            let line = format!(
                "event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":\"token_{i} \"}}}}\n\n"
            );
            sse_chunk.extend_from_slice(line.as_bytes());
        }
        let iterations = 40;
        let t0 = Instant::now();
        let mut total_items = 0usize;
        for _ in 0..iterations {
            let mut parser = SseParser::new();
            let items = parser.push(&sse_chunk);
            total_items += items.len();
        }
        let elapsed = t0.elapsed();
        println!(
            "[Bench 4]  OpenAI SseParser ({frames} frames/chunk) x{iterations}: {:.2} ms ({:.2} ms/chunk) [items={total_items}]",
            elapsed.as_secs_f64() * 1000.0,
            elapsed.as_secs_f64() * 1000.0 / iterations as f64,
        );
    }

    // Hold total bytes and frame count constant while varying transport fragmentation.
    {
        let frame = format!(
            "event: content_block_delta\ndata: {}\r\n\r\n",
            json!({
                "delta": {"type":"text_delta", "text":"a".repeat(1024 * 1024)}
            })
        );
        let iterations = 32;
        for chunk_size in [64, 4096] {
            let start = Instant::now();
            let mut parsed = 0;
            for _ in 0..iterations {
                let mut parser = SseParser::new();
                for chunk in frame.as_bytes().chunks(chunk_size) {
                    parsed += parser.push(chunk).len();
                }
            }
            assert_eq!(parsed, iterations);
            println!(
                "[Bench 4b] SSE {chunk_size} B/chunk, {} bytes x{iterations}: {:.2} ms",
                frame.len(),
                start.elapsed().as_secs_f64() * 1000.0
            );
        }
    }

    // ---------- Bench 5: UsageTracker 写入裁剪 + 日期分页查询 ----------
    {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let dir = std::env::temp_dir().join(format!("k2cc_bench_usage_{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let tracker = UsageTracker::load(dir.join("usage.json")).unwrap();

            // 预填充 2,000 条（测试构建 MAX_RECORDS_PER_KEY=2000，模拟满水位！跨 5 个 key 共 10,000 条）
            let t_fill = Instant::now();
            for i in 0..10_000usize {
                let key_id = (i % 5) as u32 + 1;
                let cred_id = (i % 4) as u64 + 1;
                tracker.record(
                    key_id,
                    "claude-opus-4-6".to_string(),
                    1500,
                    300,
                    RecordOptions {
                        credential_id: Some(cred_id),
                        client_ip: Some("1.2.3.4".into()),
                        credits_used: Some(0.05),
                        is_stream: Some(true),
                        protocol: Some("anthropic".into()),
                        ..Default::default()
                    },
                );
            }
            let fill_elapsed = t_fill.elapsed();

            // 满水位下再写入 2,000 条（触发每次超限裁剪）
            let t_prune = Instant::now();
            for i in 0..2_000usize {
                let key_id = (i % 5) as u32 + 1;
                let cred_id = (i % 4) as u64 + 1;
                tracker.record(
                    key_id,
                    "claude-opus-4-6".to_string(),
                    1500,
                    300,
                    RecordOptions {
                        credential_id: Some(cred_id),
                        client_ip: Some("1.2.3.4".into()),
                        credits_used: Some(0.05),
                        is_stream: Some(true),
                        protocol: Some("anthropic".into()),
                        ..Default::default()
                    },
                );
            }
            let prune_elapsed = t_prune.elapsed();

            // 日期区间分页查询（取第 1 页 50 条，重复 50 次）
            let today = (Utc::now() + ChronoDuration::hours(8)).format("%Y-%m-%d").to_string();
            let labels = HashMap::new();
            let t_page = Instant::now();
            let mut total_seen = 0usize;
            for _ in 0..50 {
                let page = tracker.get_records_paged_by_date_range_filtered(
                    &today,
                    &today,
                    1,
                    50,
                    &labels,
                    UsageFilter::default(),
                );
                total_seen += page.records.len();
            }
            let page_elapsed = t_page.elapsed();

            println!(
                "[Bench 5a] UsageTracker fill 10,000 records (5 keys): {:.2} ms",
                fill_elapsed.as_secs_f64() * 1000.0
            );
            println!(
                "[Bench 5b] UsageTracker record+prune 2,000 records at cap: {:.2} ms ({:.3} ms/rec)",
                prune_elapsed.as_secs_f64() * 1000.0,
                prune_elapsed.as_secs_f64() * 1000.0 / 2000.0,
            );
            println!(
                "[Bench 5c] UsageTracker paginate_records_in_range x50 (10k rows -> 50): {:.2} ms ({:.2} ms/query) [seen={total_seen}]",
                page_elapsed.as_secs_f64() * 1000.0,
                page_elapsed.as_secs_f64() * 1000.0 / 50.0,
            );

            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    // ---------- Bench 6: ApiKeyManager 稳态认证与首次激活 (500 keys) ----------
    {
        let dir = std::env::temp_dir().join(format!("k2cc_bench_keys_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mgr = ApiKeyManager::load(dir.join("api_keys.json")).unwrap();
        let mut last_key = String::new();
        let mut last_id = 0u32;
        for i in 0..500 {
            let k = mgr
                .create(format!("key-{i}"), None, None, None, None, None)
                .unwrap();
            last_key = k.key;
            last_id = k.id;
        }
        let iterations = 50_000;
        let t0 = Instant::now();
        let mut ok_count = 0usize;
        for _ in 0..iterations {
            if let crate::model::api_key::ApiKeyAuthResult::Valid {
                id,
                needs_activation,
                ..
            } = mgr.authenticate(&last_key)
            {
                if needs_activation {
                    let _ = mgr.activate_key(id);
                }
                ok_count += 1;
            }
        }
        let elapsed = t0.elapsed();
        assert_eq!(ok_count, iterations);
        println!(
            "[Bench 6a]  ApiKeyManager steady-state auth (500 keys) x{iterations}: {:.2} ms ({:.2} us/req) [ok={ok_count}, id={last_id}]",
            elapsed.as_secs_f64() * 1000.0,
            elapsed.as_secs_f64() * 1_000_000.0 / iterations as f64,
        );
        let pending: Vec<_> = (0..16)
            .map(|i| {
                mgr.create(format!("pending-{i}"), None, None, None, Some(7.0), None)
                    .unwrap()
            })
            .collect();
        let start = Instant::now();
        let mut activated = 0;
        for key in &pending {
            if let crate::model::api_key::ApiKeyAuthResult::Valid {
                id,
                needs_activation: true,
                ..
            } = mgr.authenticate(&key.key)
            {
                mgr.activate_key(id).unwrap();
                activated += 1;
            }
        }
        let elapsed = start.elapsed();
        assert_eq!(activated, pending.len());
        for key in pending {
            assert!(matches!(
                mgr.authenticate(&key.key),
                crate::model::api_key::ApiKeyAuthResult::Valid {
                    needs_activation: false,
                    ..
                }
            ));
        }
        println!(
            "[Bench 6b] ApiKeyManager first activation x{activated}: {:.2} ms",
            elapsed.as_secs_f64() * 1000.0
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---------- Bench 7: LogCapture::snapshot (50,000 entries STW 锁时间) ----------
    {
        let capture = LogCapture::new(50_000);
        for i in 0..50_000 {
            capture.push_for_test(LogEntry {
                timestamp: "2026-12-11T09:00:00.000Z".into(),
                level: "INFO",
                target: "kiro2cc_proxy::anthropic::handlers::post_messages",
                message: format!("Received POST /v1/messages request model=claude-opus-4-6 req={i} latency_ms=1234"),
            });
        }
        let iterations = 10;
        let t0 = Instant::now();
        let mut total = 0usize;
        for _ in 0..iterations {
            let snap = capture.snapshot();
            total += snap.len();
        }
        let elapsed = t0.elapsed();
        println!(
            "[Bench 7]  LogCapture::snapshot (50k entries) x{iterations}: {:.2} ms ({:.2} ms/snap) [total={total}]",
            elapsed.as_secs_f64() * 1000.0,
            elapsed.as_secs_f64() * 1000.0 / iterations as f64,
        );
    }

    // ---------- Bench 8: ThrottleLogStore 200 creds x 10k events + GeoResolver 准确性与速度 ----------
    {
        let store = ThrottleLogStore::empty(std::env::temp_dir().join("bench_throttle_dummy.json"));
        for i in 0..10_000usize {
            store.record(
                (i % 200) as u64 + 1,
                "messages",
                429,
                "rate limit exceeded",
                Some("q"),
            );
        }
        let since = Utc::now() - ChronoDuration::days(7);
        let iterations = 20;
        let t0 = Instant::now();
        let mut sum = 0usize;
        for _ in 0..iterations {
            for cid in 1..=200u64 {
                sum += store.count_within(cid, since);
            }
        }
        let elapsed = t0.elapsed();
        println!(
            "[Bench 8a] ThrottleLogStore 200x count_within (10k events) x{iterations}: {:.2} ms ({:.2} ms/poll) [sum={sum}]",
            elapsed.as_secs_f64() * 1000.0,
            elapsed.as_secs_f64() * 1000.0 / iterations as f64,
        );

        let t_all = Instant::now();
        let mut sum_all = 0usize;
        for _ in 0..iterations {
            let map = store.counts_within_all(since);
            for cid in 1..=200u64 {
                sum_all += map.get(&cid).copied().unwrap_or(0);
            }
        }
        let elapsed_all = t_all.elapsed();
        println!(
            "[Bench 8a-opt] ThrottleLogStore counts_within_all (10k events) x{iterations}: {:.2} ms ({:.2} ms/poll) [sum={sum_all}]",
            elapsed_all.as_secs_f64() * 1000.0,
            elapsed_all.as_secs_f64() * 1000.0 / iterations as f64,
        );

        let dir = std::env::temp_dir().join(format!("k2cc_bench_geo_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let geo = GeoResolver::new(&dir).unwrap();
        // 抽样测试公网 IP 命中率（复现 ip2region 0.1.0 漏查 Bug）与吞吐
        let ips: Vec<String> = (1..=200u8)
            .flat_map(|b| (0..5u8).map(move |c| format!("114.{b}.{c}.1")))
            .collect();
        let t1 = Instant::now();
        let mut hits = 0usize;
        for _ in 0..100 {
            for ip in &ips {
                if geo.resolve(ip).is_some() {
                    hits += 1;
                }
            }
        }
        let geo_elapsed = t1.elapsed();
        println!(
            "[Bench 8b] GeoResolver (100k lookups on 114.x public IPs): {:.2} ms ({:.2} us/lookup) hit_rate={:.1}% ({}/{})",
            geo_elapsed.as_secs_f64() * 1000.0,
            geo_elapsed.as_secs_f64() * 1_000_000.0 / (ips.len() * 100) as f64,
            hits as f64 / (ips.len() * 100) as f64 * 100.0,
            hits / 100,
            ips.len(),
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    println!("======================================================================\n");
}
