//! Q 控制面接口：getUsageLimits 用量查询、Kiro IDE 请求头、可用模型与 profile 列表（自 refresh.rs 拆出，纯代码搬移）。
use super::{
    AMZ_SDK_REQUEST_SINGLE_ATTEMPT, KIRO_HTTP_SHORT_TIMEOUT_SECS, LIST_MODELS_TIMEOUT_SECS,
    UsageLimitsHttpError, UsageLimitsUnsupportedError, should_try_next_region,
};
use crate::http_client::{ProxyConfig, build_client};
use crate::kiro::machine_id;
use crate::kiro::model::available_models::AvailableModelsResponse;
use crate::kiro::model::credentials::KiroCredentials;
use crate::kiro::model::usage_limits::UsageLimitsResponse;
use crate::model::config::Config;
use anyhow::bail;

const USAGE_LIMITS_AMZ_USER_AGENT_PREFIX: &str = "aws-sdk-js/1.0.0";

/// 为 `getUsageLimits`（Q 控制面接口）选择合适的 Bearer token。
///
/// IdC 账号的 `credentials.access_token` 存放的是 idToken（供数据面接口使用，见
/// `refresh_idc_token`），`getUsageLimits` 需要的是 SSO portal 的原始 accessToken
/// （`credentials.sso_access_token`）。若该字段缺失（如旧版 credentials.json 尚未
/// 刷新过、或反序列化自旧格式文件），回退到传入的 `token` 参数以保持向后兼容。
/// 非 IdC 账号不受影响，始终使用传入的 `token`。
pub(crate) fn select_usage_limits_token<'a>(
    credentials: &'a KiroCredentials,
    token: &'a str,
) -> &'a str {
    if credentials
        .auth_method
        .as_deref()
        .is_some_and(|m| m.eq_ignore_ascii_case("idc"))
    {
        credentials.sso_access_token.as_deref().unwrap_or(token)
    } else {
        token
    }
}

/// 获取使用额度信息
///
/// host/resourceType 分流说明：实测（curl 验证，BuilderId Student 账号）表明
/// q 端点 + resourceType=AGENTIC_REQUEST + BuilderId 占位 ARN 组合返回 200，
/// 并非旧注释断言的"BuilderId 携带 resourceType 必 400"。分流判据因此保留
/// profile_arn 存在性：补全后 idc/social 账号恒有占位 ARN，统一走
/// q + resourceType 路径（实测正确）；codewhisperer 分支仅对极少数
/// 无 ARN 的 external_idp/未知类型账号可达。
pub(crate) async fn get_usage_limits(
    credentials: &KiroCredentials,
    config: &Config,
    token: &str,
    proxy: Option<&ProxyConfig>,
) -> anyhow::Result<UsageLimitsResponse> {
    tracing::debug!("正在获取使用额度信息...");

    // 优先级：账号.api_region > config.api_region > config.region
    let region = credentials.effective_api_region(config);
    let region_lower = region.to_lowercase();
    // 企业 IdC 账号（有 profileArn）用 q.{region}.amazonaws.com；
    // BuilderId 个人账号用 codewhisperer 端点（us-east-1 专用主机，其他区域回退到 q.*）
    let host = if credentials.profile_arn.is_some() {
        format!("q.{}.amazonaws.com", region_lower)
    } else if region_lower == "us-east-1" {
        format!("codewhisperer.{}.amazonaws.com", region_lower)
    } else {
        format!("q.{}.amazonaws.com", region_lower)
    };
    // 构建 URL
    // resourceType=AGENTIC_REQUEST 对企业 IdC 账号（有 profileArn）有效；实测
    // BuilderId 占位 ARN + resourceType 组合同样返回 200（见函数级 doc 注释），
    // 补全后的 idc/social 账号统一走此路径
    // isEmailRequired=true 对齐 KAM REST 口径，使上游返回 userInfo（email/userId）
    let mut url = if credentials.profile_arn.is_some() {
        format!(
            "https://{}/getUsageLimits?origin=AI_EDITOR&resourceType=AGENTIC_REQUEST&isEmailRequired=true",
            host
        )
    } else {
        format!(
            "https://{}/getUsageLimits?origin=AI_EDITOR&isEmailRequired=true",
            host
        )
    };

    // profileArn 是可选的
    if let Some(profile_arn) = &credentials.profile_arn {
        url.push_str(&format!("&profileArn={}", urlencoding::encode(profile_arn)));
    }

    send_usage_limits_request(credentials, config, token, proxy, &host, &url).await
}

/// Kiro IDE 风格的 UA 指纹（控制面请求共用，避免多处重复维护）。
pub(crate) struct KiroIdeUserAgents {
    /// `User-Agent` 头
    pub(crate) user_agent: String,
    /// `x-amz-user-agent` 头
    pub(crate) amz_user_agent: String,
}

pub(crate) fn kiro_ide_user_agents(
    credentials: &KiroCredentials,
    config: &Config,
) -> KiroIdeUserAgents {
    let machine_id = machine_id::generate_from_credentials(credentials, config);
    let kiro_version = &config.kiro_version;
    KiroIdeUserAgents {
        user_agent: format!(
            "aws-sdk-js/1.0.0 ua/2.1 os/darwin#24.6.0 lang/js md/nodejs#22.21.1 \
             api/codewhispererruntime#1.0.0 m/N,E KiroIDE-{}-{}",
            kiro_version, machine_id
        ),
        amz_user_agent: format!(
            "{} KiroIDE-{}-{}",
            USAGE_LIMITS_AMZ_USER_AGENT_PREFIX, kiro_version, machine_id
        ),
    }
}

/// 给请求附加 Kiro IDE 风格的通用头（UA 指纹 + SDK 调用标识）。
pub(crate) fn with_kiro_ide_headers(
    request: reqwest::RequestBuilder,
    agents: &KiroIdeUserAgents,
) -> reqwest::RequestBuilder {
    request
        .header("x-amz-user-agent", &agents.amz_user_agent)
        .header("User-Agent", &agents.user_agent)
        .header("amz-sdk-invocation-id", uuid::Uuid::new_v4().to_string())
        .header("amz-sdk-request", AMZ_SDK_REQUEST_SINGLE_ATTEMPT)
}

/// 额度查询的共用发送逻辑：Kiro IDE 风格请求头 + 状态码分类。
async fn send_usage_limits_request(
    credentials: &KiroCredentials,
    config: &Config,
    token: &str,
    proxy: Option<&ProxyConfig>,
    host: &str,
    url: &str,
) -> anyhow::Result<UsageLimitsResponse> {
    let agents = kiro_ide_user_agents(credentials, config);

    let client = build_client(proxy, KIRO_HTTP_SHORT_TIMEOUT_SECS, config.tls_backend)?;

    // getUsageLimits 是 Q 控制面接口，鉴权需要 SSO portal 的 accessToken；
    // 而传入的 `token` 参数在 IdC 场景下是 credentials.access_token（存放的是 idToken，
    // 用于数据面接口）。IdC 账号若已保存 sso_access_token，则优先使用它，
    // 避免复用 idToken 导致 403 Invalid token（见 issue #31）。非 IdC 账号保持原逻辑不变。
    let effective_token = select_usage_limits_token(credentials, token);

    let response = with_kiro_ide_headers(client.get(url), &agents)
        .header("host", host)
        .header("Authorization", format!("Bearer {}", effective_token))
        .header("Connection", "close")
        .send()
        .await?;

    let status = response.status();
    if !status.is_success() {
        let body_text = response.text().await.unwrap_or_default();
        // BuilderId 个人账号不支持 getUsageLimits，AWS 返回 400 "Invalid profileArn"
        if status.as_u16() == 400 && body_text.contains("Invalid profileArn") {
            return Err(UsageLimitsUnsupportedError.into());
        }
        return Err(UsageLimitsHttpError::from_response(status, body_text).into());
    }

    let data: UsageLimitsResponse = response.json().await?;
    Ok(data)
}

/// 不携带 profileArn 查询额度（Kiro-account-manager 对所有账号类型的做法，含企业版 IdC）。
///
/// KAM 的 `getUsageLimitsRest` 恒不传 profileArn：q.{us-east-1|eu-central-1} 主端点 +
/// `resourceType=AGENTIC_REQUEST`，主端点 403 时换另一个区域端点重试。
/// 用于 idc 账号带占位 ARN 查询失败后的补救（issue #43）：占位 ARN 属于别的 AWS 账号，
/// 企业账号带着它会被拒绝，而不带 ARN 的查询则不受影响。
pub(crate) async fn get_usage_limits_without_profile_arn(
    credentials: &KiroCredentials,
    config: &Config,
    token: &str,
    proxy: Option<&ProxyConfig>,
) -> anyhow::Result<UsageLimitsResponse> {
    let primary = kam_style_region(credentials.effective_api_region(config));
    let secondary = if primary == "eu-central-1" {
        "us-east-1"
    } else {
        "eu-central-1"
    };

    let mut last_err = None;
    for region in [primary, secondary] {
        let host = format!("q.{}.amazonaws.com", region);
        let url = format!(
            "https://{}/getUsageLimits?origin=AI_EDITOR&resourceType=AGENTIC_REQUEST&isEmailRequired=true",
            host
        );
        match send_usage_limits_request(credentials, config, token, proxy, &host, &url).await {
            Ok(data) => return Ok(data),
            Err(e) => {
                // 仅 403 才换区域端点（与 KAM 一致）；其他错误直接返回
                if !should_try_next_region(&e) {
                    return Err(e);
                }
                last_err = Some(e);
            }
        }
    }
    Err(last_err.expect("循环至少执行一次"))
}

/// KAM 仅支持 us-east-1 / eu-central-1 两个控制面区域：eu-* 归 eu-central-1，其余归 us-east-1。
pub(crate) fn kam_style_region(region: &str) -> &'static str {
    if region.to_ascii_lowercase().starts_with("eu-") {
        "eu-central-1"
    } else {
        "us-east-1"
    }
}

/// 获取当前支持的模型列表（含官方费率倍率）
///
/// 与 getUsageLimits 不同，这是 AWS JSON RPC 协议（POST + x-amz-target），
/// 而非 REST 查询，两者协议格式互不通用。
pub(crate) async fn list_available_models(
    credentials: &KiroCredentials,
    config: &Config,
    token: &str,
    proxy: Option<&ProxyConfig>,
) -> anyhow::Result<AvailableModelsResponse> {
    tracing::debug!("正在获取支持模型列表...");

    let region = credentials.effective_api_region(config);
    let host = format!("management.{}.kiro.dev", region);
    let url = format!("https://{}/?origin=KIRO_CLI", host);
    tracing::debug!("ListAvailableModels 请求 host: {}", host);

    let mut body = serde_json::json!({ "origin": "KIRO_CLI" });
    if let Some(profile_arn) = &credentials.profile_arn {
        body["profileArn"] = serde_json::Value::String(profile_arn.clone());
    }

    let client = build_client(proxy, LIST_MODELS_TIMEOUT_SECS, config.tls_backend)?;

    let response = client
        .post(&url)
        .header("content-type", "application/x-amz-json-1.0")
        .header(
            "x-amz-target",
            "AmazonCodeWhispererService.ListAvailableModels",
        )
        .header("Authorization", format!("Bearer {}", token))
        .json(&body)
        .send()
        .await?;

    let status = response.status();
    if !status.is_success() {
        let body_text = response.text().await.unwrap_or_default();
        bail!("获取支持模型列表失败: {} {}", status, body_text);
    }

    let data: AvailableModelsResponse = response.json().await?;
    Ok(data)
}

/// 从 `ListAvailableProfiles` 响应中提取 profile ARN（字段名兼容 `arn` / `profileArn`）。
pub(crate) fn extract_profile_arns(value: &serde_json::Value) -> Vec<String> {
    value
        .get("profiles")
        .and_then(|p| p.as_array())
        .map(|profiles| {
            profiles
                .iter()
                .filter_map(|p| {
                    p.get("arn")
                        .or_else(|| p.get("profileArn"))
                        .and_then(|a| a.as_str())
                        .map(str::trim)
                        .filter(|a| !a.is_empty())
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 在候选 ARN 中优先选与 API region 一致的，否则取第一个。
pub(crate) fn pick_profile_arn(arns: &[String], region: &str) -> Option<String> {
    let marker = format!(":{}:", region.to_lowercase());
    arns.iter()
        .find(|a| a.to_lowercase().contains(&marker))
        .or_else(|| arns.first())
        .cloned()
}

/// 查询账号可用的 Q Developer profile ARN（企业版 IdC 账号的真实 profileArn 来源）。
///
/// 请求形态取自 Kiro-account-manager 的 `fetchEnterpriseProfileArn`：
/// `POST https://codewhisperer.{us-east-1|eu-central-1}.amazonaws.com/ListAvailableProfiles`，
/// JSON 空对象 body，Kiro IDE 风格请求头（该应用称官方 IDE 认证后即通过此接口获取 profile）。
/// 若该形态失败，再尝试 AWS JSON 1.0 形态（POST `/` + `x-amz-target`，OmniRoute 的实现）。
/// 两种形态均未用真实企业版账号验证；两者都失败时返回合并的错误信息。
pub(crate) async fn list_available_profiles(
    credentials: &KiroCredentials,
    config: &Config,
    token: &str,
    proxy: Option<&ProxyConfig>,
) -> anyhow::Result<Vec<String>> {
    let region = kam_style_region(credentials.effective_api_region(config));
    let host = format!("codewhisperer.{}.amazonaws.com", region);
    let agents = kiro_ide_user_agents(credentials, config);
    let client = build_client(proxy, LIST_MODELS_TIMEOUT_SECS, config.tls_backend)?;

    // 形态 A：REST 路径（KAM）
    let rest = with_kiro_ide_headers(
        client.post(format!("https://{}/ListAvailableProfiles", host)),
        &agents,
    )
    .header("content-type", "application/json")
    .header("Authorization", format!("Bearer {}", token))
    .json(&serde_json::json!({}));
    let rest_err = match send_list_profiles(rest).await {
        // 200 但空列表不算成功，继续走形态 B 兜底探测
        Ok(arns) if !arns.is_empty() => return Ok(arns),
        Ok(_) => "REST 端点返回空 profiles 列表".to_string(),
        Err(e) => e,
    };

    // 形态 B：AWS JSON 1.0（x-amz-target）；请求头与形态 A 保持一致，便于对比排查
    let rpc = with_kiro_ide_headers(client.post(format!("https://{}/", host)), &agents)
        .header("content-type", "application/x-amz-json-1.0")
        .header(
            "x-amz-target",
            "AmazonCodeWhispererService.ListAvailableProfiles",
        )
        .header("Authorization", format!("Bearer {}", token))
        .json(&serde_json::json!({ "maxResults": 10 }));
    send_list_profiles(rpc).await.map_err(|rpc_err| {
        anyhow::anyhow!(
            "获取可用 profile 列表失败: [REST {}] / [JSON-RPC {}]",
            rest_err,
            rpc_err
        )
    })
}

/// 发送一次 `ListAvailableProfiles` 请求并解析出 ARN 列表。
///
/// 网络错误、非 2xx、响应体无法解析都归为 `Err(描述)`，由调用方决定是否换另一种请求形态重试。
pub(crate) async fn send_list_profiles(
    request: reqwest::RequestBuilder,
) -> Result<Vec<String>, String> {
    let resp = request.send().await.map_err(|e| format!("请求失败: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!(
            "{} {}",
            status,
            body.chars().take(200).collect::<String>()
        ));
    }
    let value: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("{} 响应解析失败: {e}", status))?;
    Ok(extract_profile_arns(&value))
}
