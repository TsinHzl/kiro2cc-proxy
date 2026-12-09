// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! KiroCredentials 行为方法：region/端点/代理解析、ARN 补全、订阅判断

use crate::http_client::ProxyConfig;
use crate::model::config::Config;

use super::model::{
    BUILDER_ID_PLACEHOLDER_PROFILE_ARN, ENTERPRISE_FALLBACK_PROFILE_ARN_EU,
    ENTERPRISE_FALLBACK_PROFILE_ARN_US, KiroCredentials, canonicalize_auth_method_value,
    fallback_profile_arn_value,
};

impl KiroCredentials {
    /// 特殊值：显式不使用代理
    pub const PROXY_DIRECT: &'static str = "direct";

    /// 获取默认凭证文件路径
    pub fn default_credentials_path() -> &'static str {
        "credentials.json"
    }

    /// 获取有效的 Auth Region（用于 Token 刷新）
    /// 优先级：账号.auth_region > 账号.region > config.auth_region > config.region
    pub fn effective_auth_region<'a>(&'a self, config: &'a Config) -> &'a str {
        self.auth_region
            .as_deref()
            .or(self.region.as_deref())
            .unwrap_or(config.effective_auth_region())
    }

    /// 获取有效的 API Region（用于 API 请求）
    /// 优先级：账号.api_region > config.api_region > config.region
    pub fn effective_api_region<'a>(&'a self, config: &'a Config) -> &'a str {
        self.api_region
            .as_deref()
            .unwrap_or(config.effective_api_region())
    }

    /// 获取账号的多端点列表（多端点 LB 使用）
    ///
    /// - 未配置 / `None` / 空 Vec → 全部 4 个端点（按 `Endpoint::default_order`）
    /// - 配置 → 首选端点在前 + 剩余端点按默认顺序去重追加
    pub fn effective_endpoints(&self, region: &str) -> Vec<crate::kiro::endpoint::Endpoint> {
        use crate::kiro::endpoint::{Endpoint, EndpointName};

        let defaults: Vec<EndpointName> = Endpoint::default_order().to_vec();

        let preferred = match &self.endpoint {
            Some(v) if !v.is_empty() => v.clone(),
            _ => return Endpoint::all(region).to_vec(),
        };

        // 去重（保留首次出现顺序）+ 过滤未知 enum 变体（serde 已保证，理论不可达）
        let mut seen = std::collections::HashSet::new();
        let mut result: Vec<EndpointName> = Vec::with_capacity(4);
        for name in preferred.into_iter().chain(defaults) {
            if seen.insert(name) {
                result.push(name);
            }
        }
        result
            .into_iter()
            .map(|n| Endpoint::by_name(n, region))
            .collect()
    }

    /// 获取有效的代理配置
    /// 优先级：账号代理 > 全局代理 > 无代理
    /// 特殊值 "direct" 表示显式不使用代理（即使全局配置了代理）
    pub fn effective_proxy(&self, global_proxy: Option<&ProxyConfig>) -> Option<ProxyConfig> {
        match self.proxy_url.as_deref() {
            Some(url) if url.eq_ignore_ascii_case(Self::PROXY_DIRECT) => None,
            Some(url) => {
                let mut proxy = ProxyConfig::new(url);
                if let (Some(username), Some(password)) =
                    (&self.proxy_username, &self.proxy_password)
                {
                    proxy = proxy.with_auth(username, password);
                }
                Some(proxy)
            }
            None => global_proxy.cloned(),
        }
    }

    /// 从 JSON 字符串解析凭证
    #[cfg(test)]
    pub fn from_json(json_string: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json_string)
    }

    /// 序列化为格式化的 JSON 字符串
    #[cfg(test)]
    pub fn to_pretty_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    pub fn canonicalize_auth_method(&mut self) {
        let auth_method = match &self.auth_method {
            Some(m) => m,
            None => return,
        };

        let canonical = canonicalize_auth_method_value(auth_method);
        if canonical != auth_method {
            self.auth_method = Some(canonical.to_string());
        }
    }

    /// 缺失或为空字符串（脏数据）时按账号类型自动补全 fallback ARN（social → 固定
    /// Social ARN、idc/builder_id → BuilderId 占位符），随凭据持久化后供数据面与
    /// 控制面（额度查询/订阅展示/模型列表）所有路径统一使用。
    ///
    /// external_idp（企业 IdC）及未知类型不补全：真实 ARN 因租户而异，
    /// 缺失属确定性配置缺陷，保留 None 交由数据面 400 触发 ProfileArnMissing 禁用。
    /// 已有非空 profile_arn（含用户显式填写）时不覆盖，返回 false。
    pub fn fill_missing_profile_arn(&mut self) -> bool {
        if self.profile_arn.as_deref().is_some_and(|s| !s.is_empty()) {
            return false;
        }
        match fallback_profile_arn_value(self) {
            Some(arn) => {
                self.profile_arn = Some(arn.to_string());
                true
            }
            None => false,
        }
    }

    /// 是否 idc 账号（含 BuilderId 与企业版 IdC，二者共用 OIDC clientId/clientSecret 刷新）
    ///
    /// 与 `refresh_token` 的判定保持一致：显式声明的 `auth_method` 优先；
    /// 缺失（`None`）时，clientId 与 clientSecret 均存在则按 idc 处理（配置文件允许省略 authMethod）。
    pub fn is_idc(&self) -> bool {
        match self.auth_method.as_deref() {
            Some(m) => canonicalize_auth_method_value(m.trim()) == "idc",
            None => self.client_id.is_some() && self.client_secret.is_some(),
        }
    }

    /// profileArn 缺失、为空，或只是代理自带的占位 / 备用 ARN（BuilderId 占位符、企业备用 ARN），
    /// 不是该账号租户自己的真实 ARN。
    ///
    /// 企业版 IdC 账号在这种状态下可能无法通过额度/对话请求，需要先用
    /// `ListAvailableProfiles` 发现真实 ARN（issue #43）。
    pub fn has_no_real_profile_arn(&self) -> bool {
        match self.profile_arn.as_deref().map(str::trim) {
            None | Some("") => true,
            Some(arn) => [
                BUILDER_ID_PLACEHOLDER_PROFILE_ARN,
                ENTERPRISE_FALLBACK_PROFILE_ARN_US,
                ENTERPRISE_FALLBACK_PROFILE_ARN_EU,
            ]
            .contains(&arn),
        }
    }

    /// 是否 External IdP 账号（Microsoft Entra ID / Azure AD 等企业 SSO）
    ///
    /// 与 `refresh_token` 的判定保持一致：`AzureAD` / `EntraID` 会先归一为
    /// `external_idp`，因此这里统一走 `canonicalize_auth_method_value`。
    pub fn is_external_idp(&self) -> bool {
        self.auth_method.as_deref().is_some_and(|m| {
            canonicalize_auth_method_value(m.trim()).eq_ignore_ascii_case("external_idp")
        })
    }

    /// External IdP 账号在控制面/数据面请求中需要携带的 `TokenType` 值。
    ///
    /// Kiro 控制面（ListAvailableModels / getUsageLimits / ListAvailableProfiles）
    /// 与 MCP 请求同样要求该头；缺失时上游返回 `Invalid token`。
    pub fn external_idp_token_type(&self) -> Option<&'static str> {
        self.is_external_idp().then_some("EXTERNAL_IDP")
    }

    /// 是否企业版 IdC 租户账号：IdC 登录且持有租户自己的真实 profileArn
    ///
    /// 这类账号由组织授权，不会是 Free；个人 BuilderId 使用的是代理占位 ARN，不在此列。
    /// 企业版的 `getUsageLimits` 可能不返回订阅标题，此时用它判断账号等级。
    pub fn is_tenant_idc(&self) -> bool {
        self.is_idc() && !self.has_no_real_profile_arn()
    }

    /// 是否企业租户身份：IdC 或 External IdP，且持有租户自己的真实 profileArn
    ///
    /// External IdP（Microsoft Entra ID / Azure AD）与 IdC 一样由组织授权，
    /// 不能按「订阅等级未知」排除出 Opus 路由。真实 profileArn 仍是从
    /// `ListAvailableProfiles` 发现后才能确认租户身份（与 IdC 一致）。
    pub fn is_tenant_identity(&self) -> bool {
        (self.is_idc() || self.is_external_idp()) && !self.has_no_real_profile_arn()
    }

    /// 检查账号是否支持 Opus 模型
    ///
    /// - 有订阅标题：非 Free 才支持（标题含 FREE 一律不支持）
    /// - 无订阅标题：企业版 IdC 租户账号或 External IdP 企业账号
    ///   （见 [`Self::is_tenant_identity`]）支持，其余等级未知的账号
    ///   （含个人 BuilderId）仍不支持
    pub fn supports_opus(&self) -> bool {
        match self
            .subscription_title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
        {
            Some(title) => !title.to_uppercase().contains("FREE"),
            None => self.is_tenant_identity(),
        }
    }
}
