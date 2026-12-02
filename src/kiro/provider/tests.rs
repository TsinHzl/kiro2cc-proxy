//! provider 测试（原内联测试整体迁移）
#![cfg(test)]

#[cfg(test)]
mod tests {

    use std::sync::Arc;

    use crate::kiro::endpoint::{BUCKET_THROTTLE_DURATION, Endpoint, EndpointName};
    use crate::kiro::model::credentials::{
        BUILDER_ID_PLACEHOLDER_PROFILE_ARN, KiroCredentials, SOCIAL_PROFILE_ARN,
    };
    use crate::kiro::provider::KiroProvider;
    use crate::kiro::token_manager::{CallContext, MultiTokenManager};
    use crate::model::config::Config;
    use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};

    fn create_test_provider(config: Config, credentials: KiroCredentials) -> KiroProvider {
        let tm = MultiTokenManager::new(config, vec![credentials], None, None, false).unwrap();
        KiroProvider::new(Arc::new(tm))
    }

    #[test]
    fn test_base_url() {
        let config = Config::default();
        let credentials = KiroCredentials::default();
        let provider = create_test_provider(config, credentials);
        assert!(provider.base_url().contains("amazonaws.com"));
        assert!(provider.base_url().contains("generateAssistantResponse"));
    }

    #[test]
    fn test_base_domain() {
        let mut config = Config::default();
        config.region = "us-east-1".to_string();
        let credentials = KiroCredentials::default();
        let provider = create_test_provider(config, credentials);
        assert_eq!(provider.base_domain(), "q.us-east-1.amazonaws.com");
    }

    #[test]
    fn test_build_headers() {
        let mut config = Config::default();
        config.region = "us-east-1".to_string();
        config.kiro_version = "0.8.0".to_string();

        let mut credentials = KiroCredentials::default();
        credentials.profile_arn = Some("arn:aws:sso::123456789:profile/test".to_string());
        credentials.refresh_token = Some("a".repeat(150));

        let provider = create_test_provider(config, credentials.clone());
        let ctx = CallContext {
            id: 1,
            identity_version: 0,
            credentials,
            token: "test_token".to_string(),
        };
        let endpoint = Endpoint::by_name(EndpointName::Ide, "us-east-1");
        let headers = provider
            .build_headers(&ctx, "{}", 0, &endpoint, None, false)
            .unwrap();

        assert_eq!(headers.get(CONTENT_TYPE).unwrap(), "application/json");
        assert_eq!(headers.get("x-amzn-codewhisperer-optout").unwrap(), "true");
        assert_eq!(headers.get("x-amzn-kiro-agent-mode").unwrap(), "vibe");
        assert!(
            headers
                .get(AUTHORIZATION)
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("Bearer ")
        );
        // Connection: close 已移除，启用 keep-alive 连接复用
        assert!(headers.get("connection").is_none());
    }

    #[test]
    fn test_is_monthly_request_limit_detects_reason() {
        let body = r#"{"message":"You have reached the limit.","reason":"MONTHLY_REQUEST_COUNT"}"#;
        assert!(KiroProvider::is_monthly_request_limit(body));
    }

    #[test]
    fn test_is_monthly_request_limit_nested_reason() {
        let body = r#"{"error":{"reason":"MONTHLY_REQUEST_COUNT"}}"#;
        assert!(KiroProvider::is_monthly_request_limit(body));
    }

    #[test]
    fn test_is_monthly_request_limit_false() {
        let body = r#"{"message":"nope","reason":"DAILY_REQUEST_COUNT"}"#;
        assert!(!KiroProvider::is_monthly_request_limit(body));
    }

    #[test]
    fn test_is_quota_exhausted_response_ide_402() {
        let body = r#"{"message":"You have reached the limit.","reason":"MONTHLY_REQUEST_COUNT"}"#;
        assert!(KiroProvider::is_quota_exhausted_response(402, body));
    }

    #[test]
    fn test_is_quota_exhausted_response_cli_400() {
        // cliProtocol 形态：AWS JSON RPC 以 400 + ServiceQuotaExceededException 返回额度耗尽
        let body = r#"{"__type":"com.amazon.aws.codewhisperer#ServiceQuotaExceededException","message":"You have reached the limit.","reason":"MONTHLY_REQUEST_COUNT"}"#;
        assert!(KiroProvider::is_quota_exhausted_response(400, body));
    }

    #[test]
    fn test_is_quota_exhausted_response_400_nested_reason() {
        let body = r#"{"error":{"reason":"MONTHLY_REQUEST_COUNT"}}"#;
        assert!(KiroProvider::is_quota_exhausted_response(400, body));
    }

    #[test]
    fn test_is_quota_exhausted_response_400_rejects_bare_substring() {
        // 400 不接受裸子串（如上游回显请求片段），避免误禁账号
        assert!(!KiroProvider::is_quota_exhausted_response(
            400,
            r#"{"message":"bad field MONTHLY_REQUEST_COUNT in request"}"#
        ));
        assert!(!KiroProvider::is_quota_exhausted_response(
            400,
            "plain text MONTHLY_REQUEST_COUNT"
        ));
    }

    #[test]
    fn test_is_quota_exhausted_response_rejects_other_400() {
        assert!(!KiroProvider::is_quota_exhausted_response(
            400,
            r#"{"message":"profileArn is required for this request.","reason":null}"#
        ));
        assert!(!KiroProvider::is_quota_exhausted_response(
            400,
            r#"{"message":"Improperly formed request."}"#
        ));
    }

    #[test]
    fn test_is_quota_exhausted_response_rejects_other_status() {
        let body = r#"{"reason":"MONTHLY_REQUEST_COUNT"}"#;
        assert!(!KiroProvider::is_quota_exhausted_response(429, body));
        assert!(!KiroProvider::is_quota_exhausted_response(500, body));
    }

    #[test]
    fn test_is_profile_arn_required_error_matches_upstream_message() {
        // 真实上游返回体（issue 场景：BuilderId 账号缺 profileArn）
        assert!(KiroProvider::is_profile_arn_required_error(
            r#"{"message":"profileArn is required for this request.","reason":null}"#
        ));
        assert!(KiroProvider::is_profile_arn_required_error(
            "400 Bad Request {\"message\":\"profileArn is required for this request.\"}"
        ));
        // 其他 400 不误判
        assert!(!KiroProvider::is_profile_arn_required_error(
            r#"{"message":"Invalid profileArn.","reason":null}"#
        ));
        assert!(!KiroProvider::is_profile_arn_required_error(""));
    }

    #[test]
    fn test_extract_agent_task_type_vibe_default() {
        assert_eq!(
            KiroProvider::extract_agent_task_type_from_request("{}"),
            "vibe"
        );
        assert_eq!(
            KiroProvider::extract_agent_task_type_from_request("invalid json"),
            "vibe"
        );
    }

    #[test]
    fn test_extract_agent_task_type_spectask() {
        let body = r#"{"conversationState":{"agentTaskType":"spectask","conversationId":"abc"}}"#;
        assert_eq!(
            KiroProvider::extract_agent_task_type_from_request(body),
            "spectask"
        );
    }

    #[test]
    fn test_extract_agent_task_type_vibe_explicit() {
        let body = r#"{"conversationState":{"agentTaskType":"vibe","conversationId":"abc"}}"#;
        assert_eq!(
            KiroProvider::extract_agent_task_type_from_request(body),
            "vibe"
        );
    }

    #[test]
    fn test_build_headers_spectask_mode() {
        let mut config = Config::default();
        config.region = "us-east-1".to_string();
        config.kiro_version = "0.8.0".to_string();

        let mut credentials = KiroCredentials::default();
        credentials.profile_arn = Some("arn:aws:sso::123456789:profile/test".to_string());
        credentials.refresh_token = Some("a".repeat(150));

        let provider = create_test_provider(config, credentials.clone());
        let ctx = CallContext {
            id: 1,
            identity_version: 0,
            credentials,
            token: "test_token".to_string(),
        };
        let spectask_body = r#"{"conversationState":{"agentTaskType":"spectask"}}"#;
        let endpoint = Endpoint::by_name(EndpointName::Ide, "us-east-1");
        let headers = provider
            .build_headers(&ctx, spectask_body, 0, &endpoint, None, false)
            .unwrap();
        assert_eq!(headers.get("x-amzn-kiro-agent-mode").unwrap(), "spectask");
    }

    #[test]
    fn test_rewrite_profile_arn_overwrites_existing_field() {
        let body = r#"{"conversationState":{},"profileArn":"old-arn"}"#;
        let mut cred = KiroCredentials::default();
        cred.profile_arn = Some("arn:aws:sso::111:profile/new".to_string());
        let result = KiroProvider::rewrite_profile_arn(body, &cred);
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(
            v["profileArn"].as_str(),
            Some("arn:aws:sso::111:profile/new")
        );
    }

    #[test]
    fn test_rewrite_profile_arn_adds_field_when_missing() {
        // refresh_token 账号首次请求：body 无 profileArn，账号有 ARN → 应新增字段
        let body = r#"{"conversationState":{}}"#;
        let mut cred = KiroCredentials::default();
        cred.profile_arn = Some("arn:aws:sso::111:profile/new".to_string());
        let result = KiroProvider::rewrite_profile_arn(body, &cred);
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(
            v["profileArn"].as_str(),
            Some("arn:aws:sso::111:profile/new")
        );
    }

    #[test]
    fn test_rewrite_profile_arn_injects_social_arn_when_none() {
        // 无 profile_arn 且无 clientId/secret（视为 social）→ 注入固定 Social ARN
        let body = r#"{"conversationState":{},"profileArn":"some-arn"}"#;
        let cred = KiroCredentials::default(); // profile_arn / auth_method 均为 None
        let result = KiroProvider::rewrite_profile_arn(body, &cred);
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(v["profileArn"].as_str(), Some(SOCIAL_PROFILE_ARN));
    }

    #[test]
    fn test_rewrite_profile_arn_injects_builder_id_placeholder_for_idc_when_none() {
        // BuilderId 账号（auth_method 归一化为 idc，带 OIDC clientId/secret）缺 ARN
        // → 注入 Kiro IDE 官方占位符 ARN，而非移除字段
        let body = r#"{"conversationState":{}}"#;
        let mut cred = KiroCredentials::default();
        cred.auth_method = Some("idc".to_string());
        cred.client_id = Some("client".to_string());
        cred.client_secret = Some("secret".to_string());
        let result = KiroProvider::rewrite_profile_arn(body, &cred);
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(
            v["profileArn"].as_str(),
            Some(BUILDER_ID_PLACEHOLDER_PROFILE_ARN)
        );
    }

    /// 构造开启 thinking_adaptive 的账号
    fn adaptive_cred() -> KiroCredentials {
        let mut cred = KiroCredentials::default();
        cred.thinking_adaptive = true;
        cred
    }

    #[test]
    fn test_thinking_adaptive_switch_off_strips_field() {
        // 开关关闭 + 请求体已含 thinking（converter 注入）→ 剥离
        let body = r#"{"conversationState":{"currentMessage":{"userInputMessage":{"modelId":"claude-sonnet-4-6"}}},"additionalModelRequestFields":{"thinking":{"type":"adaptive"}}}"#;
        let cred = KiroCredentials::default(); // thinking_adaptive = false
        let result = KiroProvider::rewrite_request_body(body, &cred, true, false);
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert!(v["additionalModelRequestFields"]["thinking"].is_null());
    }

    #[test]
    fn test_thinking_adaptive_switch_on_keeps_field() {
        // 开关开启 + 请求体已含 thinking → 保留（converter 注入，provider 不重复注入）
        let body = r#"{"conversationState":{"currentMessage":{"userInputMessage":{"modelId":"claude-sonnet-4-6"}}},"additionalModelRequestFields":{"thinking":{"type":"adaptive"}}}"#;
        let result = KiroProvider::rewrite_request_body(body, &adaptive_cred(), true, false);
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(
            v["additionalModelRequestFields"]["thinking"]["type"],
            serde_json::json!("adaptive")
        );
    }

    fn body_for_model(model_id: &str, history0: Option<&str>) -> String {
        let mut v = serde_json::json!({
            "conversationState": {
                "currentMessage": {"userInputMessage": {"modelId": model_id}}
            },
            "additionalModelRequestFields": {"output_config": {"effort": "low"}}
        });
        if let Some(content) = history0 {
            v["conversationState"]["history"] = serde_json::json!([
                {"userInputMessage": {"content": content}},
                {"assistantResponseMessage": {"content": "I will follow these instructions."}}
            ]);
        }
        v.to_string()
    }

    #[test]
    fn test_thinking_switch_on_force_injects_when_client_did_not_request() {
        // 开关开启 + 客户端未请求 thinking（体内无 thinking）+ 支持原生字段的模型 → 强制注入，
        // 同时保留已有字段
        let body = body_for_model("claude-opus-5.5", Some("SYSTEM RULES"));
        let result = KiroProvider::rewrite_request_body(&body, &adaptive_cred(), false, false);
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(
            v["additionalModelRequestFields"]["thinking"]["type"],
            serde_json::json!("adaptive")
        );
        assert_eq!(
            v["additionalModelRequestFields"]["output_config"]["effort"],
            serde_json::json!("low")
        );
    }

    #[test]
    fn test_thinking_switch_on_force_creates_fields_object_when_missing() {
        let body = r#"{"conversationState":{"currentMessage":{"userInputMessage":{"modelId":"claude-sonnet-4.6"}}}}"#;
        let result = KiroProvider::rewrite_request_body(body, &adaptive_cred(), false, false);
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(
            v["additionalModelRequestFields"]["thinking"]["type"],
            serde_json::json!("adaptive")
        );
    }

    #[test]
    fn test_thinking_switch_on_does_not_stack_on_enabled_text_tag() {
        // enabled 请求已由 history[0] 文本标签控制 thinking，不得再叠加原生字段
        let body = body_for_model("claude-opus-5.5", Some(&format!("{TAG}\nSYSTEM RULES")));
        let result = KiroProvider::rewrite_request_body(&body, &adaptive_cred(), false, false);
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert!(v["additionalModelRequestFields"]["thinking"].is_null());
    }

    #[test]
    fn test_thinking_switch_on_skips_unsupported_models() {
        // "4.5" 代际 / 第三方 / GPT 系上游会 400 拒绝该字段，开关只能关闭、不能强制开启
        for model in [
            "claude-sonnet-4.5",
            "deepseek-3.2",
            "glm-5",
            "gpt-5.6-terra",
            // 未被字段黑名单跳过、但并非 Claude 系：不得强制注入
            "minimax-m2.1",
            "auto",
        ] {
            let body = body_for_model(model, None);
            let result = KiroProvider::rewrite_request_body(&body, &adaptive_cred(), false, false);
            let v: serde_json::Value = serde_json::from_str(&result).unwrap();
            assert!(
                v["additionalModelRequestFields"]["thinking"].is_null(),
                "{model}"
            );
        }
    }

    #[test]
    fn test_thinking_switch_on_injects_when_body_merely_quotes_tag_literal() {
        // history[0] 只是正文里引用了标签字面量（非 converter 注入的前缀）→ 仍须强制注入
        let body = body_for_model(
            "claude-opus-5.5",
            Some("请解释字符串 <thinking_mode> 的含义"),
        );
        let result = KiroProvider::rewrite_request_body(&body, &adaptive_cred(), false, false);
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(
            v["additionalModelRequestFields"]["thinking"]["type"],
            serde_json::json!("adaptive")
        );

        // 前缀形态相同但没有配对确认语（用户原文）→ 同样视为非注入，仍须注入
        let body = serde_json::json!({
            "conversationState": {
                "history": [
                    {"userInputMessage": {"content": format!("{TAG}\n用户自带")}},
                    {"assistantResponseMessage": {"content": "别的回复"}}
                ],
                "currentMessage": {"userInputMessage": {"modelId": "claude-opus-5.5"}}
            }
        })
        .to_string();
        let result = KiroProvider::rewrite_request_body(&body, &adaptive_cred(), false, false);
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(
            v["additionalModelRequestFields"]["thinking"]["type"],
            serde_json::json!("adaptive")
        );
    }

    #[test]
    fn test_thinking_switch_on_without_model_id_is_noop() {
        // MCP 等无 modelId 的请求体不触发注入
        let body = r#"{"conversationState":{}}"#;
        let result = KiroProvider::rewrite_request_body(body, &adaptive_cred(), false, false);
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert!(v.get("additionalModelRequestFields").is_none());
    }

    #[test]
    fn test_thinking_switch_off_never_injects() {
        let body = body_for_model("claude-opus-5.5", None);
        let result =
            KiroProvider::rewrite_request_body(&body, &KiroCredentials::default(), true, false);
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert!(v["additionalModelRequestFields"]["thinking"].is_null());
    }

    const TAG: &str =
        "<thinking_mode>enabled</thinking_mode><max_thinking_length>24576</max_thinking_length>";

    fn body_with_history(history: serde_json::Value) -> String {
        serde_json::json!({
            "conversationState": {
                "history": history,
                "currentMessage": {"userInputMessage": {"modelId": "claude-sonnet-4.5"}}
            }
        })
        .to_string()
    }

    #[test]
    fn test_thinking_switch_off_strips_text_tag_keeps_system_prompt() {
        // enabled 请求（4.5 代际）：标签 + "\n" + 系统提示；开关关闭 → 只去掉标签
        let body = body_with_history(serde_json::json!([
            {"userInputMessage": {"content": format!("{TAG}\nSYSTEM RULES")}},
            {"assistantResponseMessage": {"content": "I will follow these instructions."}}
        ]));
        let result =
            KiroProvider::rewrite_request_body(&body, &KiroCredentials::default(), false, false);
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        let h = v["conversationState"]["history"].as_array().unwrap();
        assert_eq!(h.len(), 2);
        assert_eq!(h[0]["userInputMessage"]["content"], "SYSTEM RULES");
    }

    #[test]
    fn test_thinking_switch_off_removes_standalone_tag_pair() {
        // 无系统消息时 converter 插入的「仅标签 user + ack assistant」配对 → 整对移除
        let body = body_with_history(serde_json::json!([
            {"userInputMessage": {"content": TAG}},
            {"assistantResponseMessage": {"content": "I will follow these instructions."}},
            {"userInputMessage": {"content": "earlier question"}},
            {"assistantResponseMessage": {"content": "earlier answer"}}
        ]));
        let result =
            KiroProvider::rewrite_request_body(&body, &KiroCredentials::default(), false, false);
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        let h = v["conversationState"]["history"].as_array().unwrap();
        assert_eq!(h.len(), 2);
        assert_eq!(h[0]["userInputMessage"]["content"], "earlier question");
    }

    #[test]
    fn test_thinking_switch_off_keeps_user_authored_tag_with_tool_pairing() {
        // 用户原文恰为完整标签、后接带 tool_use 的真实 assistant：不得整对删除，
        // 否则 tool_use 被删而当前 tool_result 残留
        let history = serde_json::json!([
            {"userInputMessage": {"content": TAG}},
            {"assistantResponseMessage": {
                "content": "reading",
                "toolUses": [{"toolUseId": "t1", "name": "Read", "input": {}}]
            }}
        ]);
        let body = body_with_history(history.clone());
        let result =
            KiroProvider::rewrite_request_body(&body, &KiroCredentials::default(), false, false);
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(v["conversationState"]["history"], history);
    }

    #[test]
    fn test_thinking_switch_off_keeps_tag_when_ack_has_tool_uses_or_differs() {
        // 确认语相同但带工具调用 / 内容不是确认语：都视为用户原文，不动（含标签+正文形态）
        for (user, assistant) in [
            (
                TAG.to_string(),
                serde_json::json!({"content": "I will follow these instructions.",
                    "toolUses": [{"toolUseId": "t1", "name": "Read", "input": {}}]}),
            ),
            (
                format!("{TAG}\nuser text"),
                serde_json::json!({"content": "something else"}),
            ),
        ] {
            let history = serde_json::json!([
                {"userInputMessage": {"content": user}},
                {"assistantResponseMessage": assistant}
            ]);
            let body = body_with_history(history.clone());
            let result = KiroProvider::rewrite_request_body(
                &body,
                &KiroCredentials::default(),
                false,
                false,
            );
            let v: serde_json::Value = serde_json::from_str(&result).unwrap();
            assert_eq!(v["conversationState"]["history"], history);
        }
    }

    #[test]
    fn test_thinking_switch_on_keeps_text_tag() {
        let content = format!("{TAG}\nSYSTEM RULES");
        let body = body_with_history(serde_json::json!([
            {"userInputMessage": {"content": content}},
            {"assistantResponseMessage": {"content": "I will follow these instructions."}}
        ]));
        let result = KiroProvider::rewrite_request_body(&body, &adaptive_cred(), false, false);
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(
            v["conversationState"]["history"][0]["userInputMessage"]["content"],
            serde_json::json!(content)
        );
    }

    #[test]
    fn test_thinking_switch_off_leaves_unrelated_history_untouched() {
        // 标签不在 history[0] 开头 / 形态不同 / 无 history → 不动
        for history in [
            serde_json::json!([{"userInputMessage": {"content": format!("SYS {TAG}")}}]),
            serde_json::json!([{"userInputMessage": {"content": "<thinking_mode>enabled</thinking_mode>\nx"}}]),
            serde_json::json!([{"userInputMessage": {"content": "plain system"}}]),
            serde_json::json!([]),
        ] {
            let body = body_with_history(history.clone());
            let result = KiroProvider::rewrite_request_body(
                &body,
                &KiroCredentials::default(),
                false,
                false,
            );
            let v: serde_json::Value = serde_json::from_str(&result).unwrap();
            assert_eq!(v["conversationState"]["history"], history);
        }
        let no_history =
            r#"{"conversationState":{"currentMessage":{"userInputMessage":{"modelId":"m"}}}}"#;
        let result = KiroProvider::rewrite_request_body(
            no_history,
            &KiroCredentials::default(),
            false,
            false,
        );
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert!(v["conversationState"].get("history").is_none());
    }

    #[test]
    fn test_rewrite_request_body_invalid_json_passthrough() {
        // JSON 解析失败 → 原样返回（不阻断请求）
        let body = "not-json";
        let result = KiroProvider::rewrite_request_body(body, &adaptive_cred(), true, false);
        assert_eq!(result, "not-json");
    }

    #[test]
    fn test_fallback_infer_idc_when_oidc_creds_present() {
        // auth_method 缺失但带 OIDC clientId/secret → 推断为 idc → BuilderId 占位符
        let mut cred = KiroCredentials::default();
        cred.client_id = Some("c".to_string());
        cred.client_secret = Some("s".to_string());
        assert_eq!(
            KiroProvider::fallback_profile_arn(&cred),
            Some(BUILDER_ID_PLACEHOLDER_PROFILE_ARN)
        );
    }

    #[test]
    fn test_fallback_infer_social_when_no_oidc_creds() {
        // auth_method 缺失且无 OIDC 凭据 → 推断为 social → 固定 Social ARN
        let cred = KiroCredentials::default();
        assert_eq!(
            KiroProvider::fallback_profile_arn(&cred),
            Some(SOCIAL_PROFILE_ARN)
        );
    }

    #[test]
    fn test_fallback_unknown_auth_method_returns_none() {
        // 未知/未归一化 auth_method（external_idp、enterprise 等）→ None
        // 移除字段交由上游 400 触发 ProfileArnMissing 禁用
        for method in ["external_idp", "enterprise", "unknown"] {
            let mut cred = KiroCredentials::default();
            cred.auth_method = Some(method.to_string());
            assert_eq!(
                KiroProvider::fallback_profile_arn(&cred),
                None,
                "auth_method={method} 应返回 None"
            );
        }
    }

    #[test]
    fn test_rewrite_profile_arn_removes_field_for_external_idp_when_none() {
        // 企业 IdC 账号缺 ARN：真实 ARN 因租户而异，仍移除字段，
        // 由上游 400 触发 ProfileArnMissing 禁用逻辑
        let body = r#"{"conversationState":{},"profileArn":"some-arn"}"#;
        let mut cred = KiroCredentials::default();
        cred.auth_method = Some("external_idp".to_string());
        let result = KiroProvider::rewrite_profile_arn(body, &cred);
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert!(v.get("profileArn").is_none());
    }

    #[test]
    fn test_rewrite_profile_arn_invalid_json_falls_back() {
        let body = "not-json";
        let mut cred = KiroCredentials::default();
        cred.profile_arn = Some("arn:aws:sso::111:profile/x".to_string());
        let result = KiroProvider::rewrite_profile_arn(body, &cred);
        assert_eq!(result, "not-json");
    }

    // -------- 多端点 LB: select_endpoint + amz_target 注入 --------

    #[test]
    fn test_select_endpoint_skips_throttled_buckets() {
        let mut config = Config::default();
        config.region = "us-east-1".to_string();
        let mut creds = KiroCredentials::default();
        creds.id = Some(1);
        creds.refresh_token = Some("a".repeat(150));
        let provider = create_test_provider(config, creds.clone());

        // 封禁 Ide 与 Runtime 两个桶
        provider
            .endpoint_registry
            .throttle(1, EndpointName::Ide, BUCKET_THROTTLE_DURATION);
        provider
            .endpoint_registry
            .throttle(1, EndpointName::Runtime, BUCKET_THROTTLE_DURATION);

        let picked = provider
            .select_endpoint(&creds, 0)
            .expect("应跳过封禁桶返回剩余端点");
        assert_eq!(picked.name, EndpointName::Codewhisperer);
    }

    #[test]
    fn test_select_endpoint_attempt_offset_rotates_endpoints() {
        let mut config = Config::default();
        config.region = "us-east-1".to_string();
        let mut creds = KiroCredentials::default();
        creds.id = Some(2);
        creds.refresh_token = Some("a".repeat(150));
        let provider = create_test_provider(config, creds.clone());

        // 4 桶均未封禁：attempt=0/1/2/3 应轮询 Ide/Runtime/Codewhisperer/Amazonq
        assert_eq!(
            provider.select_endpoint(&creds, 0).unwrap().name,
            EndpointName::Ide
        );
        assert_eq!(
            provider.select_endpoint(&creds, 1).unwrap().name,
            EndpointName::Runtime
        );
        assert_eq!(
            provider.select_endpoint(&creds, 2).unwrap().name,
            EndpointName::Codewhisperer
        );
        assert_eq!(
            provider.select_endpoint(&creds, 3).unwrap().name,
            EndpointName::Amazonq
        );
        // attempt=4 回卷到 Ide
        assert_eq!(
            provider.select_endpoint(&creds, 4).unwrap().name,
            EndpointName::Ide
        );
    }

    #[test]
    fn test_select_endpoint_returns_none_when_all_throttled() {
        let mut config = Config::default();
        config.region = "us-east-1".to_string();
        let mut creds = KiroCredentials::default();
        creds.id = Some(3);
        creds.refresh_token = Some("a".repeat(150));
        let provider = create_test_provider(config, creds.clone());

        // 封禁全部 4 桶
        for name in EndpointName::ALL {
            provider
                .endpoint_registry
                .throttle(3, name, BUCKET_THROTTLE_DURATION);
        }

        assert!(provider.select_endpoint(&creds, 0).is_none());
    }

    #[test]
    fn test_select_endpoint_respects_account_preferred_order() {
        let mut config = Config::default();
        config.region = "us-east-1".to_string();
        let mut creds = KiroCredentials::default();
        creds.id = Some(4);
        creds.refresh_token = Some("a".repeat(150));
        // 账号声明首选 Runtime
        creds.endpoint = Some(vec![EndpointName::Runtime]);
        let provider = create_test_provider(config, creds.clone());

        // attempt=0 应选 Runtime（首选在首）
        assert_eq!(
            provider.select_endpoint(&creds, 0).unwrap().name,
            EndpointName::Runtime
        );
        // attempt=1 跳过 Runtime → Ide（默认序下一个）
        assert_eq!(
            provider.select_endpoint(&creds, 1).unwrap().name,
            EndpointName::Ide
        );
    }

    #[test]
    fn test_build_headers_injects_amz_target_for_codewhisperer_endpoint() {
        let mut config = Config::default();
        config.region = "us-east-1".to_string();
        config.kiro_version = "0.8.0".to_string();
        let mut creds = KiroCredentials::default();
        creds.id = Some(5);
        creds.refresh_token = Some("a".repeat(150));

        let provider = create_test_provider(config, creds.clone());
        let ctx = CallContext {
            id: 5,
            identity_version: 0,
            credentials: creds,
            token: "tok".to_string(),
        };
        let endpoint = Endpoint::by_name(EndpointName::Codewhisperer, "us-east-1");
        let headers = provider
            .build_headers(&ctx, "{}", 0, &endpoint, None, false)
            .unwrap();

        assert_eq!(
            headers.get("x-amz-target").unwrap(),
            "AmazonCodeWhispererStreamingService.GenerateAssistantResponse"
        );
        assert_eq!(
            headers.get("host").unwrap(),
            "codewhisperer.us-east-1.amazonaws.com"
        );
    }

    #[test]
    fn test_build_headers_omits_amz_target_for_ide_endpoint() {
        let mut config = Config::default();
        config.region = "us-east-1".to_string();
        let mut creds = KiroCredentials::default();
        creds.id = Some(6);
        creds.refresh_token = Some("a".repeat(150));

        let provider = create_test_provider(config, creds.clone());
        let ctx = CallContext {
            id: 6,
            identity_version: 0,
            credentials: creds,
            token: "tok".to_string(),
        };
        let endpoint = Endpoint::by_name(EndpointName::Ide, "us-east-1");
        let headers = provider
            .build_headers(&ctx, "{}", 0, &endpoint, None, false)
            .unwrap();

        assert!(headers.get("x-amz-target").is_none());
        assert_eq!(headers.get("host").unwrap(), "q.us-east-1.amazonaws.com");
    }

    fn build_test_headers(
        auth_method: Option<&str>,
        attempt: usize,
        invocation_id: Option<&str>,
    ) -> reqwest::header::HeaderMap {
        let mut config = Config::default();
        config.region = "us-east-1".to_string();
        let mut creds = KiroCredentials::default();
        creds.id = Some(7);
        creds.refresh_token = Some("a".repeat(150));
        creds.auth_method = auth_method.map(str::to_string);

        let provider = create_test_provider(config, creds.clone());
        let ctx = CallContext {
            id: 7,
            identity_version: 0,
            credentials: creds,
            token: "tok".to_string(),
        };
        let endpoint = Endpoint::by_name(EndpointName::Ide, "us-east-1");
        provider
            .build_headers(&ctx, "{}", attempt, &endpoint, invocation_id, false)
            .unwrap()
    }

    #[test]
    fn test_default_headers_keep_legacy_format() {
        let headers = build_test_headers(Some("idc"), 0, None);
        let ua = headers.get("user-agent").unwrap().to_str().unwrap();
        assert!(ua.contains("api/codewhispererstreaming#1.0.27 m/E"));
        assert!(headers.get("TokenType").is_none());
    }

    #[test]
    fn test_external_idp_token_type() {
        let headers = build_test_headers(Some("external_idp"), 0, None);
        assert_eq!(headers.get("TokenType").unwrap(), "EXTERNAL_IDP");
    }

    #[test]
    fn test_invocation_id_reused_when_provided() {
        let id = "11111111-2222-4333-8444-555555555555";
        let a = build_test_headers(Some("idc"), 0, Some(id));
        let b = build_test_headers(Some("idc"), 1, Some(id));
        assert_eq!(a.get("amz-sdk-invocation-id").unwrap(), id);
        assert_eq!(b.get("amz-sdk-invocation-id").unwrap(), id);
    }

    #[test]
    fn test_invocation_id_random_when_absent() {
        let a = build_test_headers(None, 0, None);
        let b = build_test_headers(None, 0, None);
        assert_ne!(
            a.get("amz-sdk-invocation-id").unwrap(),
            b.get("amz-sdk-invocation-id").unwrap()
        );
    }

    fn pool_provider(disabled_flags: &[bool]) -> KiroProvider {
        let creds: Vec<KiroCredentials> = disabled_flags
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let mut c = KiroCredentials::default();
                c.id = Some(i as u64 + 1);
                c.refresh_token = Some("a".repeat(150));
                c.disabled = *d;
                c
            })
            .collect();
        let tm = MultiTokenManager::new(Config::default(), creds, None, None, false).unwrap();
        KiroProvider::new(Arc::new(tm))
    }

    #[test]
    fn test_retry_pool_size_excludes_disabled_credentials() {
        let provider = pool_provider(&[false, true, true]);
        assert_eq!(provider.retry_pool_size(&[]), 1);
    }

    #[test]
    fn test_retry_pool_size_at_least_one_when_all_disabled() {
        let provider = pool_provider(&[true, true]);
        assert_eq!(provider.retry_pool_size(&[]), 1);
    }

    #[test]
    fn test_retry_pool_size_bound_ids_count_only_enabled() {
        let provider = pool_provider(&[false, false, false]);
        assert_eq!(provider.retry_pool_size(&[1, 2]), 2);
        assert_eq!(provider.retry_pool_size(&[]), 3);

        // 绑定 [1,2,3]，仅账号 1 启用：预算按 1 个账号算
        let provider = pool_provider(&[false, true, true]);
        assert_eq!(provider.retry_pool_size(&[1, 2, 3]), 1);
    }

    #[test]
    fn test_retry_pool_size_bound_ids_all_disabled_at_least_one() {
        let provider = pool_provider(&[true, true]);
        assert_eq!(provider.retry_pool_size(&[1, 2]), 1);
    }

    #[test]
    fn test_next_cred_attempt_counts_per_credential() {
        use crate::kiro::provider::retry::next_cred_attempt;
        use std::collections::HashMap;

        let mut m: HashMap<u64, usize> = HashMap::new();
        assert_eq!(next_cred_attempt(&mut m, 1), 0);
        assert_eq!(next_cred_attempt(&mut m, 1), 1);
        assert_eq!(next_cred_attempt(&mut m, 2), 0);
        assert_eq!(next_cred_attempt(&mut m, 1), 2);
    }

    #[test]
    fn test_non_cli_does_not_clamp_attempt() {
        let headers = build_test_headers(None, 7, None);
        assert_eq!(headers.get("amz-sdk-request").unwrap(), "attempt=8; max=3");
    }

    // -------- 429 账号级限流：原因识别 / 等待提示 / 退避决策 --------

    #[test]
    fn test_is_account_rate_limited_reasons() {
        let yes = [
            r#"{"message":"Too many requests","reason":"USER_REQUEST_RATE_EXCEEDED"}"#,
            r#"{"reason":"CREDIT_CONSUMPTION_RATE_EXCEEDED"}"#,
            r#"{"error":{"reason":"USER_REQUEST_RATE_EXCEEDED"}}"#,
        ];
        for body in yes {
            assert!(KiroProvider::is_account_rate_limited(body), "{body}");
        }
        let no = [
            r#"{"reason":"SERVICE_REQUEST_RATE_EXCEEDED"}"#,
            r#"{"message":"Too many requests"}"#,
            "USER_REQUEST_RATE_EXCEEDED",
            "",
        ];
        for body in no {
            assert!(!KiroProvider::is_account_rate_limited(body), "{body}");
        }
    }

    #[test]
    fn test_upstream_retry_after_priority_and_units() {
        use reqwest::header::{HeaderMap, HeaderValue};
        use std::time::Duration;

        let body = r#"{"retryAfterMilliseconds":3000}"#;
        let mut h = HeaderMap::new();
        h.insert(
            "x-amzn-kiro-ratelimit-retry-after",
            HeaderValue::from_static("1500"),
        );
        h.insert("x-amz-retry-after", HeaderValue::from_static("2500"));
        h.insert("retry-after", HeaderValue::from_static("9"));
        assert_eq!(
            KiroProvider::upstream_retry_after(&h, body),
            Some(Duration::from_millis(1500))
        );

        h.remove("x-amzn-kiro-ratelimit-retry-after");
        assert_eq!(
            KiroProvider::upstream_retry_after(&h, body),
            Some(Duration::from_millis(2500))
        );

        h.remove("x-amz-retry-after");
        assert_eq!(
            KiroProvider::upstream_retry_after(&h, body),
            Some(Duration::from_millis(3000))
        );
        // 小数毫秒向上取整
        assert_eq!(
            KiroProvider::upstream_retry_after(&h, r#"{"retryAfterMilliseconds":1200.4}"#),
            Some(Duration::from_millis(1201))
        );
        // 响应体无提示时退到 Retry-After（秒）
        assert_eq!(
            KiroProvider::upstream_retry_after(&h, "{}"),
            Some(Duration::from_secs(9))
        );

        // 0 与无法解析视为未给出
        let mut h = HeaderMap::new();
        h.insert(
            "x-amzn-kiro-ratelimit-retry-after",
            HeaderValue::from_static("0"),
        );
        h.insert("retry-after", HeaderValue::from_static("soon"));
        assert_eq!(
            KiroProvider::upstream_retry_after(&h, r#"{"retryAfterMilliseconds":0}"#),
            None
        );
        assert_eq!(
            KiroProvider::upstream_retry_after(&HeaderMap::new(), "not-json"),
            None
        );
    }

    #[test]
    fn test_account_throttle_delay_doubles_with_jitter_and_cap() {
        use std::time::Duration;
        let within = |d: Duration, lo: u64, hi: u64| {
            d >= Duration::from_millis(lo) && d <= Duration::from_millis(hi)
        };
        for _ in 0..50 {
            let d0 = KiroProvider::account_throttle_delay(0);
            assert!(within(d0, 800, 1200), "{d0:?}");
            let d1 = KiroProvider::account_throttle_delay(1);
            assert!(within(d1, 1600, 2400), "{d1:?}");
            let big = KiroProvider::account_throttle_delay(30);
            assert!(within(big, 16_000, 24_000), "{big:?}");
        }
    }

    #[test]
    fn test_throttle_action_branches() {
        use crate::kiro::provider::errors::ThrottleAction;
        use std::time::Duration;

        let act = KiroProvider::throttle_action;
        // 单账号池：上游提示 ≤ 20s 照等，> 20s 放弃
        assert_eq!(
            act(true, true, Some(Duration::from_secs(5)), 0),
            ThrottleAction::Retry(Duration::from_secs(5))
        );
        assert_eq!(
            act(true, false, Some(Duration::from_secs(20)), 0),
            ThrottleAction::Retry(Duration::from_secs(20))
        );
        assert_eq!(
            act(true, true, Some(Duration::from_secs(21)), 0),
            ThrottleAction::GiveUp
        );
        // 单账号池无提示：账号级走 1s 起退避，其余沿用原 2s 起退避
        match act(true, true, None, 0) {
            ThrottleAction::Retry(d) => assert!(d <= Duration::from_millis(1200), "{d:?}"),
            other => panic!("{other:?}"),
        }
        match act(true, false, None, 0) {
            ThrottleAction::Retry(d) => assert!(d >= Duration::from_millis(2000), "{d:?}"),
            other => panic!("{other:?}"),
        }
        // 多账号池：不因等待提示放弃，继续切换账号
        match act(false, true, Some(Duration::from_secs(60)), 0) {
            ThrottleAction::Retry(d) => assert!(d >= Duration::from_millis(2000), "{d:?}"),
            other => panic!("{other:?}"),
        }
    }

    fn token_cred() -> KiroCredentials {
        let mut cred = KiroCredentials::default();
        cred.refresh_token = Some("a".repeat(150));
        cred
    }

    const CLI_BODY: &str = r#"{"conversationState":{"agentContinuationId":"c-1","currentMessage":{"userInputMessage":{"content":"hi","modelId":"claude-sonnet-4-6","origin":"AI_EDITOR","userInputMessageContext":{"toolResults":[{"content":[{"text":"AI_EDITOR"}]}]}}},"history":[{"userInputMessage":{"content":"q","modelId":"claude-sonnet-4-6","origin":"AI_EDITOR"}},{"assistantResponseMessage":{"content":"a"}}]}}"#;

    #[test]
    fn test_cli_protocol_rewrites_body() {
        let result = KiroProvider::rewrite_request_body(CLI_BODY, &token_cred(), false, true);
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        let state = &v["conversationState"];
        assert_eq!(state["agentContinuationId"], "c-1");
        let current = &state["currentMessage"]["userInputMessage"];
        assert_eq!(current["origin"], "KIRO_CLI");
        assert_eq!(current["modelId"], "claude-sonnet-4-6");
        // 工具结果正文里的同名字面量不得被改写
        assert_eq!(
            current["userInputMessageContext"]["toolResults"][0]["content"][0]["text"],
            "AI_EDITOR"
        );
        let h0 = &state["history"][0]["userInputMessage"];
        assert_eq!(h0["origin"], "KIRO_CLI");
        assert!(h0.get("modelId").is_none());
        assert_eq!(
            state["history"][1]["assistantResponseMessage"]["content"],
            "a"
        );
    }

    #[test]
    fn test_cli_protocol_off_keeps_body_form() {
        let result =
            KiroProvider::rewrite_request_body(CLI_BODY, &KiroCredentials::default(), false, false);
        let v: serde_json::Value = serde_json::from_str(&result).unwrap();
        let state = &v["conversationState"];
        assert_eq!(state["agentContinuationId"], "c-1");
        assert_eq!(
            state["currentMessage"]["userInputMessage"]["origin"],
            "AI_EDITOR"
        );
        assert_eq!(
            state["history"][0]["userInputMessage"]["modelId"],
            "claude-sonnet-4-6"
        );
    }

    #[test]
    fn test_base_url_for_cli_protocol_uses_root_path() {
        let provider = create_test_provider(Config::default(), KiroCredentials::default());
        let endpoint = Endpoint::by_name(EndpointName::Runtime, "us-east-1");
        assert_eq!(
            provider.base_url_for(&endpoint, false),
            "https://runtime.us-east-1.kiro.dev/generateAssistantResponse"
        );
        assert_eq!(
            provider.base_url_for(&endpoint, true),
            "https://runtime.us-east-1.kiro.dev/"
        );
    }

    #[test]
    fn test_build_headers_cli_protocol() {
        let mut config = Config::default();
        config.region = "us-east-1".to_string();
        config.kiro_version = "0.8.0".to_string();
        let creds = token_cred();
        let provider = create_test_provider(config, creds.clone());
        let ctx = CallContext {
            id: 1,
            identity_version: 0,
            credentials: creds,
            token: "tok".to_string(),
        };
        // amazonq 端点自带 SendMessage target，cli 形态必须覆盖
        let endpoint = Endpoint::by_name(EndpointName::Amazonq, "us-east-1");
        let headers = provider
            .build_headers(&ctx, "{}", 0, &endpoint, None, true)
            .unwrap();

        assert_eq!(
            headers.get(CONTENT_TYPE).unwrap(),
            "application/x-amz-json-1.0"
        );
        assert_eq!(
            headers.get("x-amz-target").unwrap(),
            "AmazonCodeWhispererStreamingService.GenerateAssistantResponse"
        );
        assert_eq!(headers.get("x-amzn-codewhisperer-optout").unwrap(), "true");
        assert!(headers.get("x-amzn-kiro-agent-mode").is_none());
        assert!(headers.get("TokenType").is_none());
        let ua = headers
            .get(reqwest::header::USER_AGENT)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(ua.starts_with("aws-sdk-rust/"), "{ua}");
        // appVersion 用 kiro-cli 自身版本，不能取 IDE 的 kiro_version（会被上游判为过旧客户端）
        assert!(ua.contains("md/appVersion-2.37.1"), "{ua}");
        assert!(!ua.contains("appVersion-0.8.0"), "{ua}");
        assert!(ua.ends_with("app/AmazonQ-For-CLI"), "{ua}");
        assert!(!ua.contains("KiroIDE"), "{ua}");
        let x_ua = headers.get("x-amz-user-agent").unwrap().to_str().unwrap();
        assert!(
            x_ua.contains(" m/F ") && x_ua.ends_with("app/AmazonQ-For-CLI"),
            "{x_ua}"
        );

        // 账号内第 8 次尝试也不超过 max=3（与 aws-sdk-rust 一致）
        let headers = provider
            .build_headers(&ctx, "{}", 7, &endpoint, None, true)
            .unwrap();
        assert_eq!(headers.get("amz-sdk-request").unwrap(), "attempt=3; max=3");
    }
}
