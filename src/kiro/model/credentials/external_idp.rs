// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! External IdP（当前仅 Microsoft Entra ID）导入校验与端点安全约束。
//!
//! 导入链路接受 KAM / Kiro IDE 导出的 `external_idp` 凭据。这里的职责是尽早
//! 拒绝字段缺失或互相矛盾的配置，避免把 refreshToken 发到非预期端点：
//!
//! - `clientId` 必须是 UUID（Entra 应用 ID）；
//! - `tokenEndpoint` / `issuerUrl` 必须属于 Microsoft Entra 登录云，且同一租户；
//! - `scopes` 必须包含 `offline_access` 与至少一个 `api://<clientId>/codewhisperer:*`；
//! - `profileArn` 必填（External IdP 的 profile 无法通过 ListAvailableProfiles 可靠枚举）；
//! - `provider` 为空时归一化为 `AzureAD`。

use std::net::IpAddr;
use std::str::FromStr;

use reqwest::Url;

/// Microsoft Entra 登录云（公有云 / GovCloud / 世纪互联）
const ENTRA_HOSTS: [&str; 3] = [
    "login.microsoftonline.com",
    "login.microsoftonline.us",
    "login.partner.microsoftonline.cn",
];

/// Kiro 资源 scope 后缀（必须带 `api://<clientId>/` 前缀）
const KIRO_IDP_SCOPES: [&str; 5] = [
    "codewhisperer:completions",
    "codewhisperer:analysis",
    "codewhisperer:conversations",
    "codewhisperer:transformations",
    "codewhisperer:taskassist",
];

/// OIDC 标准 scope（Entra 不要求 `email`，但允许）
const STANDARD_SCOPES: [&str; 4] = ["openid", "profile", "email", "offline_access"];

/// 规范化后的 external_idp 导入字段
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExternalIdpImport {
    /// 小写归一化后的 Entra 应用 ID
    pub(crate) client_id: String,
    /// 规范化后的 token 端点
    pub(crate) token_endpoint: String,
    /// 由 token 端点推导/校验后的 issuer（当前不持久化，仅用于一致性校验）
    pub(crate) issuer_url: String,
    /// 去重并校验后的 scope 串
    pub(crate) scopes: String,
    /// 校验通过的 Profile ARN
    pub(crate) profile_arn: String,
    /// 归一化后的 IdP 标识
    pub(crate) provider: String,
}

/// 校验并规范化 external_idp 导入字段。
///
/// `token_endpoint` 与 `issuer_url` 至少提供一个；只给 issuer 时按 Entra 规则
/// 推导 token 端点。两者都给时必须指向同一租户。
pub(crate) fn prepare_external_idp_import(
    client_id: Option<&str>,
    token_endpoint: Option<&str>,
    issuer_url: Option<&str>,
    scopes: Option<&str>,
    profile_arn: Option<&str>,
    provider: Option<&str>,
) -> Result<ExternalIdpImport, String> {
    let client_id = client_id
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "external_idp 账号缺少 clientId".to_string())?;
    let client_id = client_id.to_ascii_lowercase();
    if uuid::Uuid::parse_str(&client_id).is_err() {
        return Err(format!("clientId 不是合法的 UUID: {client_id}"));
    }

    let endpoint = match (token_endpoint, issuer_url) {
        (Some(token), Some(issuer)) => {
            let token = parse_entra_token_endpoint(token)?;
            let issuer = parse_entra_issuer(issuer)?;
            if !token.host.eq_ignore_ascii_case(&issuer.host)
                || !token.tenant.eq_ignore_ascii_case(&issuer.tenant)
            {
                return Err("tokenEndpoint 与 issuerUrl 不属于同一 Entra 租户".to_string());
            }
            token
        }
        (Some(token), None) => parse_entra_token_endpoint(token)?,
        (None, Some(issuer)) => parse_entra_issuer(issuer)?,
        (None, None) => {
            return Err("external_idp 账号缺少 tokenEndpoint（或 issuerUrl）".to_string());
        }
    };

    let scopes = validate_entra_scopes(scopes, &client_id)?;
    let profile_arn = validate_profile_arn(profile_arn)?;
    let provider = normalize_provider(provider);

    Ok(ExternalIdpImport {
        client_id,
        token_endpoint: endpoint.token_endpoint,
        issuer_url: endpoint.issuer_url,
        scopes,
        profile_arn,
        provider,
    })
}

/// refresh 前对 tokenEndpoint 做基础安全校验（允许非 Microsoft IdP，向后兼容）。
///
/// 非 loopback 主机只允许 https + 443 + 非 IP 字面量；loopback 主机（`localhost` /
/// `127.0.0.1` / `::1`）允许 http 与任意端口，便于本地 mock 与本地 IdP 联调。
/// 所有主机都拒绝 userinfo / query / fragment。Microsoft 账号的租户绑定由
/// [`prepare_external_idp_import`] 负责。
pub(crate) fn validate_external_idp_token_endpoint(raw: &str) -> Result<(), String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("URL 为空".to_string());
    }
    let url = Url::parse(raw).map_err(|e| format!("URL 无法解析: {e}"))?;
    reject_forbidden_components(&url)?;
    let host = url.host_str().ok_or_else(|| "URL 缺少主机名".to_string())?;
    if is_loopback_host(host) {
        if url.scheme() != "http" && url.scheme() != "https" {
            return Err("URL 必须使用 http 或 https".to_string());
        }
    } else {
        if url.scheme() != "https" {
            return Err("URL 必须使用 https".to_string());
        }
        if url.port_or_known_default() != Some(443) {
            return Err("URL 必须使用默认 https 端口（443）".to_string());
        }
        if is_ip_literal_host(host) {
            return Err("URL 不允许使用 IP 地址".to_string());
        }
    }
    if path_segments(&url).iter().all(String::is_empty) {
        return Err("tokenEndpoint 缺少路径".to_string());
    }
    Ok(())
}

fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host == "127.0.0.1"
        || host == "::1"
        || host == "[::1]"
}

/// URL 主机是否为 IP 字面量。
///
/// `Url::host_str()` 对 IPv6 返回带方括号的 `[2001:db8::1]`，直接
/// `IpAddr::from_str` 会失败；这里先剥掉方括号再解析，覆盖 IPv4 与 IPv6。
fn is_ip_literal_host(host: &str) -> bool {
    let bare = host
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(host);
    IpAddr::from_str(bare).is_ok()
}

fn reject_forbidden_components(url: &Url) -> Result<(), String> {
    if !url.username().is_empty() || url.password().is_some() {
        return Err("URL 不能包含用户信息".to_string());
    }
    if url.query().is_some() {
        return Err("URL 不能包含查询参数".to_string());
    }
    if url.fragment().is_some() {
        return Err("URL 不能包含 fragment".to_string());
    }
    Ok(())
}

/// Entra 端点解析结果
#[derive(Debug, Clone)]
struct EntraEndpoint {
    host: String,
    tenant: String,
    token_endpoint: String,
    issuer_url: String,
}

fn parse_entra_token_endpoint(raw: &str) -> Result<EntraEndpoint, String> {
    let url = parse_https_url(raw, true)?;
    let segments = path_segments(&url);
    if segments.len() != 4
        || segments[1] != "oauth2"
        || segments[2] != "v2.0"
        || segments[3] != "token"
    {
        return Err(
            "tokenEndpoint 必须形如 https://login.microsoftonline.com/<tenant>/oauth2/v2.0/token"
                .to_string(),
        );
    }
    build_entra_endpoint(&url, segments[0].clone())
}

fn parse_entra_issuer(raw: &str) -> Result<EntraEndpoint, String> {
    let url = parse_https_url(raw, true)?;
    let segments = path_segments(&url);
    if segments.len() != 2 || segments[1] != "v2.0" {
        return Err(
            "issuerUrl 必须形如 https://login.microsoftonline.com/<tenant>/v2.0".to_string(),
        );
    }
    build_entra_endpoint(&url, segments[0].clone())
}

fn build_entra_endpoint(url: &Url, tenant: String) -> Result<EntraEndpoint, String> {
    validate_tenant(&tenant)?;
    let host = url
        .host_str()
        .ok_or_else(|| "URL 缺少主机名".to_string())?
        .to_ascii_lowercase();
    Ok(EntraEndpoint {
        token_endpoint: format!("https://{host}/{tenant}/oauth2/v2.0/token"),
        issuer_url: format!("https://{host}/{tenant}/v2.0"),
        host,
        tenant,
    })
}

/// 解析并校验 https URL。
///
/// `require_entra_host = true` 时只接受 Microsoft Entra 登录云主机。
fn parse_https_url(raw: &str, require_entra_host: bool) -> Result<Url, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("URL 为空".to_string());
    }
    let url = Url::parse(raw).map_err(|e| format!("URL 无法解析: {e}"))?;
    if url.scheme() != "https" {
        return Err("URL 必须使用 https".to_string());
    }
    reject_forbidden_components(&url)?;
    if url.port_or_known_default() != Some(443) {
        return Err("URL 必须使用默认 https 端口（443）".to_string());
    }
    let host = url.host_str().ok_or_else(|| "URL 缺少主机名".to_string())?;
    if is_ip_literal_host(host) {
        return Err("URL 不允许使用 IP 地址".to_string());
    }
    if require_entra_host
        && !ENTRA_HOSTS
            .iter()
            .any(|allowed| host.eq_ignore_ascii_case(allowed))
    {
        return Err(format!(
            "不支持的 IdP 主机: {host}（当前仅支持 Microsoft Entra ID）"
        ));
    }
    Ok(url)
}

fn path_segments(url: &Url) -> Vec<String> {
    url.path_segments()
        .map(|segments| segments.map(str::to_string).collect())
        .unwrap_or_default()
}

fn validate_tenant(tenant: &str) -> Result<(), String> {
    let tenant = tenant.trim();
    if tenant.is_empty() || tenant.len() > 253 {
        return Err("issuer / tokenEndpoint 中的 tenant 非法".to_string());
    }
    if uuid::Uuid::parse_str(tenant).is_ok() {
        return Ok(());
    }
    // 兼容租户域名（如 contoso.onmicrosoft.com），但拒绝路径穿越与空标签
    let domain_like = tenant
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        && !tenant.starts_with('.')
        && !tenant.ends_with('.')
        && !tenant.contains("..");
    if domain_like {
        Ok(())
    } else {
        Err(format!("issuer / tokenEndpoint 中的 tenant 非法: {tenant}"))
    }
}

fn validate_entra_scopes(raw: Option<&str>, client_id: &str) -> Result<String, String> {
    let raw = raw
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "external_idp 账号缺少 scopes".to_string())?;

    let prefix = format!("api://{client_id}/");
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut has_offline_access = false;
    let mut has_kiro_scope = false;

    for scope in raw.split_whitespace() {
        if !seen.insert(scope) {
            continue;
        }
        if STANDARD_SCOPES.contains(&scope) {
            has_offline_access |= scope == "offline_access";
        } else if let Some(rest) = scope
            .to_ascii_lowercase()
            .strip_prefix(&prefix)
            .map(str::to_string)
        {
            if !KIRO_IDP_SCOPES.contains(&rest.as_str()) {
                return Err(format!("不支持的 Kiro scope: {scope}"));
            }
            has_kiro_scope = true;
        } else {
            return Err(format!("不支持的 scope: {scope}"));
        }
        out.push(scope);
    }

    if out.len() > 16 {
        return Err("scopes 超过 16 个".to_string());
    }
    if !has_offline_access {
        return Err("scopes 必须包含 offline_access".to_string());
    }
    if !has_kiro_scope {
        return Err(format!(
            "scopes 必须包含至少一个 api://{client_id}/codewhisperer:* scope"
        ));
    }
    Ok(out.join(" "))
}

fn validate_profile_arn(raw: Option<&str>) -> Result<String, String> {
    let arn = raw
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            "external_idp 账号必须填写 profileArn（可从 Kiro IDE 的 profile.json 获取）".to_string()
        })?;
    let parts: Vec<&str> = arn.split(':').collect();
    if parts.len() != 6 || parts[0] != "arn" || parts[1] != "aws" || parts[2] != "codewhisperer" {
        return Err(
            "profileArn 格式非法，应形如 arn:aws:codewhisperer:<region>:<account-id>:profile/<id>"
                .to_string(),
        );
    }
    let resource_id = parts[5].strip_prefix("profile/").unwrap_or_default();
    if parts[3].is_empty() || parts[4].is_empty() || resource_id.is_empty() {
        return Err(
            "profileArn 格式非法，应形如 arn:aws:codewhisperer:<region>:<account-id>:profile/<id>"
                .to_string(),
        );
    }
    Ok(arn.to_string())
}

fn normalize_provider(raw: Option<&str>) -> String {
    match raw.map(str::trim).filter(|v| !v.is_empty()) {
        None => "AzureAD".to_string(),
        Some(value)
            if value.eq_ignore_ascii_case("azuread")
                || value.eq_ignore_ascii_case("entraid")
                || value.eq_ignore_ascii_case("externalidp") =>
        {
            "AzureAD".to_string()
        }
        Some(value) => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLIENT_ID: &str = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
    const TENANT_ID: &str = "11111111-2222-4333-8444-555555555555";
    const PROFILE_ARN: &str = "arn:aws:codewhisperer:us-east-1:123456789012:profile/TENANTPROFILE";

    fn scopes() -> String {
        format!(
            "api://{CLIENT_ID}/codewhisperer:conversations api://{CLIENT_ID}/codewhisperer:completions offline_access"
        )
    }

    fn token_endpoint() -> String {
        format!("https://login.microsoftonline.com/{TENANT_ID}/oauth2/v2.0/token")
    }

    fn issuer() -> String {
        format!("https://login.microsoftonline.com/{TENANT_ID}/v2.0")
    }

    fn prepare(
        token: Option<&str>,
        issuer_value: Option<&str>,
        scopes_value: Option<&str>,
        profile: Option<&str>,
    ) -> Result<ExternalIdpImport, String> {
        prepare_external_idp_import(
            Some(CLIENT_ID),
            token,
            issuer_value,
            scopes_value,
            profile,
            None,
        )
    }

    #[test]
    fn accepts_valid_entra_import_and_normalizes_fields() {
        let ext = prepare(
            Some(token_endpoint().as_str()),
            Some(issuer().as_str()),
            Some(scopes().as_str()),
            Some(PROFILE_ARN),
        )
        .unwrap();
        assert_eq!(ext.client_id, CLIENT_ID);
        assert_eq!(ext.token_endpoint, token_endpoint());
        assert_eq!(ext.issuer_url, issuer());
        assert_eq!(ext.provider, "AzureAD");
        assert!(ext.scopes.contains("offline_access"));
    }

    #[test]
    fn derives_token_endpoint_from_issuer() {
        let ext = prepare(
            None,
            Some(issuer().as_str()),
            Some(scopes().as_str()),
            Some(PROFILE_ARN),
        )
        .unwrap();
        assert_eq!(ext.token_endpoint, token_endpoint());
    }

    #[test]
    fn derives_issuer_from_token_endpoint() {
        let ext = prepare(
            Some(token_endpoint().as_str()),
            None,
            Some(scopes().as_str()),
            Some(PROFILE_ARN),
        )
        .unwrap();
        assert_eq!(ext.issuer_url, issuer());
    }

    #[test]
    fn rejects_tenant_mismatch() {
        let other_issuer =
            "https://login.microsoftonline.com/99999999-2222-4333-8444-555555555555/v2.0";
        let err = prepare(
            Some(token_endpoint().as_str()),
            Some(other_issuer),
            Some(scopes().as_str()),
            Some(PROFILE_ARN),
        )
        .unwrap_err();
        assert!(err.contains("同一 Entra 租户"), "{err}");
    }

    #[test]
    fn rejects_non_entra_host() {
        let err = prepare(
            Some("https://evil.example.com/t/oauth2/v2.0/token"),
            None,
            Some(scopes().as_str()),
            Some(PROFILE_ARN),
        )
        .unwrap_err();
        assert!(err.contains("不支持的 IdP 主机"), "{err}");
    }

    #[test]
    fn rejects_http_and_ip_and_userinfo() {
        for bad in [
            format!("http://login.microsoftonline.com/{TENANT_ID}/oauth2/v2.0/token"),
            format!("https://10.0.0.1/{TENANT_ID}/oauth2/v2.0/token"),
            format!("https://user:pass@login.microsoftonline.com/{TENANT_ID}/oauth2/v2.0/token"),
        ] {
            assert!(
                prepare(
                    Some(bad.as_str()),
                    None,
                    Some(scopes().as_str()),
                    Some(PROFILE_ARN)
                )
                .is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn rejects_invalid_client_id() {
        let err = prepare_external_idp_import(
            Some("not-a-uuid"),
            Some(token_endpoint().as_str()),
            None,
            Some(scopes().as_str()),
            Some(PROFILE_ARN),
            None,
        )
        .unwrap_err();
        assert!(err.contains("UUID"), "{err}");
    }

    #[test]
    fn requires_offline_access_and_kiro_scope() {
        let no_offline = format!("api://{CLIENT_ID}/codewhisperer:conversations openid");
        let err = prepare(
            Some(token_endpoint().as_str()),
            None,
            Some(no_offline.as_str()),
            Some(PROFILE_ARN),
        )
        .unwrap_err();
        assert!(err.contains("offline_access"), "{err}");

        let no_kiro = "openid offline_access".to_string();
        let err = prepare(
            Some(token_endpoint().as_str()),
            None,
            Some(no_kiro.as_str()),
            Some(PROFILE_ARN),
        )
        .unwrap_err();
        assert!(err.contains("codewhisperer"), "{err}");
    }

    #[test]
    fn rejects_unknown_scope() {
        let bad =
            format!("api://{CLIENT_ID}/codewhisperer:conversations offline_access email:weird");
        let err = prepare(
            Some(token_endpoint().as_str()),
            None,
            Some(bad.as_str()),
            Some(PROFILE_ARN),
        )
        .unwrap_err();
        assert!(err.contains("不支持的 scope"), "{err}");
    }

    #[test]
    fn requires_profile_arn() {
        let err = prepare(
            Some(token_endpoint().as_str()),
            None,
            Some(scopes().as_str()),
            None,
        )
        .unwrap_err();
        assert!(err.contains("profileArn"), "{err}");
    }

    #[test]
    fn rejects_invalid_profile_arn() {
        for bad in [
            "arn:aws:iam::123:role/x",
            "arn:aws:codewhisperer:us-east-1::profile/X",
            "arn:aws:codewhisperer:us-east-1:123:profile/",
        ] {
            let err = prepare(
                Some(token_endpoint().as_str()),
                None,
                Some(scopes().as_str()),
                Some(bad),
            )
            .unwrap_err();
            assert!(err.contains("profileArn"), "{bad}: {err}");
        }
    }

    #[test]
    fn refresh_endpoint_validator_allows_non_microsoft_idp_but_rejects_unsafe_urls() {
        assert!(
            validate_external_idp_token_endpoint("https://tenant.okta.com/oauth2/v1/token").is_ok()
        );
        assert!(
            validate_external_idp_token_endpoint("http://tenant.okta.com/oauth2/token").is_err()
        );
        assert!(validate_external_idp_token_endpoint("https://10.0.0.1/token").is_err());
        // IPv6 字面量（host_str 带方括号）同样必须被拒绝
        assert!(validate_external_idp_token_endpoint("https://[2001:db8::1]/token").is_err());
        assert!(validate_external_idp_token_endpoint("https://[::ffff:10.0.0.1]/token").is_err());
        assert!(validate_external_idp_token_endpoint("https://tenant.okta.com/token?x=1").is_err());
        assert!(validate_external_idp_token_endpoint("https://tenant.okta.com").is_err());
        // loopback 例外：本地 mock / 本地 IdP 联调
        assert!(validate_external_idp_token_endpoint("http://127.0.0.1:8080/token").is_ok());
        assert!(validate_external_idp_token_endpoint("http://localhost/token").is_ok());
        assert!(validate_external_idp_token_endpoint("http://[::1]:8080/token").is_ok());
    }
}
