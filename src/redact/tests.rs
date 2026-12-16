use super::*;

const ALL: Scope = Scope {
    secrets: true,
    personal: true,
};
const KEY: &str = "sk-abcdefghijklmnopqrstuvwxyz0123";

fn engine() -> Engine {
    Engine::new([7u8; 32]).unwrap()
}

#[test]
fn placeholder_is_deterministic_and_keyed() {
    let a = engine().vault.placeholder("API_KEY", KEY);
    assert_eq!(a, engine().vault.placeholder("API_KEY", KEY));
    let other = Engine::new([8u8; 32]).unwrap();
    assert_ne!(a, other.vault.placeholder("API_KEY", KEY));
    assert!(a.starts_with("{{API_KEY_") && a.ends_with("}}") && a.len() <= MAX_PLACEHOLDER_LEN);
}

#[test]
fn mask_then_restore_roundtrip() {
    let e = engine();
    let text =
        format!("邮箱a.b@corp.io，key {KEY}，身份证11010519491231002X，卡4111111111111111。");
    let masked = e.mask_text(&text, ALL);
    for secret in [KEY, "a.b@corp.io", "11010519491231002X", "4111111111111111"] {
        assert!(!masked.contains(secret), "{secret} 未脱敏: {masked}");
    }
    assert_eq!(e.restore_text(&masked), text);
}

#[test]
fn scope_switches_are_independent() {
    let e = engine();
    let text = format!("a@corp.io {KEY}");
    let secrets = e.mask_text(
        &text,
        Scope {
            secrets: true,
            personal: false,
        },
    );
    assert!(secrets.contains("a@corp.io") && !secrets.contains(KEY));
    let personal = e.mask_text(
        &text,
        Scope {
            secrets: false,
            personal: true,
        },
    );
    assert!(!personal.contains("a@corp.io") && personal.contains(KEY));
    let off = Scope {
        secrets: false,
        personal: false,
    };
    assert!(matches!(e.mask_text(&text, off), Cow::Borrowed(_)));
}

#[test]
fn checksum_failures_are_not_masked() {
    let e = engine();
    for text in ["4111111111111112", "110105194912310021"] {
        assert_eq!(e.mask_text(text, ALL), text);
    }
}

#[test]
fn code_like_assignments_are_kept() {
    let e = engine();
    for text in [
        "token = manager.refresh()",
        "let token = tokenManager.refresh_token;",
        "max_tokens: 4096",
    ] {
        assert_eq!(e.mask_text(text, ALL), text);
    }
    let masked = e.mask_text("password=hunter2hunter2!", ALL);
    assert!(masked.starts_with("password={{SECRET_"));
}

#[test]
fn longer_hit_wins_on_same_start() {
    let e = engine();
    let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dBjftJeZ4CVPmB92K27uhbUJ";
    let text = format!("Authorization: Bearer {jwt}");
    let masked = e.mask_text(&text, ALL);
    assert_eq!(masked.matches("{{").count(), 1, "{masked}");
    assert!(!masked.contains("eyJ"));
}

#[test]
fn restore_ignores_unknown_and_handles_nested_braces() {
    let e = engine();
    let ph = e.vault.placeholder("API_KEY", KEY);
    assert_eq!(
        e.restore_text("{{API_KEY_zzzzzzzz}}"),
        "{{API_KEY_zzzzzzzz}}"
    );
    assert_eq!(e.restore_text(&format!("{{{{{ph}")), format!("{{{{{KEY}"));
    assert_eq!(e.restore_text("{{ no close"), "{{ no close");
}

use crate::anthropic::SseEvent;
use serde_json::json;

fn delta(index: i64, kind: &str, field: &str, v: &str) -> SseEvent {
    SseEvent::new(
        "content_block_delta",
        json!({"type":"content_block_delta","index":index,"delta":{"type":kind,(field):v}}),
    )
}

fn joined(events: &[SseEvent], field: &str) -> String {
    events
        .iter()
        .filter_map(|e| e.data["delta"][field].as_str())
        .collect()
}

#[test]
fn stream_restore_handles_every_split_point() {
    let e = Box::leak(Box::new(engine()));
    let ph = e.vault.placeholder("API_KEY", KEY);
    let text = format!("use {ph} now {{ and {{x");
    let mut r = StreamRestorer::new(e);
    let mut out = Vec::new();
    for ch in text.chars() {
        out.extend(r.process(vec![delta(0, "text_delta", "text", &ch.to_string())]));
    }
    out.extend(r.process(vec![SseEvent::new(
        "content_block_stop",
        json!({"type":"content_block_stop","index":0}),
    )]));
    assert_eq!(joined(&out, "text"), format!("use {KEY} now {{ and {{x"));
    assert_eq!(out.last().unwrap().event, "content_block_stop");
}

#[test]
fn tool_arguments_are_json_escaped() {
    let e = Box::leak(Box::new(engine()));
    let secret = "pa\"ss\nword";
    let ph = e.vault.placeholder("SECRET", secret);
    let json_text = format!(r#"{{"cmd":"echo {ph}"}}"#);
    let (a, b) = json_text.split_at(14);
    let mut r = StreamRestorer::new(e);
    let mut out = r.process(vec![delta(1, "input_json_delta", "partial_json", a)]);
    out.extend(r.process(vec![delta(1, "input_json_delta", "partial_json", b)]));
    let parsed: serde_json::Value = serde_json::from_str(&joined(&out, "partial_json")).unwrap();
    assert_eq!(parsed["cmd"], format!("echo {secret}"));
}

#[test]
fn request_masking_skips_signatures_and_images() {
    let e = engine();
    let mut req: crate::anthropic::types::MessagesRequest = serde_json::from_value(json!({
        "model": "claude-sonnet-4", "max_tokens": 10,
        "system": format!("key {KEY}"),
        "messages": [{"role": "user", "content": [
            {"type": "text", "text": format!("mail a@corp.io {KEY}")},
            {"type": "thinking", "thinking": "t", "signature": KEY},
            {"type": "image", "source": {"type": "base64", "data": KEY}},
            {"type": "tool_use", "id": "t1", "name": "bash",
             "input": {"cmd": format!("curl -H {KEY}")}}
        ]}]
    }))
    .unwrap();
    e.mask_messages_request(&mut req, ALL);
    let body = serde_json::to_string(&req.messages[0].content).unwrap();
    assert_eq!(
        body.matches(KEY).count(),
        2,
        "只应保留 signature 与 base64: {body}"
    );
    assert!(!body.contains("a@corp.io"));
    assert!(!req.system.as_ref().unwrap()[0].text.contains(KEY));
}

#[test]
fn restore_value_roundtrips_nested_response() {
    let e = engine();
    let ph = e.vault.placeholder("API_KEY", KEY);
    let mut v = json!([{"type":"text","text":ph.clone()},{"type":"tool_use","input":{"k":[ph]}}]);
    e.restore_value(&mut v);
    assert_eq!(v[0]["text"], KEY);
    assert_eq!(v[1]["input"]["k"][0], KEY);
}
