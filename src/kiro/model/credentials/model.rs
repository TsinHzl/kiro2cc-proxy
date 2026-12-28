// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Kiro OAuth 凭证数据模型
//!
//! 支持从 Kiro IDE 的凭证文件加载，使用 Social 认证方式
//! 支持单账号和多账号配置格式

use serde::{Deserialize, Serialize};

/// serde 默认值：字段缺失时取 true（thinking adaptive 默认开启）
fn default_true() -> bool {
    true
}

/// Kiro OAuth 凭证
#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct KiroCredentials {
    /// 账号唯一标识符（自增 ID）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,

    /// 访问令牌
    ///
    /// - Social / external_idp 账号：即为上游返回的 accessToken
    /// - IdC 账号：存放的是 AWS SSO OIDC `/token` 响应中的 `idToken`（JWT），
    ///   因为 Q 数据面接口（`generateAssistantResponse` 等）只接受 idToken。
    ///   控制面接口（如 `getUsageLimits`）需要的是 `sso_access_token` 字段。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,

    /// IdC 账号专用：AWS SSO OIDC `/token` 响应中的 `accessToken`（SSO portal session token）
    ///
    /// 仅 IdC 认证方式会填充此字段。用于 `getUsageLimits` 等 Q 控制面接口的鉴权，
    /// 与 `access_token`（此场景下存放的是 idToken，用于数据面接口）区分。
    /// 旧版本 credentials.json 不含此字段，反序列化时为 `None`，向后兼容。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sso_access_token: Option<String>,

    /// 刷新令牌
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,

    /// Profile ARN
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_arn: Option<String>,

    /// 过期时间 (RFC3339 格式)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,

    /// 认证方式 (social / idc)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_method: Option<String>,

    /// OIDC Client ID (IdC / external_idp 认证需要)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,

    /// OIDC Client Secret (IdC 认证需要；external_idp 公共客户端不填)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,

    /// IdP 标识（如 "AzureAD"），仅 external_idp 使用
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,

    /// IdP token 刷新端点（external_idp 必填）
    /// 示例：https://login.microsoftonline.com/<tenant>/oauth2/v2.0/token
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_endpoint: Option<String>,

    /// OAuth2 scope（external_idp 使用；需含 offline_access）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scopes: Option<String>,

    /// 账号优先级（数字越小优先级越高，默认为 0）
    #[serde(default)]
    #[serde(skip_serializing_if = "is_zero")]
    pub priority: u32,

    /// 账号级每分钟最大请求数（超出时排队等待），0 表示不限制
    #[serde(default)]
    #[serde(skip_serializing_if = "is_zero")]
    pub max_rpm: u32,

    /// 账号级 Region 配置（用于 OIDC token 刷新）
    /// 未配置时回退到 config.json 的全局 region
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,

    /// 账号级 Auth Region（用于 Token 刷新）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_region: Option<String>,

    /// 账号级 API Region（用于 API 请求）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_region: Option<String>,

    /// 账号级 Machine ID 配置（可选）
    /// 未配置时回退到 config.json 的 machineId；都未配置时由 refreshToken 派生
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine_id: Option<String>,

    /// 用户邮箱（从 Anthropic API 获取）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,

    /// 用户昵称/备注名（用于前端显示）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,

    /// 订阅等级（KIRO PRO+ / KIRO FREE 等）
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(default)]
    pub subscription_title: Option<String>,

    /// 账号级代理 URL（可选）
    /// 支持 http/https/socks5 协议
    /// 特殊值 "direct" 表示显式不使用代理（即使全局配置了代理）
    /// 未配置时回退到全局代理配置
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_url: Option<String>,

    /// 账号级代理认证用户名（可选）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_username: Option<String>,

    /// 账号级代理认证密码（可选）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_password: Option<String>,

    /// 账号是否被禁用（默认为 false）
    #[serde(default)]
    pub disabled: bool,

    /// 账号级端点首选项（多端点 LB 使用）
    ///
    /// - 未配置 / 空 → 使用全部 4 个端点（按 `Endpoint::default_order`）
    /// - 仅声明首选端点 → 首选在首 + 剩余端点按默认顺序去重追加
    /// - 非法值（如 `"invalid_endpoint"`）→ serde 反序列化时忽略该项，等价于未配置
    ///
    /// 示例：`["runtime", "codewhisperer"]` → `[Runtime, Codewhisperer, Ide, Amazonq]`
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub endpoint: Option<Vec<crate::kiro::endpoint::EndpointName>>,

    /// 账号级 thinking adaptive 注入开关（默认为 true）
    ///
    /// 开启后，当客户端请求携带 `thinking: {"type": "adaptive"}` 且路由到该账号时，
    /// provider 会向 Kiro 上游的 `additionalModelRequestFields` 注入
    /// `thinking: {"type": "adaptive"}`（恢复该账号的 thinking 调度，响应变慢）。
    /// 关闭时与 v3.3.0 以来"不发 thinking 字段"的行为完全一致。
    ///
    /// 字段缺失时按 [`default_true`] 取 true：仅对**从未落盘过**该字段的账号生效
    /// —— `persist_credentials()` 一旦执行即把当前值显式写回，此后缺失状态不再存在。
    #[serde(default = "default_true")]
    pub thinking_adaptive: bool,

    /// 账号级按套餐总额百分比保留底线（可选，范围 `(0, 100)`，例如 `20.0` 表示至少保留 20% 额度）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserve_percent: Option<f64>,

    /// 账号级按固定 credits 保留底线（可选，范围 `> 0`，例如 `1000.0` 表示至少保留 1000 credits）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserve_credits: Option<f64>,
    /// 账号添加时间（RFC3339 格式，前端展示「添加日期」）
    ///
    /// 新增账号时写入；旧版 credentials.json 不含此字段，加载时补写当前时间
    /// （与真实历史添加时间近似，非精确值）。
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(default)]
    pub created_at: Option<String>,
}

impl KiroCredentials {
    /// 是否配置了有效的账号级保留额度保护（按百分比或固定 credits 任一有效即可）
    pub fn has_reserve_limit(&self) -> bool {
        self.reserve_percent
            .is_some_and(|p| p.is_finite() && p > 0.0 && p < 100.0)
            || self
                .reserve_credits
                .is_some_and(|c| c.is_finite() && c > 0.0)
    }

    /// 保留规则的确定性指纹（用于持久化 `QuotaLimitReached` 时绑定规则版本；
    /// 重启后若 `credentials.json` 中的规则已调低、调高或清空，启动校验可识别并重新校准）
    pub fn reserve_rule_fingerprint(&self) -> Option<String> {
        if !self.has_reserve_limit() {
            return None;
        }
        let p = self
            .reserve_percent
            .filter(|v| v.is_finite() && *v > 0.0 && *v < 100.0)
            .map(|v| format!("{:.6}", v))
            .unwrap_or_default();
        let c = self
            .reserve_credits
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| format!("{:.6}", v))
            .unwrap_or_default();
        Some(format!("{}|{}", p, c))
    }
}

/// 对邮箱做部分掩码（保留首字符与域名，如 u***@example.com）
fn mask_email(email: &str) -> String {
    match email.split_once('@') {
        Some((local, domain)) => match local.chars().next() {
            Some(first) => format!("{first}***@{domain}"),
            None => format!("***@{domain}"),
        },
        None => "[REDACTED]".to_string(),
    }
}

impl std::fmt::Debug for KiroCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let redact = |v: &Option<String>| v.as_ref().map(|_| "[REDACTED]");
        let masked_email = self.email.as_deref().map(mask_email);
        f.debug_struct("KiroCredentials")
            .field("id", &self.id)
            .field("access_token", &redact(&self.access_token))
            .field("sso_access_token", &redact(&self.sso_access_token))
            .field("refresh_token", &redact(&self.refresh_token))
            .field("profile_arn", &self.profile_arn)
            .field("expires_at", &self.expires_at)
            .field("auth_method", &self.auth_method)
            .field("client_id", &self.client_id)
            .field("client_secret", &redact(&self.client_secret))
            .field("priority", &self.priority)
            .field("region", &self.region)
            .field("auth_region", &self.auth_region)
            .field("api_region", &self.api_region)
            .field("machine_id", &self.machine_id)
            .field("email", &masked_email)
            .field("nickname", &self.nickname)
            .field("subscription_title", &self.subscription_title)
            .field(
                "proxy_url",
                &self
                    .proxy_url
                    .as_deref()
                    .map(crate::http_client::redact_proxy_url),
            )
            .field("proxy_username", &self.proxy_username)
            .field("proxy_password", &redact(&self.proxy_password))
            .field("disabled", &self.disabled)
            .field("thinking_adaptive", &self.thinking_adaptive)
            .field("max_rpm", &self.max_rpm)
            .field("reserve_percent", &self.reserve_percent)
            .field("reserve_credits", &self.reserve_credits)
            .field("created_at", &self.created_at)
            .finish()
    }
}

/// 判断是否为零（用于跳过序列化）
fn is_zero(value: &u32) -> bool {
    *value == 0
}

pub(crate) fn canonicalize_auth_method_value(value: &str) -> &str {
    if value.eq_ignore_ascii_case("idc")
        || value.eq_ignore_ascii_case("builder-id")
        || value.eq_ignore_ascii_case("iam")
    {
        "idc"
    } else if value.eq_ignore_ascii_case("azuread") || value.eq_ignore_ascii_case("entraid") {
        "external_idp"
    } else {
        value
    }
}

/// Kiro IDE 源码 FixedProfileArns 给 BuilderId 账号硬编码的占位 profileArn。
/// 上游对几乎所有请求都要求 profileArn 字段存在，BuilderId 用此固定值即可。
pub(crate) const BUILDER_ID_PLACEHOLDER_PROFILE_ARN: &str =
    "arn:aws:codewhisperer:us-east-1:638616132270:profile/AAAACCCCXXXX";

/// Social 登录（Github/Google）账号共用的固定 profileArn。
pub(crate) const SOCIAL_PROFILE_ARN: &str =
    "arn:aws:codewhisperer:us-east-1:699475941385:profile/EHGA3GRVQMUK";

/// 企业版（provider=Enterprise）账号自动发现 profileArn 失败时的备用 ARN（按区域）。
///
/// 来源：Kiro-account-manager `getEnterpriseFallbackArn`（其更新日志称为“Enterprise 备用 ARN”）。
/// 它不像上面两个常量那样标注为 Kiro IDE `FixedProfileArns`，本仓库未用真实企业账号验证，
/// 只作为 `ListAvailableProfiles` 发现失败后的最后手段，且仅对声明 provider=Enterprise 的账号生效；
/// 一旦发现到真实 ARN（持久化后）会被取代。
pub(crate) const ENTERPRISE_FALLBACK_PROFILE_ARN_US: &str =
    "arn:aws:codewhisperer:us-east-1:610548660232:profile/VNECVYCYYAWN";
pub(crate) const ENTERPRISE_FALLBACK_PROFILE_ARN_EU: &str =
    "arn:aws:codewhisperer:eu-central-1:610548660232:profile/VNECVYCYYAWN";

/// 无 profile_arn 账号按账号类型推导的 fallback ARN（对齐 Kiro IDE FixedProfileArns 行为）。
///
/// - social → 固定 Social ARN
/// - idc → BuilderId 占位符（本仓库将 builder-id 归一化为 idc，且
///   BuilderId 账号同样以 OIDC clientId/clientSecret 刷新，无法进一步区分；
///   Kiro IDE 对该类账号即使用此占位符）
/// - provider 声明为 Enterprise 的账号 → 区域化的企业备用 ARN（见
///   [`ENTERPRISE_FALLBACK_PROFILE_ARN_US`]）。BuilderId 占位符属于另一个 AWS 账号，
///   用在企业账号上会被上游拒绝（issue #43），因此不能落入下面的 idc 分支
/// - external_idp（企业 IdC）及未知/未归一化值（含空字符串，视为未知类型）
///   → None：真实 ARN 因租户而异
pub(crate) fn fallback_profile_arn_value(credentials: &KiroCredentials) -> Option<&'static str> {
    if credentials
        .provider
        .as_deref()
        .is_some_and(|p| p.trim().eq_ignore_ascii_case("enterprise"))
    {
        let region = credentials
            .api_region
            .as_deref()
            .or(credentials.region.as_deref())
            .unwrap_or("us-east-1");
        return Some(if region.trim().to_ascii_lowercase().starts_with("eu-") {
            ENTERPRISE_FALLBACK_PROFILE_ARN_EU
        } else {
            ENTERPRISE_FALLBACK_PROFILE_ARN_US
        });
    }
    let auth_method = credentials
        .auth_method
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if credentials.client_id.is_some() && credentials.client_secret.is_some() {
                "idc"
            } else {
                "social"
            }
        });
    match auth_method.trim().to_ascii_lowercase().as_str() {
        "social" => Some(SOCIAL_PROFILE_ARN),
        "idc" | "builder_id" => Some(BUILDER_ID_PLACEHOLDER_PROFILE_ARN),
        _ => None,
    }
}
