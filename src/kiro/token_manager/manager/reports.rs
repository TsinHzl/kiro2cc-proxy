//! 凭据状态上报：限流（throttled）、成功（success）等运行时状态回报与轮转联动。
use super::super::PermanentSelectionError;
use super::super::entry::{CredentialEntry, DisabledReason};
use super::super::types::{
    MAX_FAILURES_PER_CREDENTIAL, MultiTokenManager, QUOTA_EXHAUSTED_ALL_MARKER,
};

use chrono::{Datelike, Utc};
use std::time::Instant;

impl MultiTokenManager {
    /// 报告指定账号被限流（429 响应）
    pub fn report_throttled(&self, id: u64) {
        let mut entries = self.entries.lock();
        if let Some(entry) = entries.iter_mut().find(|e| e.id == id) {
            entry.throttle_count += 1;
            entry.last_throttled_at = Some(Instant::now());
            entry.last_throttled_wall = Some(Utc::now());
            tracing::debug!("账号 #{} 被限流（累计 {} 次）", id, entry.throttle_count);
        }
        // throttle_count 在下次 success/failure 时随 debounce 一起落盘
        self.mark_stats_changed();
    }

    /// 报告指定账号被限流并增加轮转偏移量
    ///
    /// 用于 429 场景：增加 rotation_bias 使选择算法优先选择其他账号，
    /// 不影响 success_count 和 failure_count
    pub fn report_throttled_for_rotation(&self, id: u64) {
        let mut entries = self.entries.lock();
        if let Some(entry) = entries.iter_mut().find(|e| e.id == id) {
            entry.rotation_bias = entry.rotation_bias.saturating_add(1);
            entry.rotation_biased_at = Some(Instant::now());
            tracing::debug!("账号 #{} rotation_bias 递增至 {}", id, entry.rotation_bias);
        }
    }

    /// 报告指定账号 API 调用成功
    ///
    /// 重置该账号的失败计数
    ///
    /// # Arguments
    /// * `id` - 账号 ID（来自 CallContext）
    pub fn report_success(&self, id: u64) {
        {
            let mut entries = self.entries.lock();
            if let Some(entry) = entries.iter_mut().find(|e| e.id == id) {
                entry.failure_count = 0;
                entry.success_count += 1;
                entry.rotation_bias = 0;
                entry.last_used_at = Some(Utc::now().to_rfc3339());
                tracing::debug!(
                    "账号 #{} API 调用成功（累计 {} 次）",
                    id,
                    entry.success_count
                );
            }
        }
        self.save_stats_debounced();
    }

    /// 报告指定账号 API 调用失败
    ///
    /// 增加失败计数，达到阈值时禁用账号并切换到优先级最高的可用账号
    /// 返回是否还有可用账号可以重试
    ///
    /// # Arguments
    /// * `id` - 账号 ID（来自 CallContext）
    pub fn report_failure(&self, id: u64) -> bool {
        let result = {
            let mut entries = self.entries.lock();
            let mut current_id = self.current_id.lock();

            let entry = match entries.iter_mut().find(|e| e.id == id) {
                Some(e) => e,
                None => return entries.iter().any(|e| !e.disabled),
            };

            // 已禁用的账号直接返回，避免覆盖其原始禁用原因（如 QuotaExceeded/Manual）。
            // 并发下若该账号已被 report_quota_exhausted 等禁用，这里不应再累加失败计数。
            if entry.disabled {
                return entries.iter().any(|e| !e.disabled);
            }

            entry.failure_count += 1;
            entry.last_used_at = Some(Utc::now().to_rfc3339());
            let failure_count = entry.failure_count;

            tracing::warn!(
                "账号 #{} API 调用失败（{}/{}）",
                id,
                failure_count,
                MAX_FAILURES_PER_CREDENTIAL
            );

            if failure_count >= MAX_FAILURES_PER_CREDENTIAL {
                entry.disabled = true;
                entry.disabled_reason = Some(DisabledReason::TooManyFailures);
                tracing::error!("账号 #{} 已连续失败 {} 次，已被禁用", id, failure_count);

                // 切换到优先级最高的可用账号
                if let Some(next) = entries
                    .iter()
                    .filter(|e| !e.disabled)
                    .min_by_key(|e| e.credentials.priority)
                {
                    *current_id = next.id;
                    tracing::info!(
                        "已切换到账号 #{}（优先级 {}）",
                        next.id,
                        next.credentials.priority
                    );
                } else {
                    tracing::error!("所有账号均已禁用！");
                }
            }

            (
                entries.iter().any(|e| !e.disabled),
                failure_count >= MAX_FAILURES_PER_CREDENTIAL,
            )
        };
        let (result, just_disabled) = result;
        if just_disabled {
            // 禁用原因是关键状态，跳过防抖立即落盘
            self.save_changed_stats();
        } else {
            self.save_stats_debounced();
        }
        result
    }

    /// 报告指定账号 refreshToken 已被服务端撤销（invalid_grant）
    ///
    /// 立即禁用该账号，不计入 `refresh_failure_count`（永久性失效，需人工更换凭证，
    /// 与瞬态刷新失败区分，因此不参与全灭自愈）
    /// 返回是否还有可用账号
    pub fn report_refresh_token_invalid(&self, id: u64) -> bool {
        let result = {
            let mut entries = self.entries.lock();

            let entry = match entries.iter_mut().find(|e| e.id == id) {
                Some(e) => e,
                None => return entries.iter().any(|e| !e.disabled),
            };

            if entry.disabled {
                return entries.iter().any(|e| !e.disabled);
            }

            entry.disabled = true;
            entry.disabled_reason = Some(DisabledReason::InvalidRefreshToken);

            tracing::error!(
                "账号 #{} 的 refreshToken 已被服务端撤销（invalid_grant），已被禁用，需人工更换凭证",
                id
            );

            entries.iter().any(|e| !e.disabled)
        };
        // 禁用原因是关键状态，跳过防抖立即落盘
        self.save_changed_stats();
        result
    }

    /// 报告指定账号 Token 刷新失败（非 invalid_grant 的瞬态失败）
    ///
    /// 增加 `refresh_failure_count`，达到 `MAX_FAILURES_PER_CREDENTIAL` 阈值后禁用账号
    /// （`disabled_reason = TooManyRefreshFailures`）
    /// 返回是否还有可用账号
    pub fn report_refresh_failure(&self, id: u64) -> bool {
        let result = {
            let mut entries = self.entries.lock();

            let entry = match entries.iter_mut().find(|e| e.id == id) {
                Some(e) => e,
                None => return entries.iter().any(|e| !e.disabled),
            };

            if entry.disabled {
                return entries.iter().any(|e| !e.disabled);
            }

            entry.refresh_failure_count += 1;
            let refresh_failure_count = entry.refresh_failure_count;

            tracing::warn!(
                "账号 #{} Token 刷新失败（{}/{}）",
                id,
                refresh_failure_count,
                MAX_FAILURES_PER_CREDENTIAL
            );

            if refresh_failure_count >= MAX_FAILURES_PER_CREDENTIAL {
                entry.disabled = true;
                entry.disabled_reason = Some(DisabledReason::TooManyRefreshFailures);
                tracing::error!(
                    "账号 #{} 已连续刷新失败 {} 次，已被禁用",
                    id,
                    refresh_failure_count
                );
            }

            (
                entries.iter().any(|e| !e.disabled),
                refresh_failure_count >= MAX_FAILURES_PER_CREDENTIAL,
            )
        };
        let (result, just_disabled) = result;
        if just_disabled {
            self.save_changed_stats();
        } else {
            self.save_stats_debounced();
        }
        result
    }

    /// 报告指定账号缺少 profileArn（企业 IdC 账号必需字段）
    ///
    /// 用于数据面/MCP 接口返回 400 "profileArn is required" 的场景：
    /// - 立即禁用该账号（确定性配置缺陷，重试与继续失败计数均无意义）
    /// - 切换到下一个可用账号继续重试
    /// - 返回是否还有可用账号
    pub fn report_profile_arn_missing(&self, id: u64) -> bool {
        let result = {
            let mut entries = self.entries.lock();
            let mut current_id = self.current_id.lock();

            let entry = match entries.iter_mut().find(|e| e.id == id) {
                Some(e) => e,
                None => return entries.iter().any(|e| !e.disabled),
            };

            // 已禁用的账号直接返回，避免覆盖其原始禁用原因
            if entry.disabled {
                return entries.iter().any(|e| !e.disabled);
            }

            entry.disabled = true;
            entry.disabled_reason = Some(DisabledReason::ProfileArnMissing);
            entry.last_used_at = Some(Utc::now().to_rfc3339());
            // 设为阈值，便于在管理面板中直观看到该账号已不可用
            entry.failure_count = MAX_FAILURES_PER_CREDENTIAL;

            tracing::error!(
                "账号 #{} 缺少 profileArn（企业 IdC 账号必需），已被禁用，需在账号配置中补充该字段",
                id
            );

            // 切换到优先级最高的可用账号
            if let Some(next) = entries
                .iter()
                .filter(|e| !e.disabled)
                .min_by_key(|e| e.credentials.priority)
            {
                *current_id = next.id;
                tracing::info!(
                    "已切换到账号 #{}（优先级 {}）",
                    next.id,
                    next.credentials.priority
                );
                true
            } else {
                tracing::error!("所有账号均已禁用！");
                false
            }
        };
        // 禁用原因是关键状态，跳过 30s 防抖立即落盘，避免进程重启丢失
        self.save_changed_stats();
        result
    }

    /// 报告指定账号额度已用尽
    ///
    /// 用于处理 402（IDE 形态）/ 400（cliProtocol 形态）且 reason 为 `MONTHLY_REQUEST_COUNT` 的场景：
    /// - 立即禁用该账号（不等待连续失败阈值）
    /// - 切换到下一个可用账号继续重试
    /// - 返回是否还有可用账号
    pub fn report_quota_exhausted(&self, id: u64) -> bool {
        let result = {
            let mut entries = self.entries.lock();
            let mut current_id = self.current_id.lock();

            let entry = match entries.iter_mut().find(|e| e.id == id) {
                Some(e) => e,
                None => return entries.iter().any(|e| !e.disabled),
            };

            if entry.disabled {
                return entries.iter().any(|e| !e.disabled);
            }

            let now = Utc::now();
            entry.disabled = true;
            entry.disabled_reason = Some(DisabledReason::QuotaExceeded);
            entry.last_used_at = Some(now.to_rfc3339());
            entry.quota_exhausted_at = Some(now);
            // 设为阈值，便于在管理面板中直观看到该账号已不可用
            entry.failure_count = MAX_FAILURES_PER_CREDENTIAL;

            tracing::error!(
                "账号 #{} 额度已用尽（MONTHLY_REQUEST_COUNT），已被禁用（{} 后的自然月将自动恢复）",
                id,
                now.format("%Y-%m")
            );

            // 切换到优先级最高的可用账号
            if let Some(next) = entries
                .iter()
                .filter(|e| !e.disabled)
                .min_by_key(|e| e.credentials.priority)
            {
                *current_id = next.id;
                tracing::info!(
                    "已切换到账号 #{}（优先级 {}）",
                    next.id,
                    next.credentials.priority
                );
                true
            } else {
                tracing::error!("所有账号均已禁用！");
                false
            }
        };
        // 禁用原因是关键状态，跳过 30s 防抖立即落盘，避免进程重启丢失
        self.save_changed_stats();
        result
    }

    /// 跨自然月（或到达上游 nextDateReset）后自动解除因额度用尽 / 触达保留底线而禁用的账号
    ///
    /// Kiro 的 MONTHLY_REQUEST_COUNT 按自然月重置，因此只要当前月份不同于
    /// 被判定耗尽时的月份（或已到达上游返回的 `quota_reset_at`），就应重新放回可用池；
    /// 若下个周期仍无额度，上游会再次返回 402 或校准后重新禁用。
    ///
    /// 返回被恢复的账号数量。
    pub(crate) fn recover_expired_quota_disables(&self) -> usize {
        let now = Utc::now();
        let now_year_month = (now.year(), now.month());
        let recovered = {
            let mut entries = self.entries.lock();
            let mut snapshots = self.balance_snapshots.lock();
            let mut ids = Vec::new();
            for e in entries.iter_mut() {
                let is_quota_disable = matches!(
                    e.disabled_reason,
                    Some(DisabledReason::QuotaExceeded | DisabledReason::QuotaLimitReached)
                );
                if !e.disabled || !is_quota_disable {
                    continue;
                }
                // 若有精确的上游重置时间（quota_reset_at），以之为准；否则按自然月切换判定
                let should_recover = if let Some(reset_at) = e.quota_reset_at {
                    now >= reset_at
                } else {
                    // 缺失时间戳（旧版本数据）视为可恢复，避免账号被永久钉死
                    let same_month = e
                        .quota_exhausted_at
                        .is_some_and(|t| (t.year(), t.month()) == now_year_month);
                    !same_month
                };
                if !should_recover {
                    continue;
                }
                e.clear_quota_disable();
                e.failure_count = 0;
                // 在同一锁作用域内原子移除旧周期快照，避免并发请求读到已过期旧值
                snapshots.remove(&e.id);
                ids.push(e.id);
            }
            ids
        };

        if !recovered.is_empty() {
            tracing::info!(
                "已跨重置周期，自动恢复 {} 个额度受限/耗尽的账号: {:?}",
                recovered.len(),
                recovered
            );
            if let Err(e) = self.persist_credentials() {
                tracing::warn!("恢复额度受限账号后持久化失败: {}", e);
            }
            self.save_changed_stats();
        }
        recovered.len()
    }

    pub(crate) fn describe_unavailable(&self, model: Option<&str>, scope_ids: &[u64]) -> String {
        self.selection_error(model, scope_ids).to_string()
    }

    /// 生成"无可用账号"的诊断，并标识同一请求是否应停止重试
    ///
    /// 直接读取 disabled_reason 而非仅 disabled，避免额度耗尽/连续失败/手动禁用
    /// 三种完全不同的原因在错误消息中塌缩成同一句"均已禁用"。
    /// `scope_ids` 为空表示全局账号池，否则为绑定的账号白名单。
    ///
    /// `model` 与 `select_next_credential` 保持一致的过滤逻辑：不支持该模型
    /// （如非付费订阅账号请求 opus）的账号本就不会被纳入候选，必须先排除，
    /// 否则"该模型专属账号全部额度耗尽、其余模型账号健康"时 quota 计数会被
    /// 无关账号稀释，导致 `QUOTA_EXHAUSTED_ALL_MARKER` 永远不会触发。
    pub(crate) fn selection_error(&self, model: Option<&str>, scope_ids: &[u64]) -> anyhow::Error {
        let entries = self.entries.lock();
        let bound: Vec<&CredentialEntry> = entries
            .iter()
            .filter(|e| scope_ids.is_empty() || scope_ids.contains(&e.id))
            .collect();
        let scope_label = if scope_ids.is_empty() {
            "账号"
        } else {
            "绑定的账号"
        };

        // 单次遍历同时产出两组，保证 in_scope 与 mismatched 来自同一份探测缓存快照
        let (in_scope, mismatched): (Vec<&CredentialEntry>, Vec<&CredentialEntry>) = bound
            .iter()
            .copied()
            .partition(|e| self.tier_allows_model(e.id, &e.credentials, model));
        let model_mismatch = mismatched.len();
        let total = in_scope.len();

        if total == 0 {
            return PermanentSelectionError(format!(
                "{}中没有支持该模型的账号（共 {} 个）",
                scope_label,
                bound.len()
            ))
            .into();
        }

        let quota = in_scope
            .iter()
            .filter(|e| e.disabled_reason == Some(DisabledReason::QuotaExceeded))
            .count();
        let reserve_limited = in_scope
            .iter()
            .filter(|e| e.disabled_reason == Some(DisabledReason::QuotaLimitReached))
            .count();
        let failures = in_scope
            .iter()
            .filter(|e| e.disabled_reason == Some(DisabledReason::TooManyFailures))
            .count();
        let profile_arn_missing = in_scope
            .iter()
            .filter(|e| e.disabled_reason == Some(DisabledReason::ProfileArnMissing))
            .count();
        let revoked = in_scope
            .iter()
            .filter(|e| e.disabled_reason == Some(DisabledReason::InvalidRefreshToken))
            .count();
        let manual = in_scope
            .iter()
            .filter(|e| e.disabled_reason == Some(DisabledReason::Manual))
            .count();

        // 全部因额度耗尽或触达保留底线而不可用：附带机器可识别标记，供上层映射为 402
        if quota == total {
            return PermanentSelectionError(format!(
                "{}{}（共 {} 个）[{}]",
                scope_label,
                DisabledReason::QuotaExceeded.describe(),
                total,
                QUOTA_EXHAUSTED_ALL_MARKER
            ))
            .into();
        }
        if reserve_limited == total {
            return PermanentSelectionError(format!(
                "{}{}（共 {} 个）[{}]",
                scope_label,
                DisabledReason::QuotaLimitReached.describe(),
                total,
                QUOTA_EXHAUSTED_ALL_MARKER
            ))
            .into();
        }
        if quota + reserve_limited == total {
            return PermanentSelectionError(format!(
                "{}均不可用（共 {} 个：{} 个额度用尽，{} 个已达保留额度下限）[{}]",
                scope_label, total, quota, reserve_limited, QUOTA_EXHAUSTED_ALL_MARKER
            ))
            .into();
        }

        let mut parts = Vec::new();
        if quota > 0 {
            parts.push(format!("{} 个额度用尽", quota));
        }
        if reserve_limited > 0 {
            parts.push(format!("{} 个已达保留额度下限", reserve_limited));
        }
        if failures > 0 {
            parts.push(format!("{} 个连续认证失败", failures));
        }
        if profile_arn_missing > 0 {
            parts.push(format!("{} 个缺少 profileArn", profile_arn_missing));
        }
        if manual > 0 {
            parts.push(format!("{} 个手动禁用", manual));
        }
        if revoked > 0 {
            parts.push(format!("{} 个 refreshToken 已被撤销", revoked));
        }
        let others = total.saturating_sub(
            quota + reserve_limited + failures + profile_arn_missing + manual + revoked,
        );
        if others > 0 {
            parts.push(format!("{} 个无有效 Token", others));
        }
        if model_mismatch > 0 {
            parts.push(format!("{} 个不支持该模型", model_mismatch));
        }

        let message = if parts.is_empty() {
            format!("{}均不可用（共 {} 个）", scope_label, total)
        } else {
            format!(
                "{}均不可用（共 {} 个：{}）",
                scope_label,
                total,
                parts.join("，")
            )
        };
        if others == 0 && failures == 0 {
            PermanentSelectionError(message).into()
        } else {
            anyhow::Error::msg(message)
        }
    }
}
