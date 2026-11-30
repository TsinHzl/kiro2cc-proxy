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

        let ide_identity = config.ide_identity;
        let (x_amz_user_agent, user_agent) = if ide_identity {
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
        let sdk_attempt = if ide_identity {
            attempt.min(MAX_RETRIES_PER_CREDENTIAL - 1)
        } else {
            attempt
        };

        let agent_mode = Self::extract_agent_task_type_from_request(request_body);

        let mut headers = HeaderMap::new();

        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(
            "x-amzn-codewhisperer-optout",
            HeaderValue::from_static("true"),
        );
        headers.insert(
            "x-amzn-kiro-agent-mode",
            HeaderValue::from_static(agent_mode),
        );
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

        // codewhisperer / amazonq 端点需要 x-amz-target 头路由到对应后端服务
        if let Some(target) = endpoint.amz_target {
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
