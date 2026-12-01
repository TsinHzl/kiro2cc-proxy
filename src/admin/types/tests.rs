use super::{
    AddCredentialRequest, BalanceDetail, BalanceResponse, CredentialStatusItem, DumpFilesResponse,
};
use crate::common::dump::DumpFileMeta;

/// 构造仅填充必填字段的状态项，其余用默认值
fn sample_status_item() -> CredentialStatusItem {
    CredentialStatusItem {
        id: 1,
        priority: 0,
        disabled: false,
        failure_count: 0,
        is_current: false,
        expires_at: None,
        auth_method: Some("social".to_string()),
        has_profile_arn: true,
        client_id: None,
        profile_arn: None,
        machine_id: None,
        refresh_token_hash: None,
        email: None,
        nickname: None,
        provider: None,
        auth_region: None,
        api_region: None,
        success_count: 0,
        last_used_at: None,
        has_proxy: false,
        proxy_url: None,
        thinking_adaptive: true,
        cli_protocol: false,
        health_status: crate::kiro::token_manager::HealthStatus::Healthy,
        throttle_count: 0,
        disabled_reason: None,
        created_at: None,
    }
}

/// Dump 列表响应的字段名与嵌套结构（前端按 camelCase 读取，嵌套项亦然）
#[test]
fn dump_files_response_serializes_camel_case() {
    let resp = DumpFilesResponse {
        files: vec![DumpFileMeta {
            name: "body-1700000000000.json".to_string(),
            size_bytes: 1024,
            created_at_ms: 1700000000000,
        }],
        total_bytes: 1024,
        max_files: 200,
        max_archive_bytes: 256 * 1024 * 1024,
    };

    let json = serde_json::to_value(&resp).unwrap();

    assert_eq!(json["totalBytes"], 1024);
    assert_eq!(json["maxFiles"], 200);
    assert_eq!(json["maxArchiveBytes"], 256 * 1024 * 1024);
    // 嵌套的 DumpFileMeta 同样为 camelCase
    assert_eq!(json["files"][0]["name"], "body-1700000000000.json");
    assert_eq!(json["files"][0]["sizeBytes"], 1024);
    assert_eq!(json["files"][0]["createdAtMs"], 1700000000000i64);
    // 不应出现 snake_case 泄漏
    assert!(json["files"][0].get("size_bytes").is_none());
    assert!(json.get("total_bytes").is_none());
}

/// 登录来源与区域配置需随状态列表下发，前端弹窗据此展示
#[test]
fn credential_status_item_serializes_provider_and_regions() {
    let mut item = sample_status_item();
    item.provider = Some("Google".to_string());
    item.auth_region = Some("us-east-1".to_string());
    item.api_region = Some("us-west-2".to_string());

    let json = serde_json::to_value(&item).unwrap();

    assert_eq!(json["provider"], "Google");
    assert_eq!(json["authRegion"], "us-east-1");
    assert_eq!(json["apiRegion"], "us-west-2");
}

/// Client ID / Profile ARN / Machine ID（均非机密）需随状态列表下发，
/// 编辑弹窗「有值即锁定」只读展示依赖这三个字段
#[test]
fn credential_status_item_serializes_idc_fields_for_edit_lock() {
    let mut item = sample_status_item();
    item.client_id = Some("client-id".to_string());
    item.profile_arn = Some("arn:aws:codewhisperer:us-east-1:123:profile/abc".to_string());
    item.machine_id = Some("0a1b2c3d".repeat(8));

    let json = serde_json::to_value(&item).unwrap();

    assert_eq!(json["clientId"], "client-id");
    assert!(
        json["profileArn"]
            .as_str()
            .is_some_and(|v| v.starts_with("arn:aws:"))
    );
    assert_eq!(json["machineId"], "0a1b2c3d".repeat(8));
}

/// 未配置时省略字段而非输出 null，保持与结构体既有可选字段一致的下发形状
#[test]
fn credential_status_item_omits_empty_provider_and_regions() {
    let json = serde_json::to_value(sample_status_item()).unwrap();

    assert!(json.get("provider").is_none());
    assert!(json.get("authRegion").is_none());
    assert!(json.get("apiRegion").is_none());
    assert!(json.get("clientId").is_none());
    assert!(json.get("profileArn").is_none());
    assert!(json.get("machineId").is_none());
}

/// BalanceDetail 经 flatten 平铺到 BalanceResponse 顶层：分解字段不得嵌套在
/// detail 键下，未赋值字段省略而非输出 null（API 形状与拆分前保持一致）
#[test]
fn balance_response_flattens_detail_to_top_level() {
    let resp = BalanceResponse {
        id: 1,
        subscription_title: Some("KIRO PRO".to_string()),
        current_usage: 37.6,
        usage_limit: 1500.0,
        remaining: 1462.4,
        usage_percentage: 2.5,
        next_reset_at: Some(1799136000.0),
        detail: BalanceDetail {
            base_usage: Some(37.6),
            base_limit: Some(1000.0),
            free_trial: None,
            bonuses: None,
            resource_detail: None,
            subscription_type: Some("Q_DEVELOPER_STANDALONE_PRO".to_string()),
            upgrade_capable: Some(true),
            user_id: None,
        },
    };

    let json = serde_json::to_value(&resp).unwrap();

    // flatten 后分解字段平铺在顶层
    assert_eq!(json["baseUsage"], 37.6);
    assert_eq!(json["baseLimit"], 1000.0);
    assert_eq!(
        json["subscriptionType"].as_str(),
        Some("Q_DEVELOPER_STANDALONE_PRO")
    );
    assert_eq!(json["upgradeCapable"], true);
    // 不出现嵌套 detail 键与 userEmail（已移除的死字段）
    assert!(json.get("detail").is_none());
    assert!(json.get("userEmail").is_none());
    // 未赋值的可选字段省略
    assert!(json.get("freeTrial").is_none());
    assert!(json.get("bonuses").is_none());
    assert!(json.get("userId").is_none());
}

#[test]
fn add_credential_request_defaults_disabled_to_false() {
    let request: AddCredentialRequest =
        serde_json::from_str(r#"{"refreshToken":"token"}"#).unwrap();

    assert!(!request.disabled);
}

#[test]
fn add_credential_request_accepts_disabled_true() {
    let request: AddCredentialRequest =
        serde_json::from_str(r#"{"refreshToken":"token","disabled":true}"#).unwrap();

    assert!(request.disabled);
}
