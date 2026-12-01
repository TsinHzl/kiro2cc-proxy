use super::*;

/// 每个测试用独立子目录，避免并行测试共享同一 temp 目录互删
fn temp_config_dir(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("kiro-admin-test-{}-{}", tag, std::process::id()))
}

#[test]
fn test_persist_suggestion_mode_roundtrip() {
    let dir = temp_config_dir("sugg");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.json");
    std::fs::write(&path, r#"{"host":"127.0.0.1","port":8080}"#).unwrap();

    persist_suggestion_mode(&path, true).unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(json["forwardSuggestionMode"], serde_json::Value::Bool(true));
    // 原有字段不被破坏
    assert_eq!(json["host"], "127.0.0.1");

    persist_suggestion_mode(&path, false).unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        json["forwardSuggestionMode"],
        serde_json::Value::Bool(false)
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn test_persist_client_token_passthrough_roundtrip() {
    let dir = temp_config_dir("ctp");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.json");
    std::fs::write(&path, r#"{"host":"127.0.0.1"}"#).unwrap();

    persist_client_token_passthrough(&path, true).unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        json["clientTokenPassthrough"],
        serde_json::Value::Bool(true)
    );
    assert_eq!(json["host"], "127.0.0.1");

    persist_client_token_passthrough(&path, false).unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        json["clientTokenPassthrough"],
        serde_json::Value::Bool(false)
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn test_persist_dump_kiro_body_roundtrip() {
    let dir = temp_config_dir("dkb");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.json");
    std::fs::write(&path, r#"{"host":"127.0.0.1"}"#).unwrap();

    persist_dump_kiro_body(&path, true).unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(json["dumpKiroBody"], serde_json::Value::Bool(true));
    assert_eq!(json["host"], "127.0.0.1");

    persist_dump_kiro_body(&path, false).unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(json["dumpKiroBody"], serde_json::Value::Bool(false));

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn test_persist_show_session_credits_roundtrip() {
    let dir = temp_config_dir("ssc");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.json");
    std::fs::write(&path, r#"{"host":"127.0.0.1"}"#).unwrap();

    persist_show_session_credits(&path, true).unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(json["showSessionCredits"], serde_json::Value::Bool(true));
    assert_eq!(json["host"], "127.0.0.1");

    persist_show_session_credits(&path, false).unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(json["showSessionCredits"], serde_json::Value::Bool(false));

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn test_persist_thinking_as_text_roundtrip() {
    let dir = temp_config_dir("tat");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.json");
    std::fs::write(&path, r#"{"host":"127.0.0.1"}"#).unwrap();

    persist_thinking_as_text(&path, true).unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(json["thinkingAsText"], serde_json::Value::Bool(true));
    assert_eq!(json["host"], "127.0.0.1");

    persist_thinking_as_text(&path, false).unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(json["thinkingAsText"], serde_json::Value::Bool(false));

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn test_persist_thinking_collapse_roundtrip() {
    let dir = temp_config_dir("tcl");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.json");
    std::fs::write(&path, r#"{"host":"127.0.0.1","thinkingAsText":true}"#).unwrap();

    persist_thinking_collapse(&path, true).unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(json["thinkingCollapse"], serde_json::Value::Bool(true));
    // 不得影响相邻字段
    assert_eq!(json["thinkingAsText"], serde_json::Value::Bool(true));
    assert_eq!(json["host"], "127.0.0.1");

    persist_thinking_collapse(&path, false).unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(json["thinkingCollapse"], serde_json::Value::Bool(false));

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn test_persist_debug_logs_roundtrip() {
    let dir = temp_config_dir("dbg");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.json");
    std::fs::write(&path, r#"{"host":"127.0.0.1"}"#).unwrap();

    persist_debug_logs(&path, true).unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(json["debugLogs"], serde_json::Value::Bool(true));
    assert_eq!(json["host"], "127.0.0.1");

    persist_debug_logs(&path, false).unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(json["debugLogs"], serde_json::Value::Bool(false));

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn test_persist_replaces_tmp_file_atomically() {
    let dir = temp_config_dir("tmp");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.json");
    std::fs::write(&path, r#"{"a":1}"#).unwrap();

    persist_config_field(&path, |json| {
        json["a"] = serde_json::json!(2);
    })
    .unwrap();

    // 原子替换后临时文件应不存在，目标文件内容为新值
    assert!(!path.with_extension("json.tmp").exists());
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(json["a"], serde_json::json!(2));

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn test_validate_proxy_url() {
    assert!(validate_proxy_url("").is_ok());
    assert!(validate_proxy_url("http://127.0.0.1:10089").is_ok());
    assert!(validate_proxy_url("https://proxy.example.com").is_ok());
    assert!(validate_proxy_url("socks5://127.0.0.1:1080").is_ok());
    assert!(validate_proxy_url("ftp://x").is_err());
    assert!(validate_proxy_url("127.0.0.1:1080").is_err());
    // 非法端口 / 缺主机 / 空主机均应拒绝（前缀校验无法覆盖的形态）
    assert!(validate_proxy_url("http://proxy.example.com:abc").is_err());
    assert!(validate_proxy_url("http://").is_err());
    assert!(validate_proxy_url("socks5://:1080").is_err());
}

#[cfg(unix)]
#[test]
fn test_persist_preserves_file_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let dir = temp_config_dir("perm");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.json");
    std::fs::write(&path, r#"{"a":1}"#).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

    persist_config_field(&path, |json| {
        json["a"] = serde_json::json!(2);
    })
    .unwrap();

    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "替换后应保留原文件权限，不得因 umask 扩大");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn test_persist_runtime_config_roundtrip() {
    let dir = temp_config_dir("runtime");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.json");
    std::fs::write(
        &path,
        r#"{"host":"127.0.0.1","port":5678,"proxyUrl":"http://127.0.0.1:10089"}"#,
    )
    .unwrap();

    // 修改 maxRpm + port
    persist_config_field(&path, |json| {
        json["maxRpmPerCredential"] = serde_json::json!(16);
        json["port"] = serde_json::json!(9090);
    })
    .unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(json["maxRpmPerCredential"], serde_json::json!(16));
    assert_eq!(json["port"], serde_json::json!(9090));
    // 未触及的 proxyUrl 保持不变
    assert_eq!(json["proxyUrl"], "http://127.0.0.1:10089");

    // 清除 proxyUrl（空串语义）
    persist_config_field(&path, |json| {
        if let Some(map) = json.as_object_mut() {
            map.remove("proxyUrl");
        }
    })
    .unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(json.get("proxyUrl").is_none());
    assert_eq!(json["port"], serde_json::json!(9090));

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn test_get_runtime_config_fallback_defaults() {
    // config.json 缺失字段时 GET 的兜底逻辑与 serde default 一致：
    // port 缺失 → 8080，proxyUrl 缺失 → None
    let json: serde_json::Value = serde_json::from_str(r#"{"host":"127.0.0.1"}"#).unwrap();
    let port = json["port"].as_u64().unwrap_or(8080) as u16;
    let proxy_url = json["proxyUrl"].as_str().map(str::to_string);
    assert_eq!(port, 8080);
    assert_eq!(proxy_url, None);
}
