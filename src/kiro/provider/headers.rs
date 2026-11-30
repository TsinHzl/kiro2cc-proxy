//! 请求头构建：普通请求与 MCP 请求的 HTTP 头（Authorization、Host、Content-Type 等）。
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HOST, HeaderMap, HeaderValue};
use uuid::Uuid;

use crate::kiro::endpoint::Endpoint;
use crate::kiro::machine_id;
use crate::kiro::token_manager::CallContext;

use super::core::{KiroProvider, MAX_RETRIES_PER_CREDENTIAL};

const KIRO_AWS_SDK_JS_VERSION: &str = "1.0.27";
const AWS_SDK_UA_PROTOCOL_VERSION: &str = "2.1";
const CODEWHISPERER_STREAMING_API_VERSION: &str = "1.0.27";
const IDE_AWS_SDK_JS_VERSION: &str = "1.0.0";
const IDE_RUNTIME_API_VERSION: &str = "1.0.0";
const IDE_AGENT_SUFFIX: &str = "KAS/0.66.89 acp-client/kiro-ide";
/// kiro-cli 形态 UA 公共前缀。api 版本取自 kiro-cli 2.37.1 二进制；aws-sdk-rust / rustc 版本未核对
const CLI_SDK_UA: &str =
    "aws-sdk-rust/1.3.15 ua/2.1 api/codewhispererstreaming/0.1.19636 os/macos lang/rust/1.92.0";
const CLI_APP_SUFFIX: &str = "app/AmazonQ-For-CLI";
/// kiro-cli 应用版本（`md/appVersion-`）。上游按它校验最低版本，填 IDE 版本号会 400
/// UnsupportedClientVersionException；取自 `kiro-cli --version` 2.37.1
const CLI_APP_VERSION: &str = "2.37.1";
/// kiro-cli 形态固定的 x-amz-target（覆盖端点自带 target，如 amazonq 的 SendMessage）
const CLI_AMZ_TARGET: &str = "AmazonCodeWhispererStreamingService.GenerateAssistantResponse";

impl KiroProvider {
    /// `invocation_id` 为 Some 时复用调用方给定的 amz-sdk-invocation-id（同一请求的重试共用）
    pub(crate) fn build_headers(
        &self,
        ctx: &CallContext,
        request_body: &str,
        attempt: usize,
        endpoint: &Endpoint,
        invocation_id: Option<&str>,
    ) -> anyhow::Result<HeaderMap> {
        let config = self.token_manager.config();

        let machine_id = machine_id::generate_from_credentials(&ctx.credentials, config);

        let kiro_version = &config.kiro_version;
        let os_name = &config.system_version;
        let node_version = &config.node_version;

        // 账号级 cli 形态优先于全局 ideIdentity：两者身份互斥，不混发 IDE 专属头
        let cli = ctx.credentials.cli_protocol;
        let ide_identity = config.ide_identity && !cli;
        let (x_amz_user_agent, user_agent) = if cli {
            (
                format!("{} m/F {}", CLI_SDK_UA, CLI_APP_SUFFIX),
                format!(
                    "{} md/appVersion-{} {}",
                    CLI_SDK_UA, CLI_APP_VERSION, CLI_APP_SUFFIX
                ),
            )
        } else if ide_identity {
            let tail = format!(
                "KiroIDE-{}-{}-{}",
                kiro_version, machine_id, IDE_AGENT_SUFFIX
            );
            (
                format!("aws-sdk-js/{} {}", IDE_AWS_SDK_JS_VERSION, tail),
                format!(
                    "aws-sdk-js/{} ua/{} os/{} lang/js md/nodejs#{} api/kiroruntime#{} m/N {}",
                    IDE_AWS_SDK_JS_VERSION,
                    AWS_SDK_UA_PROTOCOL_VERSION,
                    os_name,
                    node_version,
                    IDE_RUNTIME_API_VERSION,
                    tail
                ),
            )
        } else {
            (
                format!(
                    "aws-sdk-js/{} KiroIDE-{}-{}",
                    KIRO_AWS_SDK_JS_VERSION, kiro_version, machine_id
                ),
                format!(
                    "aws-sdk-js/{} ua/{} os/{} lang/js md/nodejs#{} api/codewhispererstreaming#{} m/E KiroIDE-{}-{}",
                    KIRO_AWS_SDK_JS_VERSION,
                    AWS_SDK_UA_PROTOCOL_VERSION,
                    os_name,
                    node_version,
                    CODEWHISPERER_STREAMING_API_VERSION,
                    kiro_version,
                    machine_id
                ),
            )
        };
        // IDE 身份与 kiro-cli 形态都按 SDK 语义：attempt 按账号计数，不超过 max
        let sdk_attempt = if ide_identity || cli {
            attempt.min(MAX_RETRIES_PER_CREDENTIAL - 1)
        } else {
            attempt
        };

        let agent_mode = Self::extract_agent_task_type_from_request(request_body);

        let mut headers = HeaderMap::new();

        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static(if cli {
                "application/x-amz-json-1.0"
            } else {
                "application/json"
            }),
        );
        // optout 是数据使用授权而非客户端身份特征，两种形态都保持退出
        headers.insert(
            "x-amzn-codewhisperer-optout",
            HeaderValue::from_static("true"),
        );
        if !cli {
            headers.insert(
                "x-amzn-kiro-agent-mode",
                HeaderValue::from_static(agent_mode),
            );
        }
        headers.insert(
            "x-amz-user-agent",
            HeaderValue::from_str(&x_amz_user_agent).unwrap(),
        );
        headers.insert(
            reqwest::header::USER_AGENT,
            HeaderValue::from_str(&user_agent).unwrap(),
        );
        headers.insert(
            HOST,
            HeaderValue::from_str(&self.base_domain_for(&ctx.credentials, endpoint)).unwrap(),
        );
        let invocation_id = invocation_id
            .map(str::to_owned)
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        headers.insert(
            "amz-sdk-invocation-id",
            HeaderValue::from_str(&invocation_id).unwrap(),
        );
        headers.insert(
            "amz-sdk-request",
            HeaderValue::from_str(&format!(
                "attempt={}; max={}",
                sdk_attempt + 1,
                MAX_RETRIES_PER_CREDENTIAL
            ))
            .unwrap(),
        );
        if ide_identity {
            headers.insert(
                "x-amzn-kiro-client-attribution",
                HeaderValue::from_static("kiro-ide"),
            );
            headers.insert(
                "x-amzn-kiro-attempt",
                HeaderValue::from_str(&format!(
                    "{};max={}",
                    sdk_attempt + 1,
                    MAX_RETRIES_PER_CREDENTIAL
                ))
                .unwrap(),
            );
        }
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {}", ctx.token)).unwrap(),
        );

        // codewhisperer / amazonq 端点需要 x-amz-target 头路由到对应后端服务；
        // cli 形态一律走 CodeWhisperer GenerateAssistantResponse
        let target = if cli {
            Some(CLI_AMZ_TARGET)
        } else {
            endpoint.amz_target
        };
        if let Some(target) = target {
            headers.insert("x-amz-target", HeaderValue::from_static(target));
        }

        let external_idp = ctx
            .credentials
            .auth_method
            .as_deref()
            .is_some_and(|m| m.eq_ignore_ascii_case("external_idp"));
        if external_idp {
            headers.insert("TokenType", HeaderValue::from_static("EXTERNAL_IDP"));
        } else if ide_identity && ctx.credentials.is_idc() {
            headers.insert("TokenType", HeaderValue::from_static("SSO_OIDC"));
        }

        Ok(headers)
    }

    /// 构建 MCP 请求头
    pub(crate) fn build_mcp_headers(
        &self,
        ctx: &CallContext,
        attempt: usize,
    ) -> anyhow::Result<HeaderMap> {
        let config = self.token_manager.config();

        let machine_id = machine_id::generate_from_credentials(&ctx.credentials, config);

        let kiro_version = &config.kiro_version;
        let os_name = &config.system_version;
        let node_version = &config.node_version;

        let x_amz_user_agent = format!(
            "aws-sdk-js/{} KiroIDE-{}-{}",
            KIRO_AWS_SDK_JS_VERSION, kiro_version, machine_id
        );

        let user_agent = format!(
            "aws-sdk-js/{} ua/{} os/{} lang/js md/nodejs#{} api/codewhispererstreaming#{} m/E KiroIDE-{}-{}",
            KIRO_AWS_SDK_JS_VERSION,
            AWS_SDK_UA_PROTOCOL_VERSION,
            os_name,
            node_version,
            CODEWHISPERER_STREAMING_API_VERSION,
            kiro_version,
            machine_id
        );

        let mut headers = HeaderMap::new();

        // 按照严格顺序添加请求头
        headers.insert("content-type", HeaderValue::from_static("application/json"));
        headers.insert(
            "x-amz-user-agent",
            HeaderValue::from_str(&x_amz_user_agent).unwrap(),
        );
        headers.insert("user-agent", HeaderValue::from_str(&user_agent).unwrap());
        // MCP 端点独立于多端点 LB，沿用 q.{region}.amazonaws.com
        headers.insert(
            "host",
            HeaderValue::from_str(&format!(
                "q.{}.amazonaws.com",
                ctx.credentials
                    .effective_api_region(self.token_manager.config())
            ))
            .unwrap(),
        );
        headers.insert(
            "amz-sdk-invocation-id",
            HeaderValue::from_str(&Uuid::new_v4().to_string()).unwrap(),
        );
        headers.insert(
            "amz-sdk-request",
            HeaderValue::from_str(&format!(
                "attempt={}; max={}",
                attempt + 1,
                MAX_RETRIES_PER_CREDENTIAL
            ))
            .unwrap(),
        );
        headers.insert(
            "Authorization",
            HeaderValue::from_str(&format!("Bearer {}", ctx.token)).unwrap(),
        );
        Ok(headers)
    }
}
