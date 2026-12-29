// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Admin API 请求/响应类型：凭据状态、启停请求、余额、模型条目、负载均衡模式等 DTO 定义。

use serde::{Deserialize, Serialize};

// ============ 账号状态 ============

/// 所有账号状态响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialsStatusResponse {
    /// 账号总数
    pub total: usize,
    /// 可用账号数量（未禁用）
    pub available: usize,
    /// 当前活跃账号 ID
    pub current_id: u64,
    /// 各账号状态列表
    pub credentials: Vec<CredentialStatusItem>,
}

/// 单个账号的状态信息
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialStatusItem {
    /// 账号唯一 ID
    pub id: u64,
    /// 优先级（数字越小优先级越高）
    pub priority: u32,
    /// 是否被禁用
    pub disabled: bool,
    /// 连续失败次数
    pub failure_count: u32,
    /// 是否为当前活跃账号
    pub is_current: bool,
    /// 该账号支持的模型数量（后台缓存；未知为 None）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_count: Option<u32>,
    /// Token 过期时间（RFC3339 格式）
    pub expires_at: Option<String>,
    /// 认证方式
    pub auth_method: Option<String>,
    /// 是否有 Profile ARN
    pub has_profile_arn: bool,
    /// OIDC Client ID（非机密；编辑弹窗只读展示）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// Profile ARN（非机密；编辑弹窗只读展示）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_arn: Option<String>,
    /// 账号级 Machine ID（非机密；编辑弹窗只读展示）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine_id: Option<String>,
    /// refreshToken 的 SHA-256 哈希（用于前端重复检测）
    pub refresh_token_hash: Option<String>,
    /// 用户邮箱（用于前端显示）
    pub email: Option<String>,
    /// 用户昵称/备注名（用于前端显示）
    pub nickname: Option<String>,
    /// 登录来源 / IdP 标识（social 账号存 Google / GitHub；external_idp 存 AzureAD 等）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// 账号级 Auth Region（用于 Token 刷新；未配置时回退全局）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_region: Option<String>,
    /// 账号级 API Region（用于 API 请求；未配置时回退全局）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_region: Option<String>,
    pub success_count: u64,
    /// 最后一次 API 调用时间（RFC3339 格式）
    pub last_used_at: Option<String>,
    /// 是否配置了账号级代理
    pub has_proxy: bool,
    /// 代理 URL（用于前端展示）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_url: Option<String>,
    /// 账号级 thinking adaptive 注入开关（前端按钮显示当前状态）
    pub thinking_adaptive: bool,
    /// 账号级每分钟请求上限（0 = 不限）
    pub max_rpm: u32,
    /// 账号级按套餐百分比保留底线（可选，范围 (0, 100)）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reserve_percent: Option<f64>,
    /// 账号级按固定 credits 保留底线（可选，范围 > 0）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reserve_credits: Option<f64>,
    /// 健康状态
    pub health_status: crate::kiro::token_manager::HealthStatus,
    /// 最近 7 天限流次数（429 响应，滚动 7×24 小时窗口）
    pub throttle_count: u64,
    /// 禁用原因（None = 未禁用；QuotaExceeded 时前端显示「额度已用尽」而非通用「已禁用」）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled_reason: Option<crate::kiro::token_manager::DisabledReason>,

    /// 账号添加时间（RFC3339 格式；旧账号首次加载时补写，为近似值）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
}

// ============ 操作请求 ============

/// 启用/禁用账号请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetDisabledRequest {
    /// 是否禁用
    pub disabled: bool,
    /// 批量操作仅在状态变化时写入，旧客户端仍按单账号操作处理。
    #[serde(default)]
    pub only_if_changed: bool,
}

/// 修改优先级请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetPriorityRequest {
    /// 新优先级值
    pub priority: u32,
}

/// 添加账号请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddCredentialRequest {
    /// 刷新令牌（必填）
    pub refresh_token: String,

    /// 认证方式（可选，默认 social）
    #[serde(default = "default_auth_method")]
    pub auth_method: String,

    /// OIDC Client ID（IdC / external_idp 认证需要）
    pub client_id: Option<String>,

    /// OIDC Client Secret（IdC 认证需要；external_idp 公共客户端不填）
    pub client_secret: Option<String>,

    /// IdP 标识（如 "AzureAD"），仅 external_idp 使用
    pub provider: Option<String>,

    /// IdP token 刷新端点（external_idp 必填）
    pub token_endpoint: Option<String>,

    /// OAuth2 scope（external_idp 使用；需含 offline_access）
    pub scopes: Option<String>,

    /// IdP issuer（KAM 导出字段；用于校验/推导 tokenEndpoint，不落盘）
    pub issuer_url: Option<String>,

    /// Profile ARN（可选，企业版 IdC 账号调用 Q 端点必需，Social 刷新会自动获取）
    pub profile_arn: Option<String>,

    /// 优先级（可选，默认 0）
    #[serde(default)]
    pub priority: u32,

    /// 是否以禁用状态创建（可选，默认 false）
    #[serde(default)]
    pub disabled: bool,

    /// 账号级 Region 配置（用于 OIDC token 刷新）
    /// 未配置时回退到 config.json 的全局 region
    pub region: Option<String>,

    /// 账号级 Auth Region（用于 Token 刷新）
    pub auth_region: Option<String>,

    /// 账号级 API Region（用于 API 请求）
    pub api_region: Option<String>,

    /// 账号级 Machine ID（可选，64 位字符串）
    /// 未配置时回退到 config.json 的 machineId
    pub machine_id: Option<String>,

    /// 用户邮箱（可选，用于前端显示）
    pub email: Option<String>,

    /// 用户昵称/备注名（可选，用于前端显示）
    pub nickname: Option<String>,

    /// 账号级代理 URL（可选，特殊值 "direct" 表示不使用代理）
    pub proxy_url: Option<String>,

    /// 账号级代理认证用户名（可选）
    pub proxy_username: Option<String>,

    /// 账号级代理认证密码（可选）
    pub proxy_password: Option<String>,

    /// 账号级按套餐百分比保留底线（可选，范围 (0, 100)）
    pub reserve_percent: Option<f64>,

    /// 账号级按固定 credits 保留底线（可选，范围 > 0）
    pub reserve_credits: Option<f64>,
}

fn default_auth_method() -> String {
    "social".to_string()
}

#[cfg(test)]
mod tests {
    use super::{
        AddCredentialRequest, BalanceDetail, BalanceResponse, CredentialStatusItem,
        DumpFilesResponse, TestConnectionEvent,
    };
    use crate::common::dump::DumpFileMeta;

    #[test]
    fn test_connection_event_omits_absent_fields() {
        // SSE 事件只带本次事件用到的字段，其余字段不应序列化成 null
        let event = TestConnectionEvent {
            text: Some("pong".to_string()),
            ..Default::default()
        };
        assert_eq!(serde_json::to_string(&event).unwrap(), r#"{"text":"pong"}"#);
    }

    #[test]
    fn test_connection_event_uses_camel_case() {
        let event = TestConnectionEvent {
            duration_ms: Some(123),
            first_token_ms: Some(45),
            credits: Some(0.5),
            ok: Some(true),
            ..Default::default()
        };
        let json = serde_json::to_string(&event).unwrap();
        assert!(json.contains(r#""durationMs":123"#), "{json}");
        assert!(json.contains(r#""firstTokenMs":45"#), "{json}");
        assert!(json.contains(r#""credits":0.5"#), "{json}");
        assert!(json.contains(r#""ok":true"#), "{json}");
    }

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
            max_rpm: 0,
            reserve_percent: None,
            reserve_credits: None,
            health_status: crate::kiro::token_manager::HealthStatus::Healthy,
            throttle_count: 0,
            disabled_reason: None,
            created_at: None,
            model_count: None,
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
}

/// 添加账号成功响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddCredentialResponse {
    pub success: bool,
    pub message: String,
    /// 新添加的账号 ID
    pub credential_id: u64,
    /// 用户邮箱（如果获取成功）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

/// 更新账号请求（所有字段可选，只更新提供的字段）
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCredentialRequest {
    /// 刷新令牌（可选，更新后会重新验证）
    pub refresh_token: Option<String>,

    /// 认证方式（可选）
    pub auth_method: Option<String>,

    /// OIDC Client ID（可选）
    pub client_id: Option<String>,

    /// OIDC Client Secret（可选）
    pub client_secret: Option<String>,

    /// Profile ARN（可选，企业版 IdC 账号调用 Q 端点必需；传空字符串表示清除该字段）
    pub profile_arn: Option<String>,

    /// 账号级 Auth Region（用于 Token 刷新）
    pub auth_region: Option<String>,

    /// 账号级 API Region（用于 API 请求）
    pub api_region: Option<String>,

    /// 账号级 Machine ID（可选）
    pub machine_id: Option<String>,

    /// 用户邮箱（可选，用于前端显示）
    pub email: Option<String>,

    /// 用户昵称/备注名（可选，用于前端显示）
    pub nickname: Option<String>,

    /// 账号级代理 URL（可选）
    pub proxy_url: Option<String>,

    /// 账号级代理认证用户名（可选）
    pub proxy_username: Option<String>,

    /// 账号级代理认证密码（可选）
    pub proxy_password: Option<String>,

    /// 登录来源 / IdP 标识（可选；social 账号存 Google / GitHub）
    /// 传空字符串表示清除该字段
    pub provider: Option<String>,

    /// 账号级 thinking adaptive 注入开关（可选，None 表示不更新该字段）
    pub thinking_adaptive: Option<bool>,

    /// 账号级每分钟请求上限（可选，0 = 不限，热生效）
    pub max_rpm: Option<u32>,

    /// 账号级按套餐百分比保留底线（缺省 = 不修改；`null` = 清除；正数 `(0, 100)` = 设置）
    #[serde(default, deserialize_with = "deserialize_double_option_f64")]
    pub reserve_percent: Option<Option<f64>>,

    /// 账号级按固定 credits 保留底线（缺省 = 不修改；`null` = 清除；正数 `> 0` = 设置）
    #[serde(default, deserialize_with = "deserialize_double_option_f64")]
    pub reserve_credits: Option<Option<f64>>,
}

/// 区分 JSON 中字段「未提供（None）」「显式为 null（Some(None)）」「提供数值（Some(Some(v))）」
fn deserialize_double_option_f64<'de, D>(deserializer: D) -> Result<Option<Option<f64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<f64>::deserialize(deserializer).map(Some)
}

// ============ 余额查询 ============

/// 余额查询响应
///
/// 前六个字段 + `next_reset_at` 为汇总口径（与改造前一致）；`detail`（flatten 平铺到
/// 本层）为额度分解与账号详情字段（对齐 KAM `parseUsageResponse`），全部可选，
/// 缺失时前端降级隐藏。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BalanceResponse {
    /// 账号 ID
    pub id: u64,
    /// 订阅类型
    pub subscription_title: Option<String>,
    /// 当前使用量（基础 + ACTIVE freeTrial + ACTIVE bonus）
    pub current_usage: f64,
    /// 使用限额（基础 + ACTIVE freeTrial + ACTIVE bonus）
    pub usage_limit: f64,
    /// 剩余额度
    pub remaining: f64,
    /// 使用百分比
    pub usage_percentage: f64,
    /// 下次重置时间（Unix 时间戳，秒）
    pub next_reset_at: Option<f64>,
    /// 额度分解与账号详情（serde flatten：JSON 形状与本层平铺一致）
    #[serde(flatten)]
    pub detail: BalanceDetail,
}

/// 余额分解详情（由 `build_balance_detail` 从 `UsageLimitsResponse` 组装）
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BalanceDetail {
    /// 主配额已用（breakdown 精确值）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_usage: Option<f64>,
    /// 主配额上限
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_limit: Option<f64>,
    /// 免费试用额度（仅 freeTrialStatus=ACTIVE 时有值）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_trial: Option<FreeTrialBalance>,
    /// 生效奖励列表（仅 status=ACTIVE）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bonuses: Option<Vec<BonusBalance>>,
    /// 资源计费详情
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_detail: Option<ResourceDetailBalance>,
    /// 原始订阅类型（Q_DEVELOPER_STANDALONE_PRO 等）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscription_type: Option<String>,
    /// 是否可升级（upgradeCapability=UPGRADE_CAPABLE）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upgrade_capable: Option<bool>,
    /// 用户 ID（d-xxxx 长格式）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
}

/// 免费试用额度分解
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreeTrialBalance {
    /// 已用
    pub current_usage: f64,
    /// 上限
    pub usage_limit: f64,
    /// 过期时间（Unix 时间戳，秒）
    pub expires_at: Option<f64>,
}

/// 生效奖励额度
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BonusBalance {
    /// 奖励 Code
    pub code: String,
    /// 奖励名称（Trial credits 等）
    pub name: String,
    /// 已用
    pub current_usage: f64,
    /// 上限
    pub usage_limit: f64,
    /// 过期时间（Unix 时间戳，秒）
    pub expires_at: Option<f64>,
    /// 状态（ACTIVE）
    pub status: String,
}

/// 资源计费详情
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceDetailBalance {
    /// 资源类型（CREDIT）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_type: Option<String>,
    /// 计费单位（INVOCATIONS）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// 币种（USD）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    /// 超额费率（0.04 → $0.04/INVOCATIONS）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overage_rate: Option<f64>,
}

// ============ 负载均衡配置 ============

/// 负载均衡模式响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadBalancingModeResponse {
    /// 当前模式（"priority" 或 "balanced"）
    pub mode: String,
}

/// 设置负载均衡模式请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetLoadBalancingModeRequest {
    /// 模式（"priority" 或 "balanced"）
    pub mode: String,
}

/// Suggestion Mode 放行开关查询响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestionModeResponse {
    /// 是否放行 Suggestion Mode 输入建议请求
    pub enabled: bool,
}

/// 设置 Suggestion Mode 放行开关请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetSuggestionModeRequest {
    /// 是否放行 Suggestion Mode 输入建议请求
    pub enabled: bool,
}

/// 客户端 Token 上报比例；enabled 供旧版管理端读取。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientTokenPassthroughResponse {
    pub enabled: bool,
    pub scale: crate::model::client_token_scale::ClientTokenScale,
}

/// 新旧写法二选一，拒绝冲突字段。
#[derive(Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum SetClientTokenPassthroughRequest {
    Scale {
        scale: crate::model::client_token_scale::ClientTokenScale,
    },
    Legacy {
        enabled: bool,
    },
}

/// 思考文本化开关查询响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThinkingAsTextResponse {
    /// 是否把 Claude Code 的 thinking 块改写为引用文本逐行展示
    pub enabled: bool,
}

/// 设置思考文本化开关请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetThinkingAsTextRequest {
    /// 是否把 Claude Code 的 thinking 块改写为引用文本逐行展示
    pub enabled: bool,
}

/// 思考折叠开关查询响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThinkingCollapseResponse {
    /// 思考块结束后是否折叠为原生可折叠 thinking 块（cli 与 Plain 样式入口均生效，依赖思考文本化）
    pub enabled: bool,
}

/// 设置思考折叠开关请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetThinkingCollapseRequest {
    /// 思考块结束后是否折叠为原生可折叠 thinking 块
    pub enabled: bool,
}

/// 会话 credits 汇总行开关查询响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShowSessionCreditsResponse {
    /// 是否在对话结束时于回复末尾展示 turn / session credits
    pub enabled: bool,
}

/// 设置会话 credits 汇总行开关请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetShowSessionCreditsRequest {
    /// 是否在对话结束时于回复末尾展示 turn / session credits
    pub enabled: bool,
}

/// 隐私脱敏开关查询响应（密钥类与个人信息类共用）
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RedactSwitchResponse {
    pub enabled: bool,
}

/// 设置隐私脱敏开关请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetRedactSwitchRequest {
    pub enabled: bool,
}

/// Kiro 请求体落盘取证开关查询响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DumpKiroBodyResponse {
    /// 是否把发往 Kiro 的请求体落盘到 app/config/kiro-body-dump/
    pub enabled: bool,
}

/// 设置 Kiro 请求体落盘取证开关请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetDumpKiroBodyRequest {
    /// 是否把发往 Kiro 的请求体落盘到 app/config/kiro-body-dump/
    pub enabled: bool,
}

/// 全局 kiro-cli 请求形态开关响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliProtocolResponse {
    /// 是否让所有账号的对话请求按 kiro-cli 形态发送
    pub enabled: bool,
}

/// 设置全局 kiro-cli 请求形态开关请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetCliProtocolRequest {
    /// 是否让所有账号的对话请求按 kiro-cli 形态发送
    pub enabled: bool,
}

/// Dump 文件列表响应
///
/// 领域类型复用 `common::dump::DumpFileMeta`（已带 camelCase serde 属性），
/// 本类型只做 HTTP 响应包裹，不重复定义同义结构。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DumpFilesResponse {
    /// 目录内符合命名规则的 dump 文件，按文件名（即时间）排序
    pub files: Vec<crate::common::dump::DumpFileMeta>,
    /// 上述文件累计字节数
    pub total_bytes: u64,
    /// 滚动清理保留的文件数上限（取自 `common::dump::MAX_DUMP_FILES`）
    pub max_files: usize,
    /// 归档总量上限，供前端判断是否提示截断（取自 `common::dump::MAX_ARCHIVE_BYTES`）
    pub max_archive_bytes: u64,
}

/// 清空 dump 落盘文件响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DumpClearResponse {
    /// 实际删除的文件个数
    pub deleted: usize,
}

/// DEBUG 日志开关查询响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugLogsResponse {
    /// 是否输出 DEBUG 级别日志（控制台 / 日志文件 / Admin 日志页三处一致）
    pub enabled: bool,
}

/// 设置 DEBUG 日志开关请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetDebugLogsRequest {
    /// 是否输出 DEBUG 级别日志
    pub enabled: bool,
}

/// 运行时配置（port / proxyUrl / writeChunkingMaxLines）查询响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeConfigResponse {
    /// 监听端口（config.json 持久化值，重启后生效）
    pub port: u16,
    /// 上游代理地址（config.json 持久化值，重启后生效；空表示未配置）
    pub proxy_url: Option<String>,
    /// 分块写入约束的行数上限（运行时当前值，0 = 不追加约束，热生效）
    pub write_chunking_max_lines: u32,
}

/// 设置运行时配置请求（字段均为可选，仅更新显式传入的字段）
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetRuntimeConfigRequest {
    /// 监听端口（1–65535，重启后生效）
    pub port: Option<u16>,
    /// 上游代理地址（空串/None = 清除；支持 http/https/socks5，重启后生效）
    pub proxy_url: Option<String>,
    /// 分块写入约束的行数上限（0 = 不追加约束，热生效，仅影响之后的新请求）
    pub write_chunking_max_lines: Option<u32>,
}

// ============ 通用响应 ============

/// 操作成功响应
#[derive(Debug, Serialize)]
pub struct SuccessResponse {
    pub success: bool,
    pub message: String,
}

impl SuccessResponse {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            success: true,
            message: message.into(),
        }
    }
}

// ============ API Key 管理 ============

/// 创建 API Key 请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateApiKeyRequest {
    /// 备注名称（如 "张三-月付"）
    pub name: String,
    /// 过期时间（可选，ISO 8601 格式）— 按日期模式
    #[serde(default)]
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
    /// 额度限制数值 — 按额度模式
    #[serde(default)]
    pub spending_limit: Option<f64>,
    /// 额度计量单位（"usd" | "credits"），不传默认 "usd"
    #[serde(default)]
    pub limit_unit: Option<String>,
    /// 有效期天数（创建即起算）
    #[serde(default)]
    pub duration_days: Option<f64>,
    /// 绑定的账号 ID 列表
    #[serde(default)]
    pub bound_credential_ids: Option<Vec<u64>>,
    /// 绑定的 Codex 账号 ID 列表
    #[serde(default)]
    pub bound_codex_ids: Option<Vec<u64>>,
}

/// 更新 API Key 请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateApiKeyRequest {
    /// 备注名称
    #[serde(default)]
    pub name: Option<String>,
    /// 启用状态
    #[serde(default)]
    pub enabled: Option<bool>,
    /// 过期时间（null 表示永不过期）
    #[serde(default, deserialize_with = "deserialize_optional_datetime")]
    pub expires_at: Option<Option<chrono::DateTime<chrono::Utc>>>,
    /// 额度限制（null 表示不限额）
    #[serde(default, deserialize_with = "deserialize_optional_f64")]
    pub spending_limit: Option<Option<f64>>,
    /// 额度计量单位（"usd" | "credits"）
    #[serde(default)]
    pub limit_unit: Option<String>,
    /// 有效期天数（null 表示永不过期）
    #[serde(default, deserialize_with = "deserialize_optional_f64")]
    pub duration_days: Option<Option<f64>>,
    /// 绑定的账号 ID 列表（null 表示清除绑定）
    #[serde(default, deserialize_with = "deserialize_optional_vec_u64")]
    pub bound_credential_ids: Option<Option<Vec<u64>>>,
    /// 绑定的 Codex 账号 ID 列表（null 表示清除绑定）
    #[serde(default, deserialize_with = "deserialize_optional_vec_u64")]
    pub bound_codex_ids: Option<Option<Vec<u64>>>,
}

/// 区分 JSON 中"字段缺失"与"字段为 null"
/// 缺失 → None（不更新），null → Some(None)（永不过期），有值 → Some(Some(dt))
fn deserialize_optional_datetime<'de, D>(
    deserializer: D,
) -> Result<Option<Option<chrono::DateTime<chrono::Utc>>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::deserialize(deserializer).map(Some)
}

/// 区分 JSON 中"字段缺失"与"字段为 null"（Vec<u64> 版本）
/// 缺失 → None（不更新），null → Some(None)（清除绑定），有值 → Some(Some(ids))
fn deserialize_optional_vec_u64<'de, D>(
    deserializer: D,
) -> Result<Option<Option<Vec<u64>>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::deserialize(deserializer).map(Some)
}

/// 区分 JSON 中"字段缺失"与"字段为 null"（f64 版本）
/// 缺失 → None（不更新），null → Some(None)（不限额），有值 → Some(Some(limit))
fn deserialize_optional_f64<'de, D>(deserializer: D) -> Result<Option<Option<f64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::deserialize(deserializer).map(Some)
}

/// 错误响应
#[derive(Debug, Serialize)]
pub struct AdminErrorResponse {
    pub error: AdminError,
}

#[derive(Debug, Serialize)]
pub struct AdminError {
    #[serde(rename = "type")]
    pub error_type: String,
    pub message: String,
}

impl AdminErrorResponse {
    pub fn new(error_type: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            error: AdminError {
                error_type: error_type.into(),
                message: message.into(),
            },
        }
    }

    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new("invalid_request", message)
    }

    pub fn authentication_error() -> Self {
        Self::new("authentication_error", "Invalid or missing admin password")
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new("not_found", message)
    }

    pub fn api_error(message: impl Into<String>) -> Self {
        Self::new("api_error", message)
    }

    pub fn internal_error(message: impl Into<String>) -> Self {
        Self::new("internal_error", message)
    }
}

// ============ 认证密钥管理 ============

/// 认证密钥查询响应（脱敏）
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthKeysResponse {
    /// Admin Password（脱敏显示）
    pub admin_psw: String,
}

/// 修改认证密钥请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetAuthKeysRequest {
    /// 新的 Admin Password（可选，不传则不修改）
    #[serde(default, alias = "adminApiKey")]
    pub admin_psw: Option<String>,
}

// ============ 支持模型 ============

/// 支持模型条目（在 /v1/models 的 Model 基础上附加官方费率倍率）
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(Deserialize))]
pub struct AdminModelItem {
    #[serde(flatten)]
    pub model: crate::anthropic::types::Model,
    /// 官方费率倍率（实时查询，无法匹配或上游调用失败时为 None）
    pub rate_multiplier: Option<f64>,
    /// 模型发布日期（`YYYY-MM-DD`）；未登记为 None，前端据此实时计算「最近新增」标记
    pub released_at: Option<String>,
    /// 官方模型描述；上游未返回或回退静态表时为 None
    pub description: Option<String>,
    /// 上游声明的输入模态（`TEXT` / `IMAGE`）；上游未返回或回退静态表时为空数组
    pub input_types: Vec<String>,
    /// 公开定价（美元 / 百万 tokens）；仅用于页面展示，不参与计费，智能路由伪模型为 None
    pub pricing: Option<super::model_pricing::ModelPricing>,
}

/// 支持模型列表响应
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(Deserialize))]
pub struct AdminModelsResponse {
    pub object: String,
    pub data: Vec<AdminModelItem>,
}

// ============ 测试连接 ============

/// `GET /api/admin/credentials/{id}/test-connection` 的 SSE 事件负载
///
/// 事件名由 SSE 的 `event:` 行给出（`start` / `delta` / `usage` / `done` / `error`），
/// 本结构只承载数据部分，因此不再重复序列化事件名。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestConnectionEvent {
    /// 增量可见文本（`delta`）或错误原文（`error`）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// 实际测试的 Kiro 侧模型 ID（`start`）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// 端到端耗时（毫秒，`done`）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// 首字延迟（毫秒，`done`；无可见输出时为 None）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_token_ms: Option<u64>,
    /// 上游 credits（`usage` / `done`）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credits: Option<f64>,
    /// 是否正常读到上游流末尾（`done`）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
}

// ============ 更新日志 ============

/// 中英双语文案
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(Deserialize))]
pub struct AdminBilingualText {
    pub zh: String,
    pub en: String,
}

/// 更新日志分类分组
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(Deserialize))]
pub struct AdminReleaseNoteGroup {
    pub title_zh: String,
    pub title_en: String,
    pub items: Vec<AdminBilingualText>,
}

/// 单个版本的更新日志条目
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(Deserialize))]
pub struct AdminReleaseNote {
    pub version: String,
    pub is_latest: bool,
    pub groups: Vec<AdminReleaseNoteGroup>,
}

/// 更新日志列表响应
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(Deserialize))]
pub struct AdminReleaseNotesResponse {
    pub object: String,
    pub data: Vec<AdminReleaseNote>,
}

// ============ Kiro OAuth 登录 ============

/// Social 登录发起响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartKiroSocialLoginResponse {
    /// 门户授权链接
    pub auth_url: String,
    /// 会话标识（即 state）
    pub session: String,
    /// 授权请求使用的 redirect_uri
    pub redirect_uri: String,
}

/// Social 登录完成请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FinishKiroSocialLoginRequest {
    /// 用户从地址栏粘贴的完整回调 URL
    pub callback_url: String,
}

/// 设备码登录发起请求
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartKiroDeviceLoginRequest {
    /// Enterprise 的 startUrl；为空时使用 Builder ID 默认值
    #[serde(default)]
    pub start_url: Option<String>,
    /// OIDC region；为空时使用 us-east-1
    #[serde(default)]
    pub region: Option<String>,
}

/// 设备码登录发起响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartKiroDeviceLoginResponse {
    /// 会话标识
    pub session: String,
    /// 展示给用户的设备码
    pub user_code: String,
    /// 授权验证页地址
    pub verification_uri_complete: String,
    /// 建议轮询间隔（秒）
    pub interval: u64,
    /// 剩余有效期（秒，字符串形式保持与前端既有类型一致）
    pub expires_at: String,
}

/// 设备码轮询请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KiroDevicePollRequest {
    pub session: String,
}

/// 设备码轮询状态
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum KiroDevicePollStatus {
    /// 用户尚未批准
    Pending,
    /// 已批准并完成建号
    Completed,
}

/// 设备码轮询响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KiroDevicePollResponse {
    pub status: KiroDevicePollStatus,
    /// 建议轮询间隔（秒）
    pub interval: u64,
    /// 上游要求降低轮询频率（增量由前端计算）
    pub slow_down: bool,
    /// 完成时的新账号 ID
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential_id: Option<u64>,
    /// 完成时的成功消息
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}
