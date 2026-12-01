use super::*;
use crate::admin::model_release::ModelReleaseTracker;
use crate::admin::types::AdminModelItem;
use crate::anthropic::types::Model;
use crate::kiro::model::available_models::{
    AvailableModelInfo, AvailableModelsResponse, TokenLimits,
};
use crate::kiro::token_manager::MultiTokenManager;
use crate::model::config::Config;
use chrono::Duration;

fn fake_info(
    model_id: &str,
    model_name: &str,
    rate: Option<f64>,
    max_in: u64,
    max_out: u64,
) -> AvailableModelInfo {
    AvailableModelInfo {
        model_id: model_id.to_string(),
        model_name: model_name.to_string(),
        description: None,
        rate_multiplier: rate,
        supported_input_types: Vec::new(),
        token_limits: TokenLimits {
            max_input_tokens: max_in,
            max_output_tokens: max_out,
        },
        additional_model_request_fields_schema: None,
    }
}

#[test]
fn test_live_model_to_admin_item_maps_fields() {
    let info = fake_info(
        "claude-sonnet-4.6",
        "Claude Sonnet 4.6",
        Some(1.3),
        1_000_000,
        64_000,
    );
    let item = live_model_to_admin_item(&info, &ModelReleaseTracker::in_memory());
    assert_eq!(item.model.id, "claude-sonnet-4.6");
    assert_eq!(item.model.display_name, "Claude Sonnet 4.6");
    assert_eq!(item.model.max_tokens, 64_000);
    assert_eq!(item.model.owned_by, "anthropic");
    assert_eq!(item.rate_multiplier, Some(1.3));

    let unknown = fake_info("foo-model", "Foo Model", None, 100, 50);
    let unknown_item = live_model_to_admin_item(&unknown, &ModelReleaseTracker::in_memory());
    assert_eq!(unknown_item.model.owned_by, "unknown");
    assert_eq!(unknown_item.rate_multiplier, None);
}

#[test]
fn test_live_model_to_admin_item_grok_4_7_is_xai_family() {
    // 回归：grok-4.7 上游实时列表曾归为 unknown，落入模型页「其他」分组
    let info = fake_info("grok-4.7", "Grok 4.7", Some(2.7), 1_000_000, 64_000);
    let item = live_model_to_admin_item(&info, &ModelReleaseTracker::in_memory());
    assert_eq!(item.model.owned_by, "xai");
}

#[test]
fn test_live_model_to_admin_item_carries_description() {
    let mut info = fake_info(
        "claude-opus-5",
        "claude-opus-5",
        Some(2.2),
        1_000_000,
        128_000,
    );
    info.description = Some("Claude Opus 5 model".to_string());
    let item = live_model_to_admin_item(&info, &ModelReleaseTracker::in_memory());
    assert_eq!(item.description.as_deref(), Some("Claude Opus 5 model"));
}

#[test]
fn test_fallback_model_to_admin_item_clears_rate_multiplier() {
    let model = Model {
        id: "claude-3-5-sonnet-20241022".to_string(),
        object: "model".to_string(),
        created: 1729555200,
        owned_by: "anthropic".to_string(),
        display_name: "Claude 3.5 Sonnet".to_string(),
        model_type: "chat".to_string(),
        max_tokens: 8192,
    };
    let expected_id = model.id.clone();
    let item = fallback_model_to_admin_item(model, &ModelReleaseTracker::in_memory());
    assert_eq!(item.model.id, expected_id);
    assert_eq!(item.rate_multiplier, None);
    assert_eq!(item.description, None);
    assert!(item.input_types.is_empty());
}

#[test]
fn test_live_model_to_admin_item_carries_input_types() {
    let mut info = fake_info(
        "claude-sonnet-5",
        "Claude Sonnet 5",
        Some(1.3),
        1_000_000,
        64_000,
    );
    info.supported_input_types = vec!["TEXT".to_string(), "IMAGE".to_string()];
    let item = live_model_to_admin_item(&info, &ModelReleaseTracker::in_memory());
    assert_eq!(item.input_types, vec!["TEXT", "IMAGE"]);
}

#[test]
fn test_available_models_tolerates_malformed_input_types() {
    let raw = r#"{"models":[{"modelId":"x","supportedInputTypes":null}]}"#;
    let parsed: AvailableModelsResponse =
        serde_json::from_str(raw).expect("显式 null 不应导致整份列表解析失败");
    assert!(parsed.models[0].supported_input_types.is_empty());

    // 数组内非法元素逐项丢弃，合法项保留 —— 不能让一个畸形元素拖垮整份列表
    let raw = r#"{"models":[{"modelId":"y","supportedInputTypes":["TEXT",null,{"type":"IMAGE"},1,"image"]}]}"#;
    let parsed: AvailableModelsResponse =
        serde_json::from_str(raw).expect("数组内非法元素不应导致整份列表解析失败");
    assert_eq!(
        parsed.models[0].supported_input_types,
        vec!["TEXT", "image"]
    );
}

#[test]
fn test_enable_classifies_unsupported_usage_query_as_invalid_credential() {
    let manager = MultiTokenManager::new(Config::default(), vec![], None, None, false).unwrap();
    let service = AdminService::new(Arc::new(manager));

    let error = service.classify_enable_error(anyhow::Error::new(UsageLimitsUnsupportedError), 1);

    assert_eq!(error.status_code(), axum::http::StatusCode::BAD_REQUEST);
    match error {
        AdminServiceError::InvalidCredential(message) => {
            assert!(message.contains("账号未启用"));
            assert!(message.contains("无法确认账号 #1 的订阅等级"));
        }
        other => panic!("预期 InvalidCredential，实际: {other:?}"),
    }
}

#[test]
fn test_enable_classification_uses_error_chain_without_exposing_details() {
    let manager = MultiTokenManager::new(Config::default(), vec![], None, None, false).unwrap();
    let service = AdminService::new(Arc::new(manager));
    let error = anyhow::Error::msg("timed out: proxy=http://user:password@internal")
        .context("启用前获取订阅/额度失败");

    let classified = service.classify_enable_error(error, 1);

    match classified {
        AdminServiceError::UpstreamError(message) => {
            assert_eq!(message, "账号 #1 的上游服务暂时不可用");
        }
        other => panic!("预期 UpstreamError，实际: {other:?}"),
    }
}

#[test]
fn test_group_models_by_family_keeps_family_contiguous() {
    fn item(id: &str, owned_by: &str) -> AdminModelItem {
        AdminModelItem {
            model: Model {
                id: id.to_string(),
                object: "model".to_string(),
                created: 0,
                owned_by: owned_by.to_string(),
                display_name: id.to_string(),
                model_type: "chat".to_string(),
                max_tokens: 64_000,
            },
            rate_multiplier: None,
            released_at: None,
            description: None,
            input_types: Vec::new(),
            pricing: super::super::model_pricing::model_pricing(id),
        }
    }

    let items = vec![
        item("auto", "kiro"),
        item("claude-opus-5", "anthropic"),
        item("claude-sonnet-5", "anthropic"),
        item("gpt-5.6-sol", "openai"),
        item("gpt-5.6-terra", "openai"),
        item("claude-opus-4.7", "anthropic"),
        item("deepseek-3.2", "deepseek"),
    ];

    let sorted = group_models_by_family(items);
    let ids: Vec<&str> = sorted.iter().map(|i| i.model.id.as_str()).collect();

    assert_eq!(
        ids,
        vec![
            "auto",
            "claude-opus-5",
            "claude-sonnet-5",
            "claude-opus-4.7",
            "gpt-5.6-sol",
            "gpt-5.6-terra",
            "deepseek-3.2",
        ]
    );
}

/// 基于真实抓包响应体结构构造的 JSON 字面量（字段名/嵌套与
/// `ListAvailableModels` 实际返回一致），验证反序列化字段映射；
/// 第三条模型故意缺失 `modelName`/`tokenLimits`，验证 `#[serde(default)]`
/// 容错不会导致整个 `models[]` 解析失败
#[test]
fn test_available_models_response_deserializes_real_capture_shape() {
    let raw = r#"{
            "defaultModel": { "modelId": "auto" },
            "models": [
                {
                    "description": "自动选择模型",
                    "modelId": "auto",
                    "modelName": "Auto",
                    "promptCaching": {
                        "maximumCacheCheckpointsPerRequest": 4,
                        "minimumTokensPerCacheCheckpoint": 1024,
                        "supportsPromptCaching": true
                    },
                    "rateMultiplier": 1.0,
                    "rateUnit": "Credit",
                    "supportedInputTypes": ["TEXT"],
                    "tokenLimits": { "maxInputTokens": 1000000, "maxOutputTokens": 64000 }
                },
                {
                    "description": "Claude Sonnet 5",
                    "modelId": "claude-sonnet-5",
                    "modelName": "Claude Sonnet 5",
                    "promptCaching": {
                        "maximumCacheCheckpointsPerRequest": 4,
                        "minimumTokensPerCacheCheckpoint": 1024,
                        "supportsPromptCaching": true
                    },
                    "rateMultiplier": 1.3,
                    "rateUnit": "Credit",
                    "supportedInputTypes": ["TEXT", "IMAGE"],
                    "tokenLimits": { "maxInputTokens": 1000000, "maxOutputTokens": 64000 },
                    "additionalModelRequestFieldsSchema": { "type": "object", "properties": {} }
                },
                {
                    "additionalModelRequestFieldsSchema": {
                        "type": "object",
                        "properties": {
                            "thinking": {
                                "type": "object",
                                "properties": {
                                    "type": {
                                        "type": "string",
                                        "enum": ["adaptive", "disabled"]
                                    },
                                    "display": {
                                        "type": "string",
                                        "enum": ["summarized", "omitted"]
                                    }
                                },
                                "required": ["type"]
                            },
                            "output_config": {
                                "type": "object",
                                "properties": {
                                    "effort": {
                                        "type": "string",
                                        "enum": ["low", "medium", "high", "xhigh", "max"],
                                        "default": "high"
                                    }
                                }
                            },
                            "max_tokens": {
                                "type": "integer",
                                "minimum": 1024,
                                "maximum": 128000
                            }
                        },
                        "additionalProperties": false
                    },
                    "description": "Experimental preview of Claude Opus 5 model with 1M context window",
                    "modelId": "claude-opus-5",
                    "modelName": "claude-opus-5",
                    "promptCaching": {
                        "maximumCacheCheckpointsPerRequest": 4,
                        "minimumTokensPerCacheCheckpoint": 1024,
                        "supportsPromptCaching": true
                    },
                    "rateMultiplier": 2.2,
                    "rateUnit": "Credit",
                    "supportedInputTypes": ["TEXT", "IMAGE"],
                    "tokenLimits": { "maxInputTokens": 1000000, "maxOutputTokens": 128000 }
                },
                {
                    "modelId": "legacy-drift-model",
                    "rateMultiplier": 0.5
                }
            ]
        }"#;

    let parsed: AvailableModelsResponse =
        serde_json::from_str(raw).expect("应能反序列化真实抓包结构");
    assert_eq!(parsed.models.len(), 4);

    let auto = &parsed.models[0];
    assert_eq!(auto.model_id, "auto");
    assert_eq!(auto.model_name, "Auto");
    assert_eq!(auto.supported_input_types, vec!["TEXT"]);
    assert_eq!(auto.rate_multiplier, Some(1.0));
    assert_eq!(auto.token_limits.max_input_tokens, 1_000_000);
    assert_eq!(auto.token_limits.max_output_tokens, 64_000);

    let sonnet = &parsed.models[1];
    assert_eq!(sonnet.model_id, "claude-sonnet-5");
    assert_eq!(sonnet.supported_input_types, vec!["TEXT", "IMAGE"]);
    assert_eq!(sonnet.rate_multiplier, Some(1.3));

    let opus5 = parsed
        .models
        .iter()
        .find(|m| m.model_id == "claude-opus-5")
        .expect("claude-opus-5 抓包条目缺失");
    assert_eq!(opus5.model_name, "claude-opus-5");
    assert_eq!(opus5.rate_multiplier, Some(2.2));
    assert_eq!(
        opus5.description.as_deref(),
        Some("Experimental preview of Claude Opus 5 model with 1M context window")
    );
    assert_eq!(opus5.token_limits.max_input_tokens, 1_000_000);
    assert_eq!(opus5.token_limits.max_output_tokens, 128_000);
    assert!(opus5.additional_model_request_fields_schema.is_some());

    // 缺失 modelName/tokenLimits 时应回退到默认值，反序列化不失败
    let drift = &parsed.models[3];
    assert_eq!(drift.model_id, "legacy-drift-model");
    assert_eq!(drift.model_name, "");
    assert_eq!(drift.token_limits.max_input_tokens, 0);
    assert_eq!(drift.token_limits.max_output_tokens, 0);
    assert_eq!(drift.rate_multiplier, Some(0.5));
}

/// inline 测试 helper：构造一个有效 access_token/expires_at 的 KiroCredentials
/// （替代 token_manager.rs 内私有的 make_valid_cred）
fn make_valid_cred(token: &str) -> KiroCredentials {
    let mut c = KiroCredentials::default();
    c.access_token = Some(token.to_string());
    c.expires_at = Some((Utc::now() + Duration::hours(1)).to_rfc3339());
    c
}

/// 验证 `get_all_credentials` 返回的 `throttle_count` 取自 store 的 7 天窗口计数
/// （5 条 8 天前 + 3 条 近 7 天 → 期望 3；无关 id → 0）
#[test]
fn get_all_credentials_uses_seven_day_count() {
    // 准备 store：5 条 8 天前（窗口外）+ 3 条 当前（窗口内）
    let store = crate::model::throttle_log::ThrottleLogStore::empty("unused");
    let now = Utc::now();
    for _ in 0..5 {
        store.record(1, "api", 429, "{}", None);
    }
    store.with_events_for_test(1, |events| {
        for e in events.iter_mut() {
            e.created_at = now - Duration::days(8);
        }
    });
    for _ in 0..3 {
        store.record(1, "api", 429, "{}", None);
    }
    // 无关 id 的事件，应被过滤
    store.record(999, "api", 429, "{}", None);

    // 构造一个真实 entry
    let cred = make_valid_cred("t1");
    let manager = Arc::new(
        MultiTokenManager::new(Config::default(), vec![cred], None, None, false)
            .expect("构造 MultiTokenManager 失败"),
    );
    let service = AdminService::new(manager).with_throttle_log_store(Arc::new(store));

    let resp = service.get_all_credentials();
    assert_eq!(resp.total, 1, "账号总数应为 1");
    let item = resp
        .credentials
        .iter()
        .find(|c| c.id == 1)
        .expect("id=1 的账号应存在");
    // 5 条 8 天前（窗口外）+ 3 条 当前（窗口内）→ 期望 3
    assert_eq!(item.throttle_count, 3);
}

/// KAM 实测响应形态样例（与 usage_limits.rs 测试同构），覆盖 ACTIVE/EXPIRED 混合
const KAM_DETAIL_RESPONSE: &str = r#"{
        "subscriptionInfo": {
            "subscriptionTitle": "KIRO PRO",
            "type": "Q_DEVELOPER_STANDALONE_PRO",
            "upgradeCapability": "UPGRADE_CAPABLE"
        },
        "userInfo": {
            "email": "user@example.com",
            "userId": "d-9067c98495-44e8a498"
        },
        "usageBreakdownList": [
            {
                "resourceType": "CREDIT",
                "currency": "USD",
                "unit": "INVOCATIONS",
                "overageRate": 0.04,
                "currentUsageWithPrecision": 37.6,
                "usageLimitWithPrecision": 1000,
                "freeTrialInfo": {
                    "currentUsageWithPrecision": 5,
                    "usageLimitWithPrecision": 50,
                    "freeTrialStatus": "ACTIVE",
                    "freeTrialExpiry": 1822568100
                },
                "bonuses": [
                    {
                        "bonusCode": "0tcrw2acft3da3mmhed#0",
                        "displayName": "Trial credits",
                        "currentUsage": 0.5,
                        "usageLimit": 500,
                        "expiresAt": 1822568100,
                        "status": "ACTIVE"
                    },
                    {
                        "bonusCode": "expired#1",
                        "displayName": "Old credits",
                        "currentUsage": 12.5,
                        "usageLimit": 100,
                        "expiresAt": 1600000000,
                        "status": "EXPIRED"
                    }
                ]
            }
        ]
    }"#;

/// 组装映射口径：仅 ACTIVE 的 freeTrial/bonus 透传，type/upgradeCapability/userId 正确映射
#[test]
fn build_balance_detail_filters_inactive_and_maps_fields() {
    let usage: UsageLimitsResponse = serde_json::from_str(KAM_DETAIL_RESPONSE).unwrap();
    let detail = build_balance_detail(&usage);

    assert_eq!(detail.base_usage, Some(37.6));
    assert_eq!(detail.base_limit, Some(1000.0));

    // freeTrial ACTIVE → 透传精确值与过期时间
    let trial = detail.free_trial.as_ref().unwrap();
    assert_eq!(trial.current_usage, 5.0);
    assert_eq!(trial.usage_limit, 50.0);
    assert_eq!(trial.expires_at, Some(1822568100.0));

    // bonuses 仅 ACTIVE 一条（EXPIRED 被过滤），status 恒为 ACTIVE
    let bonuses = detail.bonuses.as_ref().unwrap();
    assert_eq!(bonuses.len(), 1);
    assert_eq!(bonuses[0].code, "0tcrw2acft3da3mmhed#0");
    assert_eq!(bonuses[0].name, "Trial credits");
    assert_eq!(bonuses[0].current_usage, 0.5);
    assert_eq!(bonuses[0].status, "ACTIVE");

    let resource = detail.resource_detail.as_ref().unwrap();
    assert_eq!(resource.resource_type.as_deref(), Some("CREDIT"));
    assert_eq!(resource.currency.as_deref(), Some("USD"));
    assert_eq!(resource.unit.as_deref(), Some("INVOCATIONS"));
    assert_eq!(resource.overage_rate, Some(0.04));

    // type 键 → subscription_type；UPGRADE_CAPABLE → true
    assert_eq!(
        detail.subscription_type.as_deref(),
        Some("Q_DEVELOPER_STANDALONE_PRO")
    );
    assert_eq!(detail.upgrade_capable, Some(true));
    assert_eq!(detail.user_id.as_deref(), Some("d-9067c98495-44e8a498"));
}

/// 空 breakdown / 缺失订阅信息：全字段 None/空，不 panic
#[test]
fn build_balance_detail_tolerates_empty_response() {
    let usage: UsageLimitsResponse = serde_json::from_str("{}").unwrap();
    let detail = build_balance_detail(&usage);

    assert_eq!(detail.base_usage, None);
    assert_eq!(detail.base_limit, None);
    assert!(detail.free_trial.is_none());
    assert!(detail.bonuses.is_none());
    assert!(detail.resource_detail.is_none());
    assert_eq!(detail.subscription_type, None);
    assert_eq!(detail.upgrade_capable, None);
    assert_eq!(detail.user_id, None);
}

/// EXPIRED freeTrial 不透传；upgradeCapability 非 UPGRADE_CAPABLE → false
#[test]
fn build_balance_detail_skips_expired_free_trial() {
    let usage: UsageLimitsResponse = serde_json::from_str(
        r#"{"subscriptionInfo": {"type": "T", "upgradeCapability": "NOT_CAPABLE"},
               "usageBreakdownList": [{"usageLimitWithPrecision": 100,
                 "freeTrialInfo": {"freeTrialStatus": "EXPIRED"}}]}"#,
    )
    .unwrap();
    let detail = build_balance_detail(&usage);

    assert!(detail.free_trial.is_none());
    assert_eq!(detail.upgrade_capable, Some(false));
}
