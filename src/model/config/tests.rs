use super::*;

#[test]
fn test_model_cache_ttl_default() {
    let config = Config::default();
    assert_eq!(config.model_cache_ttl_secs, 3600);
}

#[test]
fn test_model_cache_ttl_deserialize_default() {
    // 配置缺省该字段时应回退默认 3600
    let config: Config = serde_json::from_str("{}").unwrap();
    assert_eq!(config.model_cache_ttl_secs, 3600);
}

#[test]
fn test_model_cache_ttl_deserialize_explicit() {
    let config: Config = serde_json::from_str(r#"{"modelCacheTtlSecs": 60}"#).unwrap();
    assert_eq!(config.model_cache_ttl_secs, 60);
}

#[test]
fn test_client_token_passthrough_default_true() {
    // 缺省该字段时默认为 true（1:1 上报真实 token）
    let config: Config = serde_json::from_str("{}").unwrap();
    assert!(config.client_token_passthrough);
}

#[test]
fn test_write_chunking_max_lines_default_and_override() {
    assert_eq!(Config::default().write_chunking_max_lines, 300);
    let c: Config = serde_json::from_str("{}").unwrap();
    assert_eq!(c.write_chunking_max_lines, 300);
    let c: Config = serde_json::from_str(r#"{"writeChunkingMaxLines": 0}"#).unwrap();
    assert_eq!(c.write_chunking_max_lines, 0);
    let c: Config = serde_json::from_str(r#"{"writeChunkingMaxLines": 450}"#).unwrap();
    assert_eq!(c.write_chunking_max_lines, 450);
}

#[test]
fn test_thinking_as_text_default_is_true() {
    let config = Config::default();
    assert!(config.thinking_as_text);
}

#[test]
fn test_thinking_as_text_deserialize_default_is_true() {
    // 缺省该字段时必须为 true（新用户默认开启思考文本化展示）
    let config: Config = serde_json::from_str("{}").unwrap();
    assert!(config.thinking_as_text);
}

#[test]
fn test_thinking_collapse_defaults_to_true() {
    assert!(Config::default().thinking_collapse);
    let config: Config = serde_json::from_str("{}").unwrap();
    assert!(config.thinking_collapse);
    let config: Config = serde_json::from_str(r#"{"thinkingCollapse": false}"#).unwrap();
    assert!(!config.thinking_collapse);
}

#[test]
fn test_show_session_credits_defaults_to_false() {
    assert!(!Config::default().show_session_credits);
    let config: Config = serde_json::from_str("{}").unwrap();
    assert!(!config.show_session_credits);
    let config: Config = serde_json::from_str(r#"{"showSessionCredits": true}"#).unwrap();
    assert!(config.show_session_credits);
}

#[test]
fn test_credential_keep_alive_defaults() {
    let config: Config = serde_json::from_str("{}").unwrap();
    assert_eq!(config.credential_keep_alive_hours, 72);
    // 旧配置里残留的 credentialKeepAlive 开关字段会被忽略
    let config: Config =
        serde_json::from_str(r#"{"credentialKeepAlive": false, "credentialKeepAliveHours": 48}"#)
            .unwrap();
    assert_eq!(config.credential_keep_alive_hours, 48);
}

#[test]
fn test_client_token_passthrough_deserialize_explicit() {
    let config: Config = serde_json::from_str(r#"{"clientTokenPassthrough": true}"#).unwrap();
    assert!(config.client_token_passthrough);
}

#[test]
fn test_forward_suggestion_mode_default_false() {
    // 缺省该字段时必须为 false（拦截 Suggestion Mode，维持零计费默认行为）
    let config: Config = serde_json::from_str("{}").unwrap();
    assert!(!config.forward_suggestion_mode);
}

#[test]
fn test_forward_suggestion_mode_deserialize_explicit() {
    let config: Config = serde_json::from_str(r#"{"forwardSuggestionMode": true}"#).unwrap();
    assert!(config.forward_suggestion_mode);
}

#[test]
fn test_ide_identity_default_false() {
    let config: Config = serde_json::from_str("{}").unwrap();
    assert!(!config.ide_identity);
}

#[test]
fn test_ide_identity_deserialize_explicit() {
    let config: Config = serde_json::from_str(r#"{"ideIdentity": true}"#).unwrap();
    assert!(config.ide_identity);
}

#[test]
fn test_dump_kiro_body_default_false() {
    // 缺省该字段时必须为 false（默认不落盘请求体）
    let config: Config = serde_json::from_str("{}").unwrap();
    assert!(!config.dump_kiro_body);
}

#[test]
fn test_dump_kiro_body_deserialize_explicit() {
    let config: Config = serde_json::from_str(r#"{"dumpKiroBody": true}"#).unwrap();
    assert!(config.dump_kiro_body);
}

#[test]
fn test_log_file_default_none() {
    // 缺省该字段时必须为 None（仅控制台输出，行为与现状一致）
    let config: Config = serde_json::from_str("{}").unwrap();
    assert!(config.log_file.is_none());
}

#[test]
fn test_log_file_deserialize_explicit() {
    let config: Config = serde_json::from_str(r#"{"logFile": "app/config/proxy.log"}"#).unwrap();
    assert_eq!(config.log_file.as_deref(), Some("app/config/proxy.log"));
}

#[test]
fn test_debug_logs_default_false() {
    // 缺省该字段时必须为 false（保持 info 级过滤，行为与现状一致）
    let config: Config = serde_json::from_str("{}").unwrap();
    assert!(!config.debug_logs);
    assert!(!Config::default().debug_logs);
}

#[test]
fn test_debug_logs_deserialize_explicit() {
    let config: Config = serde_json::from_str(r#"{"debugLogs": true}"#).unwrap();
    assert!(config.debug_logs);
    let config: Config = serde_json::from_str(r#"{"debugLogs": false}"#).unwrap();
    assert!(!config.debug_logs);
}

#[test]
fn test_log_file_env_override() {
    // 环境变量覆盖 config.json（容器化部署场景），子进程隔离规避 set_var UB
    const CHILD_MARKER: &str = "KIRO_CONFIG_ENV_TEST_CHILD";
    if env::var_os(CHILD_MARKER).is_some() {
        let mut config: Config = serde_json::from_str("{}").unwrap();
        config.apply_env_overrides();
        assert_eq!(config.log_file.as_deref(), Some("/tmp/proxy-test.log"));
        return;
    }

    let status = std::process::Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "model::config::tests::test_log_file_env_override",
            "--test-threads=1",
        ])
        .env(CHILD_MARKER, "1")
        .env("LOG_FILE", "/tmp/proxy-test.log")
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn test_dump_kiro_body_env_override() {
    // 环境变量覆盖 config.json（容器化部署场景），子进程隔离规避 set_var UB
    const CHILD_MARKER: &str = "KIRO_CONFIG_ENV_TEST_CHILD";
    if env::var_os(CHILD_MARKER).is_some() {
        let mut config: Config = serde_json::from_str("{}").unwrap();
        config.apply_env_overrides();
        assert!(config.dump_kiro_body);
        return;
    }

    let status = std::process::Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "model::config::tests::test_dump_kiro_body_env_override",
            "--test-threads=1",
        ])
        .env(CHILD_MARKER, "1")
        .env("DUMP_KIRO_BODY", "true")
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn test_client_token_passthrough_env_override() {
    // 环境变量覆盖 config.json（容器化部署场景）。
    // 通过子进程注入环境变量验证：cargo test 默认并行运行其他测试，
    // 在测试进程内 set_var/remove_var（Rust 2024 unsafe）与系统库并发
    // 读取环境存在 UB 风险，子进程隔离可完全规避。
    const CHILD_MARKER: &str = "KIRO_CONFIG_ENV_TEST_CHILD";
    if env::var_os(CHILD_MARKER).is_some() {
        // 子进程分支：父进程已注入 CLIENT_TOKEN_PASSTHROUGH
        let mut config: Config = serde_json::from_str("{}").unwrap();
        config.apply_env_overrides();
        assert!(config.client_token_passthrough);
        return;
    }

    // 父进程分支：以子进程模式重启自身测试二进制
    let status = std::process::Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "model::config::tests::test_client_token_passthrough_env_override",
            "--test-threads=1",
        ])
        .env(CHILD_MARKER, "1")
        .env("CLIENT_TOKEN_PASSTHROUGH", "true")
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn test_forward_suggestion_mode_env_override() {
    // 环境变量覆盖 config.json（容器化部署场景），子进程隔离规避 set_var UB
    const CHILD_MARKER: &str = "KIRO_CONFIG_ENV_TEST_CHILD";
    if env::var_os(CHILD_MARKER).is_some() {
        let mut config: Config = serde_json::from_str("{}").unwrap();
        config.apply_env_overrides();
        assert!(config.forward_suggestion_mode);
        return;
    }

    let status = std::process::Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "model::config::tests::test_forward_suggestion_mode_env_override",
            "--test-threads=1",
        ])
        .env(CHILD_MARKER, "1")
        .env("FORWARD_SUGGESTION_MODE", "true")
        .status()
        .unwrap();
    assert!(status.success());
}
