//! MultiTokenManager 用量查询：按 ID 取 token、getUsageLimits 调用与 profileArn 自愈发现（自 admin_ops.rs 拆出，纯代码搬移）。
use super::super::refresh::{
    UsageLimitsUnsupportedError, get_usage_limits, get_usage_limits_without_profile_arn,
    is_token_expired, is_token_expiring_soon, is_transient_usage_limits_error,
    list_available_profiles, pick_profile_arn, refresh_token,
};
use super::super::types::{MultiTokenManager, TOKEN_REFRESH_COOLDOWN};
use crate::kiro::model::credentials::KiroCredentials;
use crate::kiro::model::usage_limits::UsageLimitsResponse;

impl MultiTokenManager {
    /// 按账号 id 取最新 credentials 与有效 access_token
    ///
    /// 封装 token 刷新逻辑（含冷却期、double-check、持久化），供 get_usage_limits_for
    /// 与 list_available_models_for 复用，消除按 id 查询时的刷新逻辑重复。
    pub(super) async fn acquire_token_for_id(
        &self,
        id: u64,
    ) -> anyhow::Result<(KiroCredentials, String)> {
        let credentials = {
            let entries = self.entries.lock();
            entries
                .iter()
                .find(|e| e.id == id)
                .map(|e| e.credentials.clone())
                .ok_or_else(|| anyhow::anyhow!("账号不存在: {}", id))?
        };

        // 检查是否需要刷新 token
        let needs_refresh = is_token_expired(&credentials) || is_token_expiring_soon(&credentials);

        let token = if needs_refresh {
            let _guard = self.refresh_lock.lock().await;
            let _identity_guard = self.credential_identity_lock.lock().await;
            let current_creds = {
                let entries = self.entries.lock();
                entries
                    .iter()
                    .find(|e| e.id == id)
                    .map(|e| e.credentials.clone())
                    .ok_or_else(|| anyhow::anyhow!("账号不存在: {}", id))?
            };

            if is_token_expired(&current_creds) || is_token_expiring_soon(&current_creds) {
                // 冷却期检查：仅对"即将过期"生效，已过期必须立即刷新
                let skip_for_cooldown = !is_token_expired(&current_creds) && {
                    let entries = self.entries.lock();
                    entries
                        .iter()
                        .find(|e| e.id == id)
                        .and_then(|e| e.last_refreshed_at)
                        .map(|t| t.elapsed() < TOKEN_REFRESH_COOLDOWN)
                        .unwrap_or(false)
                };
                if skip_for_cooldown {
                    tracing::debug!("Token 即将过期但在冷却期内（30s），跳过刷新");
                    current_creds
                        .access_token
                        .clone()
                        .ok_or_else(|| anyhow::anyhow!("冷却期内无 access_token"))?
                } else {
                    let effective_proxy = current_creds.effective_proxy(self.proxy.as_ref());
                    let refreshed_creds =
                        refresh_token(&current_creds, &self.config, effective_proxy.as_ref())
                            .await?;
                    let committed_creds = self.commit_refreshed_credentials_if_identity_matches(
                        id,
                        &current_creds,
                        &refreshed_creds,
                    )?;
                    // 持久化失败只记录警告，不影响本次请求
                    if let Err(e) = self.persist_credentials() {
                        tracing::warn!("Token 刷新后持久化失败（不影响本次请求）: {}", e);
                    }
                    committed_creds
                        .access_token
                        .ok_or_else(|| anyhow::anyhow!("刷新后无 access_token"))?
                }
            } else {
                current_creds
                    .access_token
                    .ok_or_else(|| anyhow::anyhow!("账号无 access_token"))?
            }
        } else {
            credentials
                .access_token
                .ok_or_else(|| anyhow::anyhow!("账号无 access_token"))?
        };

        // 返回最新 credentials（刷新后从 entries 重新取，保证 subscription_title 等字段最新）
        let credentials = {
            let entries = self.entries.lock();
            entries
                .iter()
                .find(|e| e.id == id)
                .map(|e| e.credentials.clone())
                .ok_or_else(|| anyhow::anyhow!("账号不存在: {}", id))?
        };

        Ok((credentials, token))
    }

    /// 获取指定账号的使用额度（Admin API）
    pub async fn get_usage_limits_for(&self, id: u64) -> anyhow::Result<UsageLimitsResponse> {
        let (mut credentials, token) = self.acquire_token_for_id(id).await?;

        let effective_proxy = credentials.effective_proxy(self.proxy.as_ref());
        let usage_limits =
            match get_usage_limits(&credentials, &self.config, &token, effective_proxy.as_ref())
                .await
            {
                Ok(usage) => usage,
                // idc 账号没有真实 profileArn 时的自愈（issue #43）。
                // BuilderId 个人账号的“不支持额度查询”不是该问题，不触发。
                // 429 限流 / 5xx / 网络错误与 profileArn 无关，直接返回，避免自愈链路
                //（ListAvailableProfiles → 重试 → 不带 ARN 重试）在故障期间放大请求。
                Err(e)
                    if e.downcast_ref::<UsageLimitsUnsupportedError>().is_none()
                        && credentials.is_idc()
                        && credentials.has_no_real_profile_arn()
                        && !is_transient_usage_limits_error(&e) =>
                {
                    self.heal_and_retry_usage_limits(id, &mut credentials, &token, e)
                        .await?
                }
                Err(e) => return Err(e),
            };

        // 仅允许查询期间身份未变化的结果回写，防止旧凭据恢复过期订阅等级
        let subscription_title = usage_limits.resolved_subscription_title();
        let changed = self.commit_subscription_title_if_identity_matches(
            id,
            &credentials,
            subscription_title,
        )?;

        if changed && let Err(e) = self.persist_credentials() {
            tracing::warn!("订阅等级更新后持久化失败（不影响本次请求）: {}", e);
        }

        Ok(usage_limits)
    }

    /// 企业版 IdC 账号额度查询失败后的补救（issue #43），均借鉴 Kiro-account-manager：
    /// - 先用 `ListAvailableProfiles` 发现真实 ARN，写回后带它重试（对话也靠它）；
    /// - 仍不行则不带 profileArn 查询（KAM 对所有账号类型的做法）。
    ///
    /// 全部失败时返回 `original`（首次查询的错误）。
    ///
    /// 发现到新 ARN 时会更新调用方持有的 `credentials.profile_arn`：调用方随后的
    /// `commit_subscription_title_if_identity_matches` 通过 profile_arn 比较账号身份，
    /// 本地副本必须与已写回 entries 的值一致，否则订阅等级会因“身份已变更”而无法回写。
    pub(super) async fn heal_and_retry_usage_limits(
        &self,
        id: u64,
        credentials: &mut KiroCredentials,
        token: &str,
        original: anyhow::Error,
    ) -> anyhow::Result<UsageLimitsResponse> {
        let Some(arn) = self
            .discover_and_commit_profile_arn(id, credentials, token)
            .await
        else {
            return self
                .usage_limits_without_arn(credentials, token, original)
                .await;
        };
        tracing::info!("账号 #{} 已自动发现真实 profileArn，重试额度查询", id);
        credentials.profile_arn = Some(arn);

        let proxy = credentials.effective_proxy(self.proxy.as_ref());
        match get_usage_limits(credentials, &self.config, token, proxy.as_ref()).await {
            Ok(usage) => Ok(usage),
            Err(e) => {
                tracing::warn!("带真实 profileArn 的额度查询仍失败: {}", e);
                self.usage_limits_without_arn(credentials, token, e).await
            }
        }
    }

    /// 发现与当前不同的真实 profileArn 并写回账号；仅在“发现且写回成功”时返回 `Some`。
    ///
    /// 发现只是尽力而为：写回失败（如账号在此期间被改动或删除）只记日志并返回 `None`，
    /// 让调用方降级，不中断整个额度查询。持久化失败同样只记日志（内存中已生效）。
    pub(super) async fn discover_and_commit_profile_arn(
        &self,
        id: u64,
        credentials: &KiroCredentials,
        token: &str,
    ) -> Option<String> {
        let arn = self
            .discover_profile_arn(credentials, token)
            .await
            .filter(|arn| Some(arn.as_str()) != credentials.profile_arn.as_deref())?;

        if let Err(e) = self.commit_discovered_profile_arn(id, credentials, &arn) {
            tracing::warn!(
                "账号 #{} 写回自动发现的 profileArn 失败，降级为不带 ARN 查询: {}",
                id,
                e
            );
            return None;
        }
        if let Err(pe) = self.persist_credentials() {
            tracing::warn!("profileArn 自动发现后持久化失败（不影响本次请求）: {}", pe);
        }
        Some(arn)
    }

    /// 不带 profileArn 重试额度查询；仍失败时返回原始错误 `original`。
    pub(super) async fn usage_limits_without_arn(
        &self,
        credentials: &KiroCredentials,
        token: &str,
        original: anyhow::Error,
    ) -> anyhow::Result<UsageLimitsResponse> {
        let proxy = credentials.effective_proxy(self.proxy.as_ref());
        match get_usage_limits_without_profile_arn(credentials, &self.config, token, proxy.as_ref())
            .await
        {
            Ok(usage) => {
                tracing::info!("不带 profileArn 的额度查询成功");
                Ok(usage)
            }
            Err(e) => {
                tracing::warn!("不带 profileArn 的额度查询也失败: {}", e);
                Err(original)
            }
        }
    }

    /// 用 `ListAvailableProfiles` 发现账号的真实 profileArn（尽力而为，失败只记日志）。
    ///
    /// 依次尝试 SSO portal token 与数据面 token（两者在 IdC 场景下不同，上游接受哪一个
    /// 未经真实企业账号验证）。返回与 API region 最匹配的 ARN。
    pub(crate) async fn discover_profile_arn(
        &self,
        credentials: &KiroCredentials,
        token: &str,
    ) -> Option<String> {
        // KAM 用 OIDC 的 accessToken（即本项目的 sso_access_token）调用；
        // 本项目数据面 token 为 idToken。两者都试，SSO token 优先。
        let mut tokens = Vec::with_capacity(2);
        if let Some(sso) = credentials.sso_access_token.as_deref()
            && !sso.is_empty()
        {
            tokens.push(sso);
        }
        if tokens.first() != Some(&token) {
            tokens.push(token);
        }

        let region = credentials.effective_api_region(&self.config);
        let proxy = credentials.effective_proxy(self.proxy.as_ref());
        for t in tokens {
            match list_available_profiles(credentials, &self.config, t, proxy.as_ref()).await {
                Ok(arns) => {
                    if let Some(arn) = pick_profile_arn(&arns, region) {
                        tracing::info!("已通过 ListAvailableProfiles 发现 profileArn");
                        return Some(arn);
                    }
                    tracing::debug!("ListAvailableProfiles 返回空列表");
                }
                Err(e) => tracing::warn!("ListAvailableProfiles 调用失败: {}", e),
            }
        }
        None
    }

    /// 写回自动发现的 profileArn；仅当账号身份在查询期间未变化时生效。
    pub(crate) fn commit_discovered_profile_arn(
        &self,
        id: u64,
        queried: &KiroCredentials,
        arn: &str,
    ) -> anyhow::Result<()> {
        let mut entries = self.entries.lock();
        let entry = entries
            .iter_mut()
            .find(|entry| entry.id == id)
            .ok_or_else(|| anyhow::anyhow!("账号不存在: {}", id))?;
        anyhow::ensure!(
            Self::has_same_subscription_identity(&entry.credentials, queried),
            "账号 #{} 在 profileArn 发现期间身份已变更，请重试",
            id
        );
        entry.credentials.profile_arn = Some(arn.to_string());
        Ok(())
    }
}
