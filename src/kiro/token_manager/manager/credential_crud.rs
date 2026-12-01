//! MultiTokenManager 凭据增删改：添加、更新（字段合并）与删除账号（自 admin_ops.rs 拆出，纯代码搬移）。
use super::super::entry::{CredentialEntry, DisabledReason};
use super::super::refresh::{refresh_token, sha256_hex, validate_refresh_token};
use super::super::types::MultiTokenManager;
use crate::kiro::model::credentials::KiroCredentials;
use crate::kiro::model::credentials::canonicalize_auth_method_value;
use std::sync::atomic::Ordering;

impl MultiTokenManager {
    /// 添加新账号（Admin API）
    ///
    /// # 流程
    /// 1. 验证账号基本字段（refresh_token 不为空）
    /// 2. 基于 refreshToken 的 SHA-256 哈希检测重复
    /// 3. 尝试刷新 Token 验证账号有效性
    /// 4. 分配新 ID（当前最大 ID + 1）
    /// 5. 添加到 entries 列表
    /// 6. 持久化到配置文件
    ///
    /// # 返回
    /// - `Ok(u64)` - 新账号 ID
    /// - `Err(_)` - 验证失败或添加失败
    pub async fn add_credential(&self, new_cred: KiroCredentials) -> anyhow::Result<u64> {
        let _operation_guard = self.credential_admin_lock.lock().await;

        // 1. 基本验证
        validate_refresh_token(&new_cred)?;
        let initially_disabled = new_cred.disabled;

        // 2. 基于 refreshToken 的 SHA-256 哈希检测重复
        let new_refresh_token = new_cred
            .refresh_token
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("缺少 refreshToken"))?;
        let new_refresh_token_hash = sha256_hex(new_refresh_token);
        let duplicate_exists = {
            let entries = self.entries.lock();
            entries.iter().any(|entry| {
                entry
                    .credentials
                    .refresh_token
                    .as_deref()
                    .map(sha256_hex)
                    .as_deref()
                    == Some(new_refresh_token_hash.as_str())
            })
        };
        if duplicate_exists {
            anyhow::bail!("账号已存在（refreshToken 重复）");
        }

        // 3. 尝试刷新 Token 验证账号有效性
        let effective_proxy = new_cred.effective_proxy(self.proxy.as_ref());
        let mut validated_cred =
            refresh_token(&new_cred, &self.config, effective_proxy.as_ref()).await?;

        // 4. 分配新 ID
        //
        // 使用持久化的单调计数器而非"当前列表最大值 + 1"，避免账号删除后 ID 被复用，
        // 导致新账号在 usage/failure/throttle 日志中"继承"已删除旧账号的历史记录。
        let new_id = self.allocate_new_id();

        // 5. 设置 ID 并保留用户输入的元数据
        validated_cred.id = Some(new_id);
        // 用户显式填写的 profileArn 优先；否则保留刷新响应中自动获取到的值
        // （企业版 IdC 刷新通常不返回 profileArn，必须由用户手动提供）
        if new_cred.profile_arn.is_some() {
            validated_cred.profile_arn = new_cred.profile_arn;
        }
        validated_cred.priority = new_cred.priority;
        validated_cred.auth_method = new_cred
            .auth_method
            .map(|m| canonicalize_auth_method_value(&m).to_string());
        validated_cred.client_id = new_cred.client_id;
        validated_cred.client_secret = new_cred.client_secret;
        validated_cred.region = new_cred.region;
        validated_cred.auth_region = new_cred.auth_region;
        validated_cred.api_region = new_cred.api_region;
        validated_cred.machine_id = new_cred.machine_id;
        validated_cred.email = new_cred.email;
        validated_cred.nickname = new_cred.nickname;
        validated_cred.proxy_url = new_cred.proxy_url;
        validated_cred.proxy_username = new_cred.proxy_username;
        validated_cred.proxy_password = new_cred.proxy_password;
        // 添加时间：本函数是账号入库的唯一入口，在此统一写入
        validated_cred.created_at = Some(chrono::Utc::now().to_rfc3339());

        // idc 账号（BuilderId 与企业版共用 OIDC，刷新响应均不带 profileArn）：先尝试发现真实 ARN。
        // 企业版必须有租户自己的 ARN，BuilderId 占位符会被上游拒绝（issue #43）；
        // 发现失败（含 BuilderId 个人账号无 profile）时回退到下面的按类型补全，行为不变。
        if validated_cred.is_idc()
            && validated_cred.has_no_real_profile_arn()
            && let Some(token) = validated_cred.access_token.clone()
            && let Some(arn) = self.discover_profile_arn(&validated_cred, &token).await
        {
            validated_cred.profile_arn = Some(arn);
        }

        // 无 profile_arn 的 social/idc 账号按类型自动补全 fallback ARN 并随凭据持久化，
        // 后续对话、额度查询、订阅展示、模型列表均直接使用该持久化值
        // （external_idp/未知类型不补全，真实 ARN 因租户而异）
        if validated_cred.fill_missing_profile_arn() {
            tracing::info!(
                "账号无 profileArn，已按账号类型（{}）自动补全 fallback ARN",
                validated_cred.auth_method.as_deref().unwrap_or("unknown")
            );
        }

        {
            let mut entries = self.entries.lock();
            entries.push(CredentialEntry {
                id: new_id,
                credentials: validated_cred,
                failure_count: 0,
                refresh_failure_count: 0,
                disabled: initially_disabled,
                disabled_reason: initially_disabled.then_some(DisabledReason::Manual),
                success_count: 0,
                last_used_at: None,
                throttle_count: 0,
                last_throttled_at: None,
                last_throttled_wall: None,
                last_refreshed_at: None,
                rotation_bias: 0,
                quota_exhausted_at: None,
            });
        }

        // 6. 自动升级为多账号格式（添加账号后必须能持久化）
        if !self.is_multiple_format.load(Ordering::Relaxed) {
            self.is_multiple_format.store(true, Ordering::Relaxed);
            tracing::info!("已自动升级为多账号格式以支持持久化");
        }

        // 7. 持久化（失败不阻塞，账号已在内存中生效）
        match self.persist_credentials() {
            Ok(true) => tracing::info!(
                "账号 #{} 已持久化到文件（共 {} 个账号）",
                new_id,
                { self.entries.lock().len() }
            ),
            Ok(false) => tracing::warn!("账号 #{} 未持久化（非多账号格式或路径未设置）", new_id),
            Err(e) => tracing::error!("账号 #{} 持久化失败: {}", new_id, e),
        }

        tracing::info!("成功添加账号 #{}", new_id);
        Ok(new_id)
    }

    /// 更新账号配置（Admin API）
    ///
    /// 只更新提供的字段，不会触发 token 刷新验证（除非 refreshToken 变更，或 clientId 设为非空新值、IdC 账号的 clientSecret 设为非空新值；验证失败则不写入）
    pub async fn update_credential(
        &self,
        id: u64,
        update: crate::admin::types::UpdateCredentialRequest,
    ) -> anyhow::Result<()> {
        let _operation_guard = self.credential_admin_lock.lock().await;
        let _identity_guard = if Self::update_changes_subscription_identity(&update) {
            Some(self.credential_identity_lock.lock().await)
        } else {
            None
        };

        // 检查账号是否存在
        let exists = {
            let entries = self.entries.lock();
            entries.iter().any(|e| e.id == id)
        };
        if !exists {
            anyhow::bail!("账号不存在: {}", id);
        }
        // 应用本次更新后的账号预览：试刷新必须按「将要落库的配置」发起（认证方式、区域、
        // 代理等都以本次更新为准），否则同时换代理 / 区域时会拿旧配置得出与最终配置无关的结论
        let temp_cred = {
            let entries = self.entries.lock();
            let entry = entries.iter().find(|e| e.id == id).unwrap();
            let mut cred = entry.credentials.clone();
            if let Some(ref rt) = update.refresh_token {
                cred.refresh_token = Some(rt.clone());
            }
            Self::apply_update_fields(&mut cred, &update);
            cred
        };
        // refreshToken / clientId / IdC 的 clientSecret 变更，需要先试刷新验证，失败则不写入
        let needs_revalidation = Self::update_requires_revalidation(&update, &temp_cred);

        if needs_revalidation {
            let effective_proxy = temp_cred.effective_proxy(self.proxy.as_ref());
            let validated =
                refresh_token(&temp_cred, &self.config, effective_proxy.as_ref()).await?;

            // 更新账号（保留验证后的 access_token 和 expires_at）
            let mut entries = self.entries.lock();
            if let Some(entry) = entries.iter_mut().find(|e| e.id == id) {
                entry.credentials.access_token = validated.access_token;
                entry.credentials.expires_at = validated.expires_at;
                if let Some(profile_arn) = validated.profile_arn {
                    entry.credentials.profile_arn = Some(profile_arn);
                }
                if let Some(rt) = validated.refresh_token {
                    entry.credentials.refresh_token = Some(rt);
                }
                // 应用用户更新的字段
                Self::apply_update_fields(&mut entry.credentials, &update);
                // 重置失败计数
                entry.failure_count = 0;
            }
        } else {
            // 不涉及需验证的凭据字段，直接更新配置字段
            let mut entries = self.entries.lock();
            if let Some(entry) = entries.iter_mut().find(|e| e.id == id) {
                Self::apply_update_fields(&mut entry.credentials, &update);
            }
        }

        // 账号配置（如 profileArn、refreshToken）可能改变其模型权限，旧探测结果作废
        self.invalidate_model_support(id);

        self.persist_credentials()?;
        // 只记录字段名不记录值：clientSecret / refreshToken / proxyPassword 等是敏感信息，
        // 事后排查「是否有人改过这些字段」时靠这行日志
        tracing::info!(
            "成功更新账号 #{}，涉及字段: [{}]{}",
            id,
            Self::updated_field_names(&update).join(", "),
            if needs_revalidation {
                "（已用新凭据试刷新验证）"
            } else {
                ""
            }
        );
        Ok(())
    }

    /// 将 UpdateCredentialRequest 中的非 None 字段应用到账号
    pub(crate) fn apply_update_fields(
        cred: &mut KiroCredentials,
        update: &crate::admin::types::UpdateCredentialRequest,
    ) {
        let identity_updated = Self::update_changes_subscription_identity(update);

        if let Some(ref am) = update.auth_method {
            cred.auth_method = Some(canonicalize_auth_method_value(am).to_string());
        }
        if let Some(ref ci) = update.client_id {
            cred.client_id = if ci.is_empty() {
                None
            } else {
                Some(ci.clone())
            };
        }
        if let Some(ref pa) = update.profile_arn {
            cred.profile_arn = if pa.is_empty() {
                None
            } else {
                Some(pa.clone())
            };
        }
        if let Some(ref cs) = update.client_secret {
            cred.client_secret = if cs.is_empty() {
                None
            } else {
                Some(cs.clone())
            };
        }
        if let Some(ref ar) = update.auth_region {
            cred.auth_region = if ar.is_empty() {
                None
            } else {
                Some(ar.clone())
            };
        }
        if let Some(ref ar) = update.api_region {
            cred.api_region = if ar.is_empty() {
                None
            } else {
                Some(ar.clone())
            };
        }
        if let Some(ref mi) = update.machine_id {
            cred.machine_id = if mi.is_empty() {
                None
            } else {
                Some(mi.clone())
            };
        }
        if let Some(ref em) = update.email {
            cred.email = if em.is_empty() {
                None
            } else {
                Some(em.clone())
            };
        }
        if let Some(ref nn) = update.nickname {
            cred.nickname = if nn.is_empty() {
                None
            } else {
                Some(nn.clone())
            };
        }
        if let Some(ref pv) = update.provider {
            cred.provider = if pv.is_empty() {
                None
            } else {
                Some(pv.clone())
            };
        }
        if let Some(ref pu) = update.proxy_url {
            cred.proxy_url = if pu.is_empty() {
                None
            } else {
                Some(pu.clone())
            };
        }
        if let Some(ref pu) = update.proxy_username {
            cred.proxy_username = if pu.is_empty() {
                None
            } else {
                Some(pu.clone())
            };
        }
        if let Some(ref pp) = update.proxy_password {
            cred.proxy_password = if pp.is_empty() {
                None
            } else {
                Some(pp.clone())
            };
        }
        if let Some(ta) = update.thinking_adaptive {
            cred.thinking_adaptive = ta;
        }
        if let Some(cp) = update.cli_protocol {
            cred.cli_protocol = cp;
        }
        if identity_updated {
            cred.subscription_title = None;
        }
    }

    /// 删除账号（Admin API）
    ///
    /// # 行为
    /// 1. 验证账号存在
    /// 2. 从 entries 移除
    /// 3. 如果删除的是当前账号，切换到优先级最高的可用账号
    /// 4. 没有可用账号时，将 current_id 重置为 0
    /// 5. 持久化到文件
    ///
    /// # 返回
    /// - `Ok(())` - 删除成功
    /// - `Err(_)` - 账号不存在或持久化失败
    pub async fn delete_credential(&self, id: u64) -> anyhow::Result<()> {
        let _operation_guard = self.credential_admin_lock.lock().await;

        {
            let mut entries = self.entries.lock();
            let mut current_id = self.current_id.lock();
            let index = entries
                .iter()
                .position(|entry| entry.id == id)
                .ok_or_else(|| anyhow::anyhow!("账号不存在: {}", id))?;

            entries.remove(index);

            if *current_id == id {
                *current_id = entries
                    .iter()
                    .filter(|entry| !entry.disabled)
                    .min_by_key(|entry| entry.credentials.priority)
                    .map(|entry| entry.id)
                    .unwrap_or(0);
            }
        }

        self.invalidate_model_support(id);

        // 持久化更改
        self.persist_credentials()?;

        tracing::info!("已删除账号 #{}", id);
        Ok(())
    }
}
