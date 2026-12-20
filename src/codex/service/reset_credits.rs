//! 主动重置额度：查询「主动重置次数」明细、消耗 1 次立即重置账号限流窗口。
//!
//! 流程参考 codex2api：
//! - 查询：GET wham/rate-limit-reset-credits（零额度成本），过滤出可用的 codex 重置券，
//!   用权威 available_count 校准本地快照；
//! - 消耗：POST wham/rate-limit-reset-credits/consume，带随机幂等键 `redeem_request_id`；
//!   同一账号串行执行；401 先刷新令牌，再用同一幂等键重试一次；成功后本地乐观递减、
//!   清除冷却并刷新额度快照。

use serde::Serialize;

use super::*;

/// 主动重置次数明细里的单张券
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetCreditView {
    pub id: String,
    pub granted_at: String,
    pub expires_at: String,
}

/// GET reset-credits 响应
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetCreditsDetail {
    pub available_count: u32,
    /// 当下「可应用」的张数（未触限时为 0）
    pub applicable_count: u32,
    pub credits: Vec<ResetCreditView>,
}

/// POST reset-credits 响应
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetCreditsOutcome {
    pub message: String,
    pub rate_limit_reset_credits: Option<u32>,
    pub windows_reset: u32,
    pub usage_refreshed: bool,
}

/// 重置额度操作失败（附带 HTTP 状态码供 admin 层透传）
#[derive(Debug, Clone)]
pub struct ResetCreditsError {
    pub status: StatusCode,
    pub message: String,
}

impl ResetCreditsError {
    fn bad_gateway(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_GATEWAY,
            message: message.into(),
        }
    }

    fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: message.into(),
        }
    }

    fn not_found() -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: "账号不存在".into(),
        }
    }
}

impl CodexService {
    fn reset_lock(&self, id: u64) -> Arc<tokio::sync::Mutex<()>> {
        self.reset_locks
            .lock()
            .entry(id)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    /// 查询账号「主动重置次数」明细（每张券的发放/过期时间），顺带校准本地次数快照
    pub async fn get_reset_credits(
        &self,
        id: u64,
    ) -> Result<ResetCreditsDetail, ResetCreditsError> {
        let mut account = self
            .store
            .get(id)
            .ok_or_else(ResetCreditsError::not_found)?;
        if account.access_token.trim().is_empty() {
            return Err(ResetCreditsError::bad_gateway(
                "账号没有可用的 access token，请先刷新账号",
            ));
        }
        let mut retried = false;
        let body: upstream::ResetCreditsList = loop {
            let response =
                upstream::get_reset_credits(&self.http, &self.reset_credits_url, &account)
                    .await
                    .map_err(|e| {
                        ResetCreditsError::bad_gateway(format!("查询重置次数失败：{e}"))
                    })?;
            let status = response.status();
            if status == StatusCode::UNAUTHORIZED && !retried && !account.at_only() {
                retried = true;
                account = self.refresh_account(id, true).await.map_err(|e| {
                    ResetCreditsError::bad_gateway(format!(
                        "上游鉴权失败（401），自动刷新账号失败：{e}"
                    ))
                })?;
                continue;
            }
            if !status.is_success() {
                return Err(reset_error_for_status(status, "查询重置次数失败"));
            }
            break response.json().await.map_err(|e| {
                ResetCreditsError::bad_gateway(format!("解析重置次数响应失败：{e}"))
            })?;
        };

        let credits = body.available_codex_credits();
        let available = if body.available_count == 0 && !credits.is_empty() {
            credits.len() as u32
        } else {
            body.available_count
        };
        let applicable = self
            .store
            .update(id, |a| {
                a.usage.rate_limit_reset_credits = Some(available);
                a.usage.applicable_reset_credits.unwrap_or(0)
            })
            .unwrap_or(0);
        Ok(ResetCreditsDetail {
            available_count: available,
            applicable_count: applicable,
            credits: credits
                .into_iter()
                .map(|c| ResetCreditView {
                    id: c.id.clone(),
                    granted_at: c.granted_at.clone(),
                    expires_at: c.effective_expires_at().to_string(),
                })
                .collect(),
        })
    }

    /// 消耗账号 1 次「主动重置次数」立即重置 Codex 额度
    pub async fn reset_credits(&self, id: u64) -> Result<ResetCreditsOutcome, ResetCreditsError> {
        let initial = self
            .store
            .get(id)
            .ok_or_else(ResetCreditsError::not_found)?;
        if initial.access_token.trim().is_empty() {
            return Err(ResetCreditsError::bad_gateway(
                "账号没有可用的 access token，请先刷新账号",
            ));
        }
        let lock = self.reset_lock(id);
        let _guard = lock.lock().await;

        // 锁内重读：避免并发请求基于旧的次数快照重复消耗
        let mut account = self
            .store
            .get(id)
            .ok_or_else(ResetCreditsError::not_found)?;
        if let Some(count) = account.usage.rate_limit_reset_credits
            && count == 0
        {
            return Err(ResetCreditsError::conflict("该账号没有可用的主动重置次数"));
        }

        // 整个重置操作（含 401 刷新后的重试）复用同一个幂等键，避免上游重复扣减
        let redeem_request_id = uuid::Uuid::new_v4().to_string();
        let mut retried = false;
        let result: upstream::ResetCreditsList = loop {
            let response = upstream::consume_reset_credit(
                &self.http,
                &self.reset_credits_consume_url,
                &account,
                &redeem_request_id,
            )
            .await
            .map_err(|e| ResetCreditsError::bad_gateway(format!("重置额度请求失败：{e}")))?;
            let status = response.status();
            if status == StatusCode::UNAUTHORIZED && !retried && !account.at_only() {
                retried = true;
                account = self.refresh_account(id, true).await.map_err(|e| {
                    ResetCreditsError::bad_gateway(format!(
                        "上游鉴权失败（401），自动刷新账号失败：{e}"
                    ))
                })?;
                continue;
            }
            if status == StatusCode::CONFLICT {
                return Err(ResetCreditsError::conflict("该账号没有可用的主动重置次数"));
            }
            if !status.is_success() {
                return Err(reset_error_for_status(status, "重置额度失败"));
            }
            // consume 成功响应尽力解析（可能为空），解析失败不影响成功判定
            break response.json().await.unwrap_or_default();
        };
        let _ = result;

        // 乐观递减剩余次数并清除冷却（额度已被重置）
        let remaining = self
            .store
            .update(id, |a| {
                a.cooldown_until = None;
                let next = a
                    .usage
                    .rate_limit_reset_credits
                    .map(|n| n.saturating_sub(1));
                a.usage.rate_limit_reset_credits = next;
                a.usage.applicable_reset_credits = Some(0);
                next
            })
            .flatten();

        // 异步对齐：刷新额度快照拿到重置后的窗口与权威剩余次数
        let usage_refreshed = match self.refresh_usage(id).await {
            Ok(fresh) => {
                if fresh.usage.rate_limit_reset_credits.is_none() {
                    self.store.update(id, |a| {
                        a.usage.rate_limit_reset_credits = remaining;
                    });
                }
                true
            }
            Err(e) => {
                tracing::warn!(account = id, error = %e, "主动重置后刷新额度失败");
                false
            }
        };
        let final_count = self
            .store
            .get(id)
            .and_then(|a| a.usage.rate_limit_reset_credits);
        Ok(ResetCreditsOutcome {
            message: "已重置额度".into(),
            rate_limit_reset_credits: final_count,
            windows_reset: 0,
            usage_refreshed,
        })
    }
}

fn reset_error_for_status(status: StatusCode, prefix: &str) -> ResetCreditsError {
    let message = match status {
        StatusCode::TOO_MANY_REQUESTS => "上游限流（429），请稍后重试".to_string(),
        StatusCode::UNAUTHORIZED => "上游鉴权失败（401），请先刷新账号后重试".to_string(),
        other => format!("{prefix}：上游返回 {other}"),
    };
    ResetCreditsError::bad_gateway(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderMap;
    use axum::response::IntoResponse;
    use std::sync::atomic::{AtomicUsize, Ordering};

    async fn fake_upstream(consumed: Arc<AtomicUsize>) -> String {
        let app = axum::Router::new()
            .route(
                "/reset-credits",
                axum::routing::get(|headers: HeaderMap| async move {
                    if headers["authorization"] != "Bearer good" {
                        return StatusCode::UNAUTHORIZED.into_response();
                    }
                    axum::Json(json!({
                        "available_count": 2,
                        "credits": [
                            {"id": "c1", "reset_type": "codex_rate_limits", "status": "available", "granted_at": "2026-12-01T00:00:00Z", "expires_at": "2026-12-30T00:00:00Z"},
                            {"id": "c2", "reset_type": "codex_rate_limits", "status": "available", "granted_at": "2026-12-02T00:00:00Z", "consumable_until": "2026-12-20T00:00:00Z"},
                            {"id": "c3", "reset_type": "other", "status": "available", "expires_at": "2026-12-30T00:00:00Z"}
                        ]
                    }))
                    .into_response()
                }),
            )
            .route(
                "/reset-credits/consume",
                axum::routing::post(move |headers: HeaderMap, axum::Json(body): axum::Json<Value>| {
                    let consumed = Arc::clone(&consumed);
                    async move {
                        if headers["authorization"] != "Bearer good" {
                            return StatusCode::UNAUTHORIZED.into_response();
                        }
                        assert!(body["redeem_request_id"].as_str().is_some_and(|s| !s.is_empty()));
                        consumed.fetch_add(1, Ordering::SeqCst);
                        axum::Json(json!({"code": "ok", "windows_reset": 2})).into_response()
                    }
                }),
            )
            .route(
                "/usage",
                axum::routing::get(|| async {
                    axum::Json(json!({
                        "plan_type": "plus",
                        "rate_limit": {
                            "primary_window": {"used_percent": 0.0, "limit_window_seconds": 18000, "reset_after_seconds": 18000}
                        },
                        "rate_limit_reset_credits": {"available_count": 1, "applicable_available_count": 0}
                    }))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn service(base: &str, token: &str) -> Arc<CodexService> {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let mut svc =
            CodexService::build(dir.join("codex_accounts.json"), None, TlsBackend::Rustls).unwrap();
        svc.reset_credits_url = format!("{base}/reset-credits");
        svc.reset_credits_consume_url = format!("{base}/reset-credits/consume");
        svc.usage_url = format!("{base}/usage");
        svc.store.upsert(super::super::new_account(
            token.into(),
            None,
            oauth::Identity {
                email: "a@x.com".into(),
                chatgpt_account_id: "acct-0".into(),
                plan_type: "plus".into(),
                expires_at: None,
                subscription_expires_at: None,
            },
        ));
        Arc::new(svc)
    }

    #[tokio::test]
    async fn reset_credits_detail_lists_available_credits_and_calibrates_count() {
        let consumed = Arc::new(AtomicUsize::new(0));
        let svc = service(&fake_upstream(consumed).await, "good");
        let detail = svc.get_reset_credits(1).await.unwrap();
        assert_eq!(detail.available_count, 2);
        assert_eq!(detail.applicable_count, 0);
        assert_eq!(detail.credits.len(), 2);
        assert_eq!(detail.credits[0].id, "c1");
        assert_eq!(detail.credits[0].expires_at, "2026-12-30T00:00:00Z");
        assert_eq!(detail.credits[1].expires_at, "2026-12-20T00:00:00Z");
        assert_eq!(
            svc.store.get(1).unwrap().usage.rate_limit_reset_credits,
            Some(2)
        );
    }

    #[tokio::test]
    async fn reset_credits_consumes_once_and_refreshes_usage() {
        let consumed = Arc::new(AtomicUsize::new(0));
        let svc = service(&fake_upstream(consumed.clone()).await, "good");
        svc.store.update(1, |a| {
            a.usage.rate_limit_reset_credits = Some(1);
            a.cooldown_until = Some(Utc::now() + chrono::Duration::minutes(5));
        });
        let outcome = svc.reset_credits(1).await.unwrap();
        assert_eq!(consumed.load(Ordering::SeqCst), 1);
        assert!(outcome.usage_refreshed);
        // 刷新后的权威次数覆盖本地乐观值
        assert_eq!(outcome.rate_limit_reset_credits, Some(1));
        let account = svc.store.get(1).unwrap();
        assert!(account.cooldown_until.is_none());

        // 次数为 0 时直接拒绝，不调用上游
        svc.store
            .update(1, |a| a.usage.rate_limit_reset_credits = Some(0));
        let err = svc.reset_credits(1).await.unwrap_err();
        assert_eq!(err.status, StatusCode::CONFLICT);
        assert_eq!(consumed.load(Ordering::SeqCst), 1);
    }
}

#[cfg(test)]
mod subscription_tests {
    use super::*;
    use axum::http::HeaderMap;
    use axum::response::IntoResponse;

    async fn fake_subscriptions(expires: &'static str) -> String {
        let app = axum::Router::new().route(
            "/subscriptions",
            axum::routing::get(move |headers: HeaderMap, uri: axum::http::Uri| async move {
                let query = uri.query().unwrap_or("");
                assert!(query.contains("account_id=acct-0"), "query={query}");
                if headers["authorization"] != "Bearer good" {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                axum::Json(
                    json!({"plan_type": "team5x", "active_until": expires, "will_renew": true}),
                )
                .into_response()
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn service(base: &str) -> Arc<CodexService> {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let mut svc =
            CodexService::build(dir.join("codex_accounts.json"), None, TlsBackend::Rustls).unwrap();
        svc.subscriptions_url = format!("{base}/subscriptions");
        svc.store.upsert(super::super::new_account(
            "good".into(),
            None,
            oauth::Identity {
                email: "a@x.com".into(),
                chatgpt_account_id: "acct-0".into(),
                plan_type: "team5x".into(),
                expires_at: None,
                subscription_expires_at: None,
            },
        ));
        Arc::new(svc)
    }

    #[tokio::test]
    async fn sync_subscription_persists_active_until() {
        let svc = service(&fake_subscriptions("2099-01-09T00:00:00Z").await);
        assert!(svc.sync_subscription(1).await);
        assert_eq!(
            svc.store
                .get(1)
                .unwrap()
                .subscription_expires_at
                .unwrap()
                .to_rfc3339(),
            "2099-01-09T00:00:00+00:00"
        );
        // 已过去的到期时间不写入
        let svc = service(&fake_subscriptions("2020-01-09T00:00:00Z").await);
        assert!(!svc.sync_subscription(1).await);
        assert!(svc.store.get(1).unwrap().subscription_expires_at.is_none());
    }

    #[tokio::test]
    async fn sync_subscription_skips_missing_account_and_user_workspace() {
        let svc = service(&fake_subscriptions("2099-01-09T00:00:00Z").await);
        assert!(!svc.sync_subscription(99).await);
        svc.store
            .update(1, |a| a.chatgpt_account_id = "user-abc".into());
        assert!(!svc.sync_subscription(1).await);
    }
}
