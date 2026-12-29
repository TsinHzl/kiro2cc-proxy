// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Admin 业务服务层：凭据增删改查、余额查询与缓存、模型列表聚合、负载均衡模式与单账号 RPM 设置，桥接 handlers 与 token_manager/provider。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use chrono::Utc;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::kiro::model::credentials::{
    KiroCredentials, canonicalize_auth_method_value, prepare_external_idp_import,
};
use crate::kiro::model::usage_limits::UsageLimitsResponse;
use crate::kiro::token_manager::{MultiTokenManager, UsageLimitsUnsupportedError};
use crate::model::throttle_log::ThrottleLogStore;

use super::error::AdminServiceError;
use super::types::{
    AddCredentialRequest, AddCredentialResponse, AdminModelItem, AdminModelsResponse,
    BalanceDetail, BalanceResponse, BonusBalance, CredentialStatusItem, CredentialsStatusResponse,
    FreeTrialBalance, LoadBalancingModeResponse, ResourceDetailBalance,
    SetLoadBalancingModeRequest, UpdateCredentialRequest,
};

/// 余额缓存过期时间（秒），5 分钟
const BALANCE_CACHE_TTL_SECS: i64 = 300;

/// 「测试连接」探针的提示词：要求极短输出，降低探针 credits 成本
const TEST_CONNECTION_PROMPT: &str = "Reply with exactly one word: pong";
/// 「测试连接」探针的 max_tokens：只需证明模型能正常推理并返回
const TEST_CONNECTION_MAX_TOKENS: i32 = 64;

/// 缓存的余额条目（含时间戳）
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedBalance {
    /// 缓存时间（Unix 秒）
    cached_at: f64,
    /// 缓存的余额数据
    data: BalanceResponse,
}

struct BalanceCache {
    entries: HashMap<u64, CachedBalance>,
    // 删除账号也保留其版本，在途查询可能仍持有旧版本。
    epochs: HashMap<u64, u64>,
}

impl BalanceCache {
    fn epoch(&self, id: u64) -> u64 {
        self.epochs.get(&id).copied().unwrap_or_default()
    }

    fn invalidate(&mut self, id: u64) {
        *self.epochs.entry(id).or_default() += 1;
        self.entries.remove(&id);
    }
}

/// 将上游 `ListAvailableModels` 返回的单条模型映射为 `AdminModelItem`（成功路径）
///
/// 纯函数，不涉及网络调用，可直接用 fake `AvailableModelInfo` 单测。
/// 复用 `handlers::available_model_to_model` 完成 `Model` 映射，附加 Admin 专属的费率倍率。
fn live_model_to_admin_item(
    info: &crate::kiro::model::available_models::AvailableModelInfo,
    release: &super::model_release::ModelReleaseTracker,
) -> super::types::AdminModelItem {
    super::types::AdminModelItem {
        model: crate::anthropic::handlers::available_model_to_model(info),
        rate_multiplier: info.rate_multiplier,
        released_at: release.release_date(&info.model_id),
        description: info.description.clone(),
        input_types: info.supported_input_types.clone(),
        pricing: super::model_pricing::model_pricing(&info.model_id),
    }
}

/// 将本地静态模型条目映射为 `AdminModelItem`（上游调用失败时的回退路径）
///
/// 纯函数，不涉及网络调用，可直接用 fake `Model` 单测。
fn fallback_model_to_admin_item(
    model: crate::anthropic::types::Model,
    release: &super::model_release::ModelReleaseTracker,
) -> super::types::AdminModelItem {
    let pricing = super::model_pricing::model_pricing(&model.id);
    super::types::AdminModelItem {
        released_at: release.release_date(&model.id),
        model,
        rate_multiplier: None,
        description: None,
        // 静态表不声明模态：不做猜测，交由前端展示「未返回」
        input_types: Vec::new(),
        pricing,
    }
}

/// 按模型家族（`owned_by`，即"提供方"）对模型列表做稳定分组
///
/// 家族内部相对顺序、以及各家族首次出现的先后顺序均保持不变，
/// 仅消除不同家族条目相互穿插的情况（如 anthropic 模型中间夹杂 openai 模型）。
fn group_models_by_family(
    items: Vec<super::types::AdminModelItem>,
) -> Vec<super::types::AdminModelItem> {
    let mut family_order: Vec<String> = Vec::new();
    for item in &items {
        if !family_order.contains(&item.model.owned_by) {
            family_order.push(item.model.owned_by.clone());
        }
    }
    let mut items = items;
    items.sort_by_key(|item| {
        family_order
            .iter()
            .position(|f| f == &item.model.owned_by)
            .unwrap_or(usize::MAX)
    });
    items
}

/// Admin 服务
///
/// 封装所有 Admin API 的业务逻辑
pub struct AdminService {
    token_manager: Arc<MultiTokenManager>,
    balance_cache: Arc<Mutex<BalanceCache>>,
    balance_save_lock: Arc<Mutex<()>>,
    cache_path: Option<PathBuf>,
    throttle_log_store: Option<Arc<ThrottleLogStore>>,
    /// 模型首次出现日期自检（驱动模型页 NEW 徽章）
    model_release: super::model_release::ModelReleaseTracker,
    /// 账号支持的模型数缓存（id → (缓存时刻 UTC 秒, 数量)），只缓存数量不缓存列表
    model_count_cache: Mutex<HashMap<u64, (f64, u32)>>,
    /// 「测试连接」探针使用的 provider（与 `/v1` 链路共享同一实例，None = 未接线）
    provider: Option<Arc<crate::kiro::provider::KiroProvider>>,
}

/// 模型数缓存有效期：30 分钟（`ListAvailableModels` 是上游实时调用，不宜过频）
const MODEL_COUNT_TTL_SECS: f64 = 30.0 * 60.0;

/// 归一化添加账号请求：统一认证方式别名，并对 external_idp 做导入校验。
///
/// Enterprise External IdP 是公共客户端，KAM 导出可能只带 `clientId` +
/// `tokenEndpoint` 而没有 `clientSecret`，因此不能只按显式 `authMethod` 分流。
fn normalize_add_request(
    mut req: AddCredentialRequest,
) -> Result<AddCredentialRequest, AdminServiceError> {
    let auth_method = canonicalize_auth_method_value(req.auth_method.trim()).to_ascii_lowercase();
    let has_token_endpoint = req
        .token_endpoint
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    let has_issuer_url = req
        .issuer_url
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    let has_client_secret = req
        .client_secret
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty());
    // 只在未显式声明其他认证方式（反序列化缺省为 social）时，才按公共客户端
    // 字段推断 external_idp；显式 idc 不会被 tokenEndpoint 覆盖。
    let is_external_idp = auth_method == "external_idp"
        || (auth_method == "social"
            && (has_token_endpoint || has_issuer_url)
            && !has_client_secret);
    if is_external_idp {
        let import = prepare_external_idp_import(
            req.client_id.as_deref(),
            req.token_endpoint.as_deref(),
            req.issuer_url.as_deref(),
            req.scopes.as_deref(),
            req.profile_arn.as_deref(),
            req.provider.as_deref(),
        )
        .map_err(|e| {
            AdminServiceError::InvalidCredential(format!("external_idp 导入校验失败: {e}"))
        })?;
        tracing::debug!(issuer = %import.issuer_url, "external_idp 导入校验通过");
        req.auth_method = "external_idp".to_string();
        req.client_id = Some(import.client_id);
        req.token_endpoint = Some(import.token_endpoint);
        req.scopes = Some(import.scopes);
        req.profile_arn = Some(import.profile_arn);
        req.provider = Some(import.provider);
        req.client_secret = None;
    } else {
        req.auth_method = auth_method;
    }
    Ok(req)
}

impl AdminService {
    pub fn new(token_manager: Arc<MultiTokenManager>) -> Self {
        let cache_path = token_manager
            .cache_dir()
            .map(|d| d.join("kiro_balance_cache.json"));

        let balance_cache = Self::load_balance_cache_from(&cache_path);
        let model_release = super::model_release::ModelReleaseTracker::load(
            token_manager
                .cache_dir()
                .map(|d| d.join(super::model_release::SEEN_FILE_NAME)),
        );

        Self {
            token_manager,
            balance_cache: Arc::new(Mutex::new(BalanceCache {
                entries: balance_cache,
                epochs: HashMap::new(),
            })),
            balance_save_lock: Arc::default(),
            cache_path,
            throttle_log_store: None,
            model_release,
            model_count_cache: Mutex::new(HashMap::new()),
            provider: None,
        }
    }

    /// 接线「测试连接」探针使用的 provider
    ///
    /// 必须与 `/v1` 链路是同一个实例：探针要复用其并发信号量与端点级 429 桶状态。
    pub fn with_provider(mut self, provider: Arc<crate::kiro::provider::KiroProvider>) -> Self {
        self.provider = Some(provider);
        self
    }

    /// 读取最近一次成功拉取的模型数（不判过期：TTL 到期后仍展示旧值，待下次模型数刷新覆盖）
    ///
    /// 若判过期，账号列表会在 TTL 到期后的每次重拉里把 `model_count` 置空，
    /// 前端徽标整列消失且无法自行恢复。是否值得刷新由 `model_count_is_fresh` 判断。
    #[cfg(test)]
    fn cached_model_count(&self, id: u64) -> Option<u32> {
        self.model_count_cache
            .lock()
            .get(&id)
            .map(|(_, count)| *count)
    }

    /// 模型数缓存是否仍在有效期内（期内无需刷新上游）
    fn model_count_is_fresh(&self, id: u64) -> bool {
        let now = Utc::now().timestamp() as f64;
        self.model_count_cache
            .lock()
            .get(&id)
            .is_some_and(|(cached_at, _)| now - cached_at < MODEL_COUNT_TTL_SECS)
    }

    /// 刷新单个账号的模型数并写缓存；上游失败返回 None（不覆盖旧缓存以外的东西）
    async fn refresh_model_count(&self, id: u64) -> Option<u32> {
        match self.token_manager.list_available_models_for(id).await {
            Ok(resp) => {
                // auto 是本代理的智能路由伪模型（owned_by=kiro），非上游真实模型，不计入数量
                let count = resp.models.iter().filter(|m| m.model_id != "auto").count() as u32;
                self.model_count_cache
                    .lock()
                    .insert(id, (Utc::now().timestamp() as f64, count));
                Some(count)
            }
            Err(e) => {
                tracing::debug!("账号 #{} 模型数刷新失败: {}", id, e);
                None
            }
        }
    }

    /// 批量刷新模型数（仅刷新缓存缺失或已过期、且未禁用的账号）
    ///
    /// 跳过禁用账号：其 refreshToken 往往已失效，若仍参与刷新会每次页面加载都白打上游
    /// 且失败不写缓存，永远无法收敛。口径与 `model_support::model_support_probe_targets`
    /// 的 `Unhealthy | Disabled` 过滤一致。
    pub(crate) async fn refresh_stale_model_counts(&self) -> (usize, usize) {
        let ids: Vec<u64> = self
            .token_manager
            .credential_ids()
            .into_iter()
            .filter(|id| !self.model_count_is_fresh(*id))
            .collect();

        // 并发刷新：每个账号一轮 token 刷新 + 最长 15s 的 ListAvailableModels，
        // 串行会让 N 个账号的耗时变成求和；与 model_support::probe_stale_models 同口径。
        let results = futures::future::join_all(
            ids.into_iter()
                .map(|id| async move { self.refresh_model_count(id).await.is_some() }),
        )
        .await;
        let updated = results.iter().filter(|ok| **ok).count();
        (updated, results.len() - updated)
    }

    /// 导出账号为 KAM JSON 字符串（格式化，含敏感凭据，调用方须已完成 Admin 鉴权）
    ///
    /// `ids` 为 `None` 时导出全部。字段覆盖「KAM 导入」当前读取的全部键。
    /// `status` 表示导出时的真实禁用态；导入流程会先禁用再验活启用，不保留该状态。
    pub fn export_credentials(&self, ids: Option<&[u64]>) -> String {
        let accounts: Vec<serde_json::Value> = self
            .token_manager
            .export_credentials(ids)
            .iter()
            .map(kam_account_json)
            .collect();
        let payload = serde_json::json!({
            "version": "1.0",
            "exportedAt": Utc::now().timestamp_millis(),
            "accounts": accounts,
            "groups": [],
            "tags": [],
        });
        // Value 序列化不会失败；格式化输出便于人工查看与 diff
        serde_json::to_string_pretty(&payload).expect("serde_json::Value 序列化不会失败")
    }

    /// 建号后异步拉取订阅等级/额度，失败仅记日志不阻断建号
    fn spawn_usage_limits_refresh(&self, credential_id: u64) {
        let tm = self.token_manager.clone();
        tokio::spawn(async move {
            if let Err(e) = tm.get_usage_limits_for(credential_id).await {
                if e.downcast_ref::<UsageLimitsUnsupportedError>().is_some() {
                    tracing::debug!(
                        "账号 #{} 不支持 getUsageLimits 查询（BuilderId 个人账号），跳过订阅等级获取",
                        credential_id
                    );
                } else {
                    tracing::warn!("建号后获取订阅等级失败（不影响账号添加）: {}", e);
                }
            }
        });
    }

    /// 取 token_manager 引用（OAuth 登录需要复用其 HTTP client 与凭据入库能力）
    pub(crate) fn token_manager(&self) -> &Arc<MultiTokenManager> {
        &self.token_manager
    }

    /// 注入 throttle log store，使 AdminService 能访问最近 7 天限流计数。
    pub fn with_throttle_log_store(mut self, store: Arc<ThrottleLogStore>) -> Self {
        self.throttle_log_store = Some(store);
        self
    }

    /// 获取所有账号状态
    pub fn get_all_credentials(&self) -> CredentialsStatusResponse {
        let snapshot = self.token_manager.snapshot();
        let since = Utc::now() - chrono::Duration::days(7);
        // 单次扫描聚合全部账号近 7 天限流计数（O(E) 替代原先每账号一次 O(M*E)）
        let throttle_counts = self
            .throttle_log_store
            .as_ref()
            .map(|s| s.counts_within_all(since));
        let model_counts = self.model_count_cache.lock();

        let mut credentials: Vec<CredentialStatusItem> = snapshot
            .entries
            .into_iter()
            .map(|entry| {
                let throttle_count = throttle_counts
                    .as_ref()
                    .and_then(|m| m.get(&entry.id).copied())
                    .unwrap_or(0) as u64;
                let model_count = model_counts.get(&entry.id).map(|(_, count)| *count);
                CredentialStatusItem {
                    id: entry.id,
                    priority: entry.priority,
                    disabled: entry.disabled,
                    failure_count: entry.failure_count,
                    is_current: entry.id == snapshot.current_id,
                    expires_at: entry.expires_at,
                    auth_method: entry.auth_method,
                    has_profile_arn: entry.has_profile_arn,
                    client_id: entry.client_id,
                    profile_arn: entry.profile_arn,
                    machine_id: entry.machine_id,
                    refresh_token_hash: entry.refresh_token_hash,
                    email: entry.email,
                    nickname: entry.nickname,
                    provider: entry.provider,
                    auth_region: entry.auth_region,
                    api_region: entry.api_region,
                    success_count: entry.success_count,
                    last_used_at: entry.last_used_at,
                    has_proxy: entry.has_proxy,
                    proxy_url: entry.proxy_url,
                    thinking_adaptive: entry.thinking_adaptive,
                    max_rpm: entry.max_rpm,
                    reserve_percent: entry.reserve_percent,
                    reserve_credits: entry.reserve_credits,
                    health_status: entry.health_status,
                    throttle_count,
                    disabled_reason: entry.disabled_reason,
                    created_at: entry.created_at,
                    model_count,
                }
            })
            .collect();
        drop(model_counts);

        // 按优先级排序（数字越小优先级越高）
        credentials.sort_by_key(|c| c.priority);

        CredentialsStatusResponse {
            total: snapshot.total,
            available: snapshot.available,
            current_id: snapshot.current_id,
            credentials,
        }
    }

    /// 设置账号禁用状态
    pub async fn set_disabled(
        &self,
        id: u64,
        disabled: bool,
        only_if_changed: bool,
    ) -> Result<bool, AdminServiceError> {
        // 先获取当前账号 ID，用于判断是否需要切换（零拷贝）
        let current_id = self.token_manager.current_id();

        let changed = self
            .token_manager
            .set_disabled(id, disabled, only_if_changed)
            .await
            .map_err(|e| {
                if disabled {
                    self.classify_error(e, id)
                } else {
                    self.classify_enable_error(e, id)
                }
            })?;

        // 只有禁用的是当前账号时才尝试切换到下一个
        if changed && disabled && id == current_id {
            let _ = self.token_manager.switch_to_next();
        }
        Ok(changed)
    }

    /// 设置账号优先级
    pub fn set_priority(&self, id: u64, priority: u32) -> Result<(), AdminServiceError> {
        self.token_manager
            .set_priority(id, priority)
            .map_err(|e| self.classify_error(e, id))
    }

    /// 重置失败计数并重新启用
    pub async fn reset_and_enable(&self, id: u64) -> Result<(), AdminServiceError> {
        self.token_manager
            .reset_and_enable(id)
            .await
            .map_err(|e| self.classify_enable_error(e, id))
    }

    /// 获取账号余额（带缓存）
    pub async fn get_balance(&self, id: u64) -> Result<BalanceResponse, AdminServiceError> {
        self.get_balance_with(id, self.fetch_balance(id)).await
    }

    /// 构建「测试连接」探针请求体
    ///
    /// 用最小单条 user 消息走与真实请求相同的 converter，保证模型映射、
    /// `additionalModelRequestFields` 与 `history[0]` 形态都和线上链路一致。
    /// 返回 `(Kiro 侧模型 ID, 请求体 JSON)`。
    pub fn build_test_connection_body(
        &self,
        model: &str,
    ) -> Result<(String, String), AdminServiceError> {
        let payload = crate::anthropic::types::MessagesRequest {
            model: model.to_string(),
            max_tokens: TEST_CONNECTION_MAX_TOKENS,
            messages: vec![crate::anthropic::types::Message {
                role: "user".to_string(),
                content: serde_json::Value::String(TEST_CONNECTION_PROMPT.to_string()),
            }],
            stream: true,
            system: None,
            tools: None,
            thinking: None,
            output_config: None,
            metadata: None,
        };
        let converted = crate::anthropic::converter::convert_request(&payload)
            .map_err(|e| AdminServiceError::InvalidCredential(format!("模型映射失败: {e}")))?;
        let kiro_model = converted
            .conversation_state
            .current_message
            .user_input_message
            .model_id
            .clone();
        let request = crate::kiro::model::requests::kiro::KiroRequest {
            conversation_state: converted.conversation_state,
            profile_arn: None,
            additional_model_request_fields: converted.additional_model_request_fields,
        };
        let body = serde_json::to_string(&request)
            .map_err(|e| AdminServiceError::InternalError(e.to_string()))?;
        Ok((kiro_model, body))
    }

    /// 启动单账号连通性探针（只发往指定账号，不写用量、不改账号状态）
    pub fn probe_connection(
        &self,
        id: u64,
        request_body: String,
    ) -> Result<crate::kiro::provider::TestConnectionProbe, AdminServiceError> {
        let provider = self.provider.as_ref().ok_or_else(|| {
            AdminServiceError::InternalError("KiroProvider 未配置，无法测试连接".to_string())
        })?;
        Ok(provider.probe_account(id, request_body))
    }

    async fn get_balance_with(
        &self,
        id: u64,
        fetch: impl Future<Output = Result<BalanceResponse, AdminServiceError>>,
    ) -> Result<BalanceResponse, AdminServiceError> {
        let epoch = {
            let cache = self.balance_cache.lock();
            if let Some(cached) = cache.entries.get(&id) {
                let now = Utc::now().timestamp() as f64;
                if (now - cached.cached_at) < BALANCE_CACHE_TTL_SECS as f64 {
                    tracing::debug!("账号 #{} 余额命中缓存", id);
                    return Ok(cached.data.clone());
                }
            }
            cache.epoch(id)
        };

        let balance = fetch.await?;
        {
            let mut cache = self.balance_cache.lock();
            if cache.epoch(id) != epoch {
                return Ok(balance);
            }
            cache.entries.insert(
                id,
                CachedBalance {
                    cached_at: Utc::now().timestamp() as f64,
                    data: balance.clone(),
                },
            );
        }
        self.save_balance_cache().await;

        Ok(balance)
    }

    /// 从上游获取余额（无缓存）
    async fn fetch_balance(&self, id: u64) -> Result<BalanceResponse, AdminServiceError> {
        let usage = match self.token_manager.get_usage_limits_for(id).await {
            Ok(u) => u,
            Err(e) if e.downcast_ref::<UsageLimitsUnsupportedError>().is_some() => {
                // BuilderId 个人账号不支持 getUsageLimits，返回空 balance 而非报错
                return Ok(BalanceResponse {
                    id,
                    subscription_title: None,
                    current_usage: 0.0,
                    usage_limit: 0.0,
                    remaining: 0.0,
                    usage_percentage: 0.0,
                    next_reset_at: None,
                    detail: BalanceDetail::default(),
                });
            }
            Err(e) => return Err(self.classify_balance_error(e, id)),
        };

        let current_usage = usage.current_usage();
        let usage_limit = usage.usage_limit();
        let remaining = (usage_limit - current_usage).max(0.0);
        let usage_percentage = if usage_limit > 0.0 {
            current_usage / usage_limit * 100.0
        } else {
            0.0
        };

        // 额度分解与账号详情（对齐 KAM parseUsageResponse：分解仅透传，汇总口径不变）
        let detail = build_balance_detail(&usage);

        Ok(BalanceResponse {
            id,
            subscription_title: usage.subscription_title().map(|s| s.to_string()),
            current_usage,
            usage_limit,
            remaining,
            usage_percentage,
            next_reset_at: usage.resolved_next_date_reset(),
            detail,
        })
    }

    /// 获取当前支持模型列表（直接来源于上游 ListAvailableModels 实时响应）
    ///
    /// 每次实时调用，不做缓存；上游调用失败（无可用账号、网络错误、非 2xx、
    /// 反序列化失败）时记录日志并回退到本地静态模型表（`rate_multiplier` 全为 `None`）。
    pub async fn list_admin_models(&self) -> Vec<super::types::AdminModelItem> {
        let items = match self.token_manager.list_available_models().await {
            Ok(resp) => {
                // 仅在上游实时响应成功时登记：首次建立基线，之后新出现的模型记当天日期
                let ids: Vec<&str> = resp.models.iter().map(|m| m.model_id.as_str()).collect();
                self.model_release.observe(&ids);
                resp.models
                    .iter()
                    .map(|m| live_model_to_admin_item(m, &self.model_release))
                    .collect()
            }
            Err(e) => {
                tracing::warn!("获取实时支持模型列表失败，回退到本地静态模型表: {}", e);
                crate::anthropic::handlers::build_model_list()
                    .into_iter()
                    .map(|m| fallback_model_to_admin_item(m, &self.model_release))
                    .collect()
            }
        };
        group_models_by_family(items)
    }

    /// 获取指定账号支持的模型列表（实时查询，不回退静态表）
    ///
    /// 与 list_admin_models（取任意可用账号 + 失败回退静态表）不同，此方法按 id 指定账号，
    /// 上游调用失败时直接报错，由前端弹窗展示错误（语义更准确：展示该账号当前真实支持的模型）。
    pub async fn list_admin_models_for(
        &self,
        id: u64,
    ) -> Result<AdminModelsResponse, AdminServiceError> {
        let resp = self
            .token_manager
            .list_available_models_for(id)
            .await
            .map_err(|e| self.classify_balance_error(e, id))?;
        // 单账号视图只查询、不登记：账号间模型集合可能不同，不应据此判定「新增」
        let items: Vec<AdminModelItem> = resp
            .models
            .iter()
            .map(|m| live_model_to_admin_item(m, &self.model_release))
            .collect();
        Ok(AdminModelsResponse {
            object: "list".to_string(),
            data: group_models_by_family(items),
        })
    }

    /// 添加新账号
    pub async fn add_credential(
        &self,
        req: AddCredentialRequest,
    ) -> Result<AddCredentialResponse, AdminServiceError> {
        let req = normalize_add_request(req)?;

        // 构建账号对象
        let email = req.email.clone();
        let initially_disabled = req.disabled;
        Self::validate_reserve_fields(req.reserve_percent, req.reserve_credits)?;

        let new_cred = KiroCredentials {
            id: None,
            access_token: None,
            sso_access_token: None,
            refresh_token: Some(req.refresh_token),
            profile_arn: req.profile_arn.filter(|s| !s.is_empty()),
            expires_at: None,
            auth_method: Some(req.auth_method),
            client_id: req.client_id,
            client_secret: req.client_secret,
            provider: req.provider,
            token_endpoint: req.token_endpoint,
            scopes: req.scopes,
            priority: req.priority,
            region: req.region,
            auth_region: req.auth_region,
            api_region: req.api_region,
            machine_id: req.machine_id,
            email: req.email,
            nickname: req.nickname,
            subscription_title: None, // 将在首次获取使用额度时自动更新
            proxy_url: req.proxy_url,
            proxy_username: req.proxy_username,
            proxy_password: req.proxy_password,
            disabled: initially_disabled,
            endpoint: None,
            thinking_adaptive: true, // 新添加的账号默认注入 thinking 字段（默认开启）
            max_rpm: 0,
            reserve_percent: req.reserve_percent,
            reserve_credits: req.reserve_credits,
            created_at: None, // 由 token_manager::add_credential 统一写入添加时间
        };

        // 调用 token_manager 添加账号
        let credential_id = self
            .token_manager
            .add_credential(new_cred)
            .await
            .map_err(|e| self.classify_add_error(e))?;

        // 导入流程会自行验活禁用账号，避免重复请求额度接口
        if !initially_disabled {
            self.spawn_usage_limits_refresh(credential_id);
        }

        Ok(AddCredentialResponse {
            success: true,
            // social/idc 账号缺 profileArn 已由 add_credential 自动补全并持久化；
            // external_idp（企业 IdC）真实 ARN 因租户而异，无法代填，缺失时由数据面
            // 400 → ProfileArnMissing 首即禁用兜底，无需在此重复提示
            message: format!("账号添加成功，ID: {}", credential_id),
            credential_id,
            email,
        })
    }

    /// 添加 OAuth 已持有完整 token 的账号（Social 登录 / 设备码登录）。
    ///
    /// 与 [`Self::add_credential`] 的差别仅是跳过刷新验证，其余（去重、ID 分配、
    /// profileArn 补全、持久化、建号后额度拉取）完全一致。
    pub(crate) async fn add_credential_with_tokens(
        &self,
        cred: KiroCredentials,
    ) -> Result<AddCredentialResponse, AdminServiceError> {
        let mut cred = cred;
        // OAuth 兑换响应不含 email；建号前向上游探测一次，供身份去重使用。
        // 探测失败不阻断建号（BuilderId 等不支持 getUsageLimits 的账号会返回 None）。
        if cred
            .email
            .as_deref()
            .map(str::trim)
            .is_none_or(str::is_empty)
            && let Some(email) = self.token_manager.probe_identity_email(&cred).await
        {
            cred.email = Some(email);
        }
        let email = cred.email.clone();
        let initially_disabled = cred.disabled;

        let credential_id = self
            .token_manager
            .add_credential_with_tokens(cred)
            .await
            .map_err(|e| self.classify_add_error(e))?;

        if !initially_disabled {
            self.spawn_usage_limits_refresh(credential_id);
        }

        Ok(AddCredentialResponse {
            success: true,
            message: format!("账号添加成功，ID: {}", credential_id),
            credential_id,
            email,
        })
    }

    /// 删除账号
    pub async fn delete_credential(&self, id: u64) -> Result<(), AdminServiceError> {
        self.token_manager
            .delete_credential(id)
            .await
            .map_err(|e| self.classify_delete_error(e, id))?;

        // 清理已删除账号的余额缓存与模型数缓存
        self.balance_cache.lock().invalidate(id);
        self.model_count_cache.lock().remove(&id);
        self.save_balance_cache().await;

        Ok(())
    }

    /// 校验账号级保留额度字段（新增与编辑共用，越界值一律返回 400）
    fn validate_reserve_fields(
        reserve_percent: Option<f64>,
        reserve_credits: Option<f64>,
    ) -> Result<(), AdminServiceError> {
        if let Some(p) = reserve_percent
            && (!p.is_finite() || p <= 0.0 || p >= 100.0)
        {
            return Err(AdminServiceError::InvalidCredential(
                "按比例保留值必须大于 0 且小于 100".to_string(),
            ));
        }
        if let Some(c) = reserve_credits
            && (!c.is_finite() || c <= 0.0)
        {
            return Err(AdminServiceError::InvalidCredential(
                "按 credits 保留值必须大于 0".to_string(),
            ));
        }
        Ok(())
    }

    /// 更新账号配置
    pub async fn update_credential(
        &self,
        id: u64,
        req: UpdateCredentialRequest,
    ) -> Result<(), AdminServiceError> {
        Self::validate_reserve_fields(
            req.reserve_percent.flatten(),
            req.reserve_credits.flatten(),
        )?;

        self.token_manager
            .update_credential(id, req)
            .await
            .map_err(|e| self.classify_update_error(e, id))?;

        // 清理该账号的余额缓存（配置变更后需要重新获取）
        self.balance_cache.lock().invalidate(id);
        self.save_balance_cache().await;

        Ok(())
    }

    /// 构建账号 ID -> 显示标签（nickname 优先，其次 email，都没有则用 #id）的映射
    pub fn credential_labels(&self) -> std::collections::HashMap<u64, String> {
        self.token_manager.credential_labels()
    }

    /// 构建账号 ID -> 邮箱的映射（仅含已有非空邮箱的账号）
    pub fn credential_emails(&self) -> std::collections::HashMap<u64, String> {
        self.token_manager.credential_emails()
    }

    /// 获取负载均衡模式
    pub fn get_load_balancing_mode(&self) -> LoadBalancingModeResponse {
        LoadBalancingModeResponse {
            mode: self.token_manager.get_load_balancing_mode(),
        }
    }

    /// 设置负载均衡模式
    pub fn set_load_balancing_mode(
        &self,
        req: SetLoadBalancingModeRequest,
    ) -> Result<LoadBalancingModeResponse, AdminServiceError> {
        // 验证模式值
        if req.mode != "priority" && req.mode != "balanced" {
            return Err(AdminServiceError::InvalidCredential(
                "mode 必须是 'priority' 或 'balanced'".to_string(),
            ));
        }

        self.token_manager
            .set_load_balancing_mode(req.mode.clone())
            .map_err(|e| AdminServiceError::InternalError(e.to_string()))?;

        Ok(LoadBalancingModeResponse { mode: req.mode })
    }

    /// 获取全局 kiro-cli 请求形态开关的当前值
    pub fn cli_protocol(&self) -> bool {
        self.token_manager.cli_protocol()
    }

    /// 热切换全局 kiro-cli 请求形态开关，仅影响运行时，持久化由 handler 负责
    pub fn set_cli_protocol(&self, value: bool) {
        self.token_manager.set_cli_protocol(value);
    }

    // ============ 余额缓存持久化 ============

    fn load_balance_cache_from(cache_path: &Option<PathBuf>) -> HashMap<u64, CachedBalance> {
        let path = match cache_path {
            Some(p) => p,
            None => return HashMap::new(),
        };

        let content = match std::fs::read_to_string(path) {
            Ok(c) => c,
            Err(_) => return HashMap::new(),
        };

        // 文件中使用字符串 key 以兼容 JSON 格式
        let map: HashMap<String, CachedBalance> = match serde_json::from_str(&content) {
            Ok(m) => m,
            Err(e) => {
                tracing::warn!("解析余额缓存失败，将忽略: {}", e);
                return HashMap::new();
            }
        };

        let now = Utc::now().timestamp() as f64;
        map.into_iter()
            .filter_map(|(k, v)| {
                let id = k.parse::<u64>().ok()?;
                // 丢弃超过 TTL 的条目
                if (now - v.cached_at) < BALANCE_CACHE_TTL_SECS as f64 {
                    Some((id, v))
                } else {
                    None
                }
            })
            .collect()
    }

    async fn save_balance_cache(&self) {
        self.save_balance_cache_with(crate::common::fs::atomic_write)
            .await;
    }

    async fn save_balance_cache_with(
        &self,
        write: impl FnOnce(&std::path::Path, &[u8]) -> std::io::Result<()> + Send + 'static,
    ) {
        let Some(path) = self.cache_path.clone() else {
            return;
        };
        let cache = Arc::clone(&self.balance_cache);
        let save_lock = Arc::clone(&self.balance_save_lock);
        let saved = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            let _guard = save_lock.lock();
            let json = serde_json::to_vec_pretty(&cache.lock().entries)?;
            write(&path, &json)?;
            Ok(())
        })
        .await;
        match saved {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!("保存余额缓存失败: {}", error),
            Err(error) => tracing::warn!("保存余额缓存任务失败: {}", error),
        }
    }

    // ============ 错误分类 ============

    /// 分类不涉及上游请求的简单操作错误
    fn classify_error(&self, e: anyhow::Error, id: u64) -> AdminServiceError {
        let msg = e.to_string();
        if msg.contains("不存在") {
            AdminServiceError::NotFound { id }
        } else {
            AdminServiceError::InternalError(msg)
        }
    }

    /// 分类启用账号前的订阅/额度校验错误
    fn classify_enable_error(&self, e: anyhow::Error, id: u64) -> AdminServiceError {
        let details = format!("{e:#}");
        if e.downcast_ref::<UsageLimitsUnsupportedError>().is_some()
            || details.contains("订阅等级为空")
        {
            return AdminServiceError::InvalidCredential(format!(
                "无法确认账号 #{} 的订阅等级，账号未启用",
                id
            ));
        }
        self.classify_balance_error(e, id)
    }

    /// 分类余额查询错误（可能涉及上游 API 调用）
    fn classify_balance_error(&self, e: anyhow::Error, id: u64) -> AdminServiceError {
        let details = format!("{e:#}");

        // 1. 账号不存在
        if details.contains("不存在") {
            return AdminServiceError::NotFound { id };
        }

        // 2. 上游服务错误特征：HTTP 响应错误或网络错误
        let is_upstream_error =
            // HTTP 响应错误（来自 refresh_*_token 的错误消息）
            details.contains("凭证已过期或无效") ||
            details.contains("权限不足") ||
            details.contains("已被限流") ||
            details.contains("服务器错误") ||
            details.contains("Token 刷新失败") ||
            details.contains("暂时不可用") ||
            // 网络错误（reqwest 错误）
            details.contains("error trying to connect") ||
            details.contains("connection") ||
            details.contains("timeout") ||
            details.contains("timed out");

        if is_upstream_error {
            AdminServiceError::UpstreamError(format!("账号 #{} 的上游服务暂时不可用", id))
        } else {
            // 3. 默认归类为内部错误（本地验证失败、配置错误等）
            // 包括：缺少 refreshToken、refreshToken 已被截断、无法生成 machineId 等
            AdminServiceError::InternalError(format!("账号 #{} 操作失败", id))
        }
    }

    /// 分类添加账号错误
    fn classify_add_error(&self, e: anyhow::Error) -> AdminServiceError {
        let msg = e.to_string();

        // 账号验证失败（refreshToken 无效、格式错误等）
        let is_invalid_credential = msg.contains("缺少 refreshToken")
            || msg.contains("refreshToken 为空")
            || msg.contains("refreshToken 已被截断")
            || msg.contains("账号已存在")
            || msg.contains("refreshToken 重复")
            || msg.contains("凭证已过期或无效")
            || msg.contains("权限不足")
            || msg.contains("已被限流");

        if is_invalid_credential {
            AdminServiceError::InvalidCredential(msg)
        } else if msg.contains("error trying to connect")
            || msg.contains("connection")
            || msg.contains("timeout")
        {
            AdminServiceError::UpstreamError(msg)
        } else {
            AdminServiceError::InternalError(msg)
        }
    }

    /// 分类删除账号错误
    fn classify_delete_error(&self, e: anyhow::Error, id: u64) -> AdminServiceError {
        let msg = e.to_string();
        if msg.contains("不存在") {
            AdminServiceError::NotFound { id }
        } else {
            AdminServiceError::InternalError(msg)
        }
    }

    /// 转发 sticky cache 命中/未命中计数
    pub fn sticky_metrics(&self) -> (u64, u64) {
        self.token_manager.sticky_metrics()
    }

    /// 分类更新账号错误
    fn classify_update_error(&self, e: anyhow::Error, id: u64) -> AdminServiceError {
        let msg = e.to_string();
        if msg.contains("不存在") {
            AdminServiceError::NotFound { id }
        } else if msg.contains("凭证已过期或无效")
            || msg.contains("权限不足")
            || msg.contains("已被限流")
            || msg.contains("error trying to connect")
            || msg.contains("timeout")
        {
            AdminServiceError::UpstreamError(msg)
        } else {
            AdminServiceError::InvalidCredential(msg)
        }
    }
}

/// 组装余额分解详情（对齐 KAM `parseUsageResponse`：分解仅透传，汇总口径不变）
///
/// 纯函数：freeTrial/bonus 仅 ACTIVE 透传；`upgrade_capability` 映射为 bool；
/// `type` 键（alias subscriptionType）透传为 `subscription_type`。
fn build_balance_detail(usage: &UsageLimitsResponse) -> BalanceDetail {
    let detail = usage.usage_breakdown_list.first();
    let base_usage = detail.map(|b| b.resolved_current_usage());
    let base_limit = detail.map(|b| b.resolved_usage_limit());
    let free_trial = detail
        .and_then(|b| b.free_trial_info.as_ref())
        .filter(|t| t.is_active())
        .map(|t| FreeTrialBalance {
            current_usage: t.resolved_current_usage(),
            usage_limit: t.resolved_usage_limit(),
            expires_at: t.free_trial_expiry,
        });
    let bonuses = detail.map(|b| {
        b.bonuses
            .iter()
            .filter(|bonus| bonus.is_active())
            .map(|bonus| BonusBalance {
                code: bonus.bonus_code.clone().unwrap_or_default(),
                name: bonus.display_name.clone().unwrap_or_default(),
                current_usage: bonus.current_usage,
                usage_limit: bonus.usage_limit,
                expires_at: bonus.expires_at,
                // filter(is_active) 之后 status 必为 Some("ACTIVE")
                status: "ACTIVE".to_string(),
            })
            .collect::<Vec<_>>()
    });
    let resource_detail = detail.map(|b| ResourceDetailBalance {
        resource_type: b.resource_type.clone(),
        unit: b.unit.clone(),
        currency: b.currency.clone(),
        overage_rate: b.overage_rate,
    });
    let subscription_type = usage
        .subscription_info
        .as_ref()
        .and_then(|info| info.subscription_type.clone());
    let upgrade_capable = usage
        .subscription_info
        .as_ref()
        .and_then(|info| info.upgrade_capability.as_deref())
        .map(|c| c == "UPGRADE_CAPABLE");
    let user_id = usage.user_info.as_ref().and_then(|u| u.user_id.clone());

    BalanceDetail {
        base_usage,
        base_limit,
        free_trial,
        bonuses,
        resource_detail,
        subscription_type,
        upgrade_capable,
        user_id,
    }
}

/// 写入非空字符串字段；空串 / 纯空白视为无值（与 KAM 导出的 compact 口径一致）
fn insert_non_empty(
    map: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: Option<&str>,
) {
    if let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) {
        map.insert(key.to_string(), v.into());
    }
}

/// RFC3339 时间串 → 毫秒时间戳；空值或非法值返回 None
fn rfc3339_to_millis(value: Option<&str>) -> Option<i64> {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
        .map(|dt| dt.timestamp_millis())
}

/// KAM 顶层 idp：provider 优先；否则按 authMethod 推导（idc → BuilderId；social 无来源时省略）
fn kam_idp(cred: &KiroCredentials) -> Option<String> {
    if let Some(provider) = cred
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        return Some(provider.to_string());
    }
    let method = cred.auth_method.as_deref().unwrap_or_default();
    if method.eq_ignore_ascii_case("idc") || method.eq_ignore_ascii_case("builder-id") {
        Some("BuilderId".to_string())
    } else {
        None
    }
}

/// 由账号 ID 生成确定性的 UUID 形状字符串（KAM 的 id 字段要求该形状）
///
/// 取 SHA-256 前 16 字节并按 v4 的位置写入版本/变体位。
fn kam_account_uuid(id: Option<u64>) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(format!("kiro2cc-kiro-{}", id.unwrap_or(0)));
    let digest = hasher.finalize();
    let mut bytes: [u8; 16] = digest[..16]
        .try_into()
        .expect("SHA-256 摘要为 32 字节，取前 16 字节不会失败");
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(bytes).to_string()
}

/// `KiroCredentials` → KAM `credentials` 子对象
fn kam_credentials_json(cred: &KiroCredentials) -> serde_json::Value {
    let mut credentials = serde_json::Map::new();
    insert_non_empty(
        &mut credentials,
        "refreshToken",
        cred.refresh_token.as_deref(),
    );
    insert_non_empty(
        &mut credentials,
        "accessToken",
        cred.access_token.as_deref(),
    );
    insert_non_empty(&mut credentials, "authMethod", cred.auth_method.as_deref());
    insert_non_empty(&mut credentials, "provider", cred.provider.as_deref());
    insert_non_empty(&mut credentials, "clientId", cred.client_id.as_deref());
    insert_non_empty(
        &mut credentials,
        "clientSecret",
        cred.client_secret.as_deref(),
    );
    // 导入端把 credentials.region 写回 authRegion，故优先导出 auth_region
    let auth_region = cred
        .auth_region
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .or_else(|| {
            cred.region
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
        });
    insert_non_empty(&mut credentials, "region", auth_region);
    insert_non_empty(&mut credentials, "apiRegion", cred.api_region.as_deref());
    insert_non_empty(&mut credentials, "profileArn", cred.profile_arn.as_deref());
    insert_non_empty(
        &mut credentials,
        "tokenEndpoint",
        cred.token_endpoint.as_deref(),
    );
    insert_non_empty(&mut credentials, "scopes", cred.scopes.as_deref());
    if let Some(ms) = rfc3339_to_millis(cred.expires_at.as_deref()) {
        credentials.insert("expiresAt".into(), ms.into());
    }
    credentials.into()
}

/// `KiroCredentials` → KAM 导出条目（字段覆盖「KAM 导入」读取的全部键）
fn kam_account_json(cred: &KiroCredentials) -> serde_json::Value {
    let mut account = serde_json::Map::new();
    account.insert("id".into(), kam_account_uuid(cred.id).into());
    insert_non_empty(&mut account, "email", cred.email.as_deref());
    insert_non_empty(&mut account, "nickname", cred.nickname.as_deref());
    insert_non_empty(&mut account, "idp", kam_idp(cred).as_deref());
    insert_non_empty(&mut account, "machineId", cred.machine_id.as_deref());
    insert_non_empty(&mut account, "profileArn", cred.profile_arn.as_deref());
    account.insert("credentials".into(), kam_credentials_json(cred));
    account.insert(
        "status".into(),
        if cred.disabled { "disabled" } else { "active" }.into(),
    );
    account.insert("tags".into(), Vec::<String>::new().into());
    if let Some(ms) = rfc3339_to_millis(cred.created_at.as_deref()) {
        account.insert("createdAt".into(), ms.into());
    }
    serde_json::Value::Object(account)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admin::model_release::ModelReleaseTracker;
    use crate::admin::types::AdminModelItem;
    use crate::anthropic::types::Model;
    use crate::kiro::model::available_models::{
        AvailableModelInfo, AvailableModelsResponse, TokenLimits,
    };
    use crate::kiro::token_manager::MultiTokenManager;
    use crate::model::config::Config;
    use chrono::Duration;

    #[test]
    fn test_connection_body_maps_model_and_carries_single_user_message() {
        let manager = MultiTokenManager::new(Config::default(), vec![], None, None, false).unwrap();
        let service = AdminService::new(Arc::new(manager));

        let (kiro_model, body) = service
            .build_test_connection_body("claude-sonnet-4-5-20250929")
            .expect("模型应可映射");
        assert_eq!(kiro_model, "claude-sonnet-4.5");

        let value: serde_json::Value = serde_json::from_str(&body).unwrap();
        let current = &value["conversationState"]["currentMessage"]["userInputMessage"];
        assert_eq!(current["content"], TEST_CONNECTION_PROMPT);
        assert_eq!(current["modelId"], "claude-sonnet-4.5");
        // 探针请求不携带 profileArn（由 provider 层按账号补齐）
        assert!(value.get("profileArn").is_none());
    }

    #[test]
    fn test_connection_body_rejects_unknown_model() {
        let manager = MultiTokenManager::new(Config::default(), vec![], None, None, false).unwrap();
        let service = AdminService::new(Arc::new(manager));

        // 空模型名无法映射，按 InvalidCredential 上报（HTTP 400）
        let err = service.build_test_connection_body("").unwrap_err();
        assert!(matches!(err, AdminServiceError::InvalidCredential(_)));
        assert_eq!(err.status_code(), axum::http::StatusCode::BAD_REQUEST);
    }

    const EXT_CLIENT_ID: &str = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
    const EXT_TENANT_ID: &str = "11111111-2222-4333-8444-555555555555";
    const EXT_PROFILE_ARN: &str =
        "arn:aws:codewhisperer:us-east-1:123456789012:profile/TENANTPROFILE";

    fn cached(id: u64) -> CachedBalance {
        CachedBalance {
            cached_at: Utc::now().timestamp() as f64,
            data: BalanceResponse {
                id,
                subscription_title: None,
                current_usage: 0.0,
                usage_limit: 5.0,
                remaining: 5.0,
                usage_percentage: 0.0,
                next_reset_at: None,
                detail: Default::default(),
            },
        }
    }

    #[tokio::test]
    async fn inflight_balance_does_not_repopulate_after_delete() {
        let manager = MultiTokenManager::new(
            Config::default(),
            vec![make_valid_cred("old")],
            None,
            None,
            false,
        )
        .unwrap();
        let id = manager.current_id();
        let mut service = AdminService::new(Arc::new(manager));
        let path = std::env::temp_dir().join(format!("balance-{}.json", uuid::Uuid::new_v4()));
        service.cache_path = Some(path.clone());

        let (send_balance, upstream) = tokio::sync::oneshot::channel();
        let mut query =
            std::pin::pin!(service.get_balance_with(id, async { Ok(upstream.await.unwrap()) }));
        assert!(futures::poll!(&mut query).is_pending());
        service.delete_credential(id).await.unwrap();
        send_balance.send(cached(id).data).unwrap();
        query.await.unwrap();

        assert!(!service.balance_cache.lock().entries.contains_key(&id));
        assert!(!AdminService::load_balance_cache_from(&Some(path.clone())).contains_key(&id));
        std::fs::remove_file(path).unwrap();
    }

    async fn check_concurrent_balance_save() {
        let manager = MultiTokenManager::new(Config::default(), vec![], None, None, false).unwrap();
        let path = std::env::temp_dir().join(format!("balance-{}.json", uuid::Uuid::new_v4()));
        let mut service = AdminService::new(Arc::new(manager));
        service.cache_path = Some(path.clone());
        let service = Arc::new(service);
        service.balance_cache.lock().entries.insert(1, cached(1));

        // Pause the first writer after its snapshot while the cache is changed and saved again.
        let (snapshot_ready, first_snapshot) = tokio::sync::oneshot::channel();
        let (resume, paused) = std::sync::mpsc::channel();
        let first = {
            let service = Arc::clone(&service);
            tokio::spawn(async move {
                service
                    .save_balance_cache_with(move |path, bytes| {
                        snapshot_ready.send(()).unwrap();
                        paused
                            .recv_timeout(std::time::Duration::from_secs(30))
                            .unwrap();
                        crate::common::fs::atomic_write(path, bytes)
                    })
                    .await;
            })
        };
        first_snapshot.await.unwrap();
        assert!(service.balance_save_lock.try_lock().is_none());
        {
            let mut cache = service.balance_cache.lock();
            cache.invalidate(1);
            cache.entries.insert(2, cached(2));
        }
        let mut second = std::pin::pin!(service.save_balance_cache());
        assert!(futures::poll!(&mut second).is_pending());
        resume.send(()).unwrap();
        first.await.unwrap();
        second.await;

        let reloaded = AdminService::load_balance_cache_from(&Some(path.clone()));
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded[&2].data.id, 2);
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn concurrent_balance_save_current_thread() {
        check_concurrent_balance_save().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_balance_save_multi_thread() {
        check_concurrent_balance_save().await;
    }

    fn add_req(json: serde_json::Value) -> AddCredentialRequest {
        serde_json::from_value(json).unwrap()
    }

    fn external_idp_json() -> serde_json::Value {
        serde_json::json!({
            "refreshToken": "external-refresh-token",
            "clientId": EXT_CLIENT_ID.to_uppercase(),
            "tokenEndpoint": format!("https://login.microsoftonline.com/{EXT_TENANT_ID}/oauth2/v2.0/token"),
            "issuerUrl": format!("https://login.microsoftonline.com/{EXT_TENANT_ID}/v2.0"),
            "scopes": format!("api://{EXT_CLIENT_ID}/codewhisperer:conversations offline_access"),
            "profileArn": EXT_PROFILE_ARN,
            "provider": "ExternalIdp",
        })
    }

    #[test]
    fn normalize_add_request_infers_external_idp_from_public_client_fields() {
        // 不带 authMethod、也没有 clientSecret：按 tokenEndpoint + clientId 推断
        let req = normalize_add_request(add_req(external_idp_json())).unwrap();
        assert_eq!(req.auth_method, "external_idp");
        assert_eq!(req.client_id.as_deref(), Some(EXT_CLIENT_ID));
        assert_eq!(req.profile_arn.as_deref(), Some(EXT_PROFILE_ARN));
        assert_eq!(req.provider.as_deref(), Some("AzureAD"));
        assert!(req.client_secret.is_none());
        assert!(req.scopes.as_deref().unwrap().contains("offline_access"));
    }

    #[test]
    fn normalize_add_request_rejects_external_idp_without_profile_arn() {
        let mut json = external_idp_json();
        json.as_object_mut().unwrap().remove("profileArn");
        let err = normalize_add_request(add_req(json)).unwrap_err();
        assert!(
            matches!(&err, AdminServiceError::InvalidCredential(msg) if msg.contains("profileArn")),
            "{err}"
        );
    }

    #[test]
    fn normalize_add_request_does_not_override_explicit_idc() {
        // 显式 idc + tokenEndpoint + 缺 clientSecret：不能改判成 external_idp
        let req = normalize_add_request(add_req(serde_json::json!({
            "refreshToken": "idc-refresh-token",
            "authMethod": "idc",
            "clientId": "client-id",
            "tokenEndpoint": format!("https://login.microsoftonline.com/{EXT_TENANT_ID}/oauth2/v2.0/token"),
        })))
        .unwrap();
        assert_eq!(req.auth_method, "idc");
    }

    #[test]
    fn normalize_add_request_infers_external_idp_from_issuer_url_only() {
        // 只带 issuerUrl（无 tokenEndpoint / clientSecret）：与前端 inferAuthMethod 一致，
        // 推断为 external_idp 并由 issuerUrl 推导 tokenEndpoint
        let mut json = external_idp_json();
        json.as_object_mut().unwrap().remove("tokenEndpoint");
        let req = normalize_add_request(add_req(json)).unwrap();
        assert_eq!(req.auth_method, "external_idp");
        assert!(
            req.token_endpoint
                .as_deref()
                .is_some_and(|v| v.ends_with("/oauth2/v2.0/token"))
        );
    }

    #[test]
    fn normalize_add_request_issuer_url_does_not_override_explicit_idc() {
        let req = normalize_add_request(add_req(serde_json::json!({
            "refreshToken": "idc-refresh-token",
            "authMethod": "idc",
            "clientId": "client-id",
            "issuerUrl": format!("https://login.microsoftonline.com/{EXT_TENANT_ID}/v2.0"),
        })))
        .unwrap();
        assert_eq!(req.auth_method, "idc");
    }

    #[test]
    fn normalize_add_request_treats_blank_client_secret_as_absent() {
        let mut json = external_idp_json();
        json.as_object_mut()
            .unwrap()
            .insert("clientSecret".into(), "   ".into());
        let req = normalize_add_request(add_req(json)).unwrap();
        assert_eq!(req.auth_method, "external_idp");
        assert!(req.client_secret.is_none());
    }

    #[test]
    fn normalize_add_request_keeps_social_and_idc_auth_methods() {
        let social = normalize_add_request(add_req(serde_json::json!({
            "refreshToken": "social-refresh-token",
        })))
        .unwrap();
        assert_eq!(social.auth_method, "social");

        let idc = normalize_add_request(add_req(serde_json::json!({
            "refreshToken": "idc-refresh-token",
            "authMethod": "IDC",
            "clientId": "client-id",
            "clientSecret": "client-secret",
        })))
        .unwrap();
        assert_eq!(idc.auth_method, "idc");
    }

    fn fake_info(
        model_id: &str,
        model_name: &str,
        rate: Option<f64>,
        max_in: u64,
        max_out: u64,
    ) -> AvailableModelInfo {
        AvailableModelInfo {
            model_id: model_id.to_string(),
            model_name: model_name.to_string(),
            description: None,
            rate_multiplier: rate,
            supported_input_types: Vec::new(),
            token_limits: TokenLimits {
                max_input_tokens: max_in,
                max_output_tokens: max_out,
            },
            additional_model_request_fields_schema: None,
        }
    }

    #[test]
    fn test_model_count_cache_is_stale_while_revalidate() {
        let manager = MultiTokenManager::new(Config::default(), vec![], None, None, false).unwrap();
        let service = AdminService::new(Arc::new(manager));
        let now = Utc::now().timestamp() as f64;
        {
            let mut cache = service.model_count_cache.lock();
            cache.insert(1, (now, 7)); // 新鲜
            cache.insert(2, (now - MODEL_COUNT_TTL_SECS, 7)); // 恰好过期
            cache.insert(3, (now - MODEL_COUNT_TTL_SECS + 1.0, 9)); // 差 1 秒未过期
        }

        // 过期值仍返回旧值（避免徽标消失），新鲜度单独判定
        assert_eq!(service.cached_model_count(1), Some(7));
        assert!(service.model_count_is_fresh(1));
        assert_eq!(service.cached_model_count(2), Some(7));
        assert!(!service.model_count_is_fresh(2));
        assert_eq!(service.cached_model_count(3), Some(9));
        assert!(service.model_count_is_fresh(3));
        assert_eq!(service.cached_model_count(99), None); // 未缓存
        assert!(!service.model_count_is_fresh(99));
    }

    #[test]
    fn test_kam_account_json_maps_core_fields() {
        let cred = KiroCredentials {
            id: Some(7),
            refresh_token: Some("refresh".into()),
            access_token: Some("access".into()),
            auth_method: Some("idc".into()),
            client_id: Some("client-id".into()),
            client_secret: Some("client-secret".into()),
            auth_region: Some("us-east-1".into()),
            region: Some("eu-central-1".into()),
            api_region: Some("us-west-2".into()),
            machine_id: Some("machine".into()),
            email: Some("user@example.com".into()),
            nickname: Some("nick".into()),
            profile_arn: Some("arn:aws:codewhisperer:profile/abc".into()),
            created_at: Some("2026-01-02T03:04:05Z".into()),
            expires_at: Some("2026-01-02T04:05:06Z".into()),
            disabled: true,
            ..Default::default()
        };

        let value = kam_account_json(&cred);
        assert_eq!(value["email"], "user@example.com");
        assert_eq!(value["nickname"], "nick");
        assert_eq!(value["idp"], "BuilderId");
        assert_eq!(value["machineId"], "machine");
        assert_eq!(value["status"], "disabled");
        assert_eq!(value["credentials"]["refreshToken"], "refresh");
        assert_eq!(value["credentials"]["clientSecret"], "client-secret");
        assert_eq!(value["credentials"]["region"], "us-east-1");
        assert_eq!(value["credentials"]["apiRegion"], "us-west-2");
        assert_eq!(value["credentials"]["authMethod"], "idc");
        let expected_expiry = chrono::DateTime::parse_from_rfc3339("2026-01-02T04:05:06Z")
            .unwrap()
            .timestamp_millis();
        assert_eq!(value["credentials"]["expiresAt"], expected_expiry);
        let account_id = value["id"].as_str().expect("id 应为字符串");
        assert_eq!(account_id.len(), 36);
        assert_eq!(account_id.chars().filter(|c| *c == '-').count(), 4);
    }

    #[test]
    fn test_kam_account_json_skips_empty_fields() {
        let cred = KiroCredentials {
            refresh_token: Some("refresh".into()),
            ..Default::default()
        };
        let value = kam_account_json(&cred);
        assert!(value.get("email").is_none());
        assert!(value.get("idp").is_none());
        assert!(value.get("createdAt").is_none());
        assert!(value["credentials"].get("accessToken").is_none());
        assert_eq!(value["credentials"]["refreshToken"], "refresh");
        assert_eq!(value["status"], "active");
    }

    #[test]
    fn test_export_credentials_outputs_pretty_json() {
        let manager = MultiTokenManager::new(Config::default(), vec![], None, None, false).unwrap();
        let service = AdminService::new(Arc::new(manager));

        let json = service.export_credentials(None);

        assert!(json.contains('\n'), "导出必须是格式化 JSON");
        assert!(json.contains("  \"version\": \"1.0\""));
        let parsed: serde_json::Value = serde_json::from_str(&json).expect("导出结果应可解析");
        assert!(parsed["accounts"].as_array().unwrap().is_empty());
    }

    #[test]
    fn test_live_model_to_admin_item_maps_fields() {
        let info = fake_info(
            "claude-sonnet-4.6",
            "Claude Sonnet 4.6",
            Some(1.3),
            1_000_000,
            64_000,
        );
        let item = live_model_to_admin_item(&info, &ModelReleaseTracker::in_memory());
        assert_eq!(item.model.id, "claude-sonnet-4.6");
        assert_eq!(item.model.display_name, "Claude Sonnet 4.6");
        assert_eq!(item.model.max_tokens, 64_000);
        assert_eq!(item.model.owned_by, "anthropic");
        assert_eq!(item.rate_multiplier, Some(1.3));

        let unknown = fake_info("foo-model", "Foo Model", None, 100, 50);
        let unknown_item = live_model_to_admin_item(&unknown, &ModelReleaseTracker::in_memory());
        assert_eq!(unknown_item.model.owned_by, "unknown");
        assert_eq!(unknown_item.rate_multiplier, None);
    }

    #[test]
    fn test_live_model_to_admin_item_grok_4_7_is_xai_family() {
        // 回归：grok-4.7 上游实时列表曾归为 unknown，落入模型页「其他」分组
        let info = fake_info("grok-4.7", "Grok 4.7", Some(2.7), 1_000_000, 64_000);
        let item = live_model_to_admin_item(&info, &ModelReleaseTracker::in_memory());
        assert_eq!(item.model.owned_by, "xai");
    }

    #[test]
    fn test_live_model_to_admin_item_amazon_ergo_is_amazon_family() {
        let info = fake_info("amazon-ergo", "Amazon Ergo", Some(1.2), 1_000_000, 128_000);
        let item = live_model_to_admin_item(&info, &ModelReleaseTracker::in_memory());
        assert_eq!(item.model.owned_by, "amazon");
        assert_eq!(item.rate_multiplier, Some(1.2));
    }

    #[test]
    fn test_live_model_to_admin_item_carries_description() {
        let mut info = fake_info(
            "claude-opus-5",
            "claude-opus-5",
            Some(2.2),
            1_000_000,
            128_000,
        );
        info.description = Some("Claude Opus 5 model".to_string());
        let item = live_model_to_admin_item(&info, &ModelReleaseTracker::in_memory());
        assert_eq!(item.description.as_deref(), Some("Claude Opus 5 model"));
    }

    #[test]
    fn test_fallback_model_to_admin_item_clears_rate_multiplier() {
        let model = Model {
            id: "claude-3-5-sonnet-20241022".to_string(),
            object: "model".to_string(),
            created: 1729555200,
            owned_by: "anthropic".to_string(),
            display_name: "Claude 3.5 Sonnet".to_string(),
            model_type: "chat".to_string(),
            max_tokens: 8192,
        };
        let expected_id = model.id.clone();
        let item = fallback_model_to_admin_item(model, &ModelReleaseTracker::in_memory());
        assert_eq!(item.model.id, expected_id);
        assert_eq!(item.rate_multiplier, None);
        assert_eq!(item.description, None);
        assert!(item.input_types.is_empty());
    }

    #[test]
    fn test_live_model_to_admin_item_carries_input_types() {
        let mut info = fake_info(
            "claude-sonnet-5",
            "Claude Sonnet 5",
            Some(1.3),
            1_000_000,
            64_000,
        );
        info.supported_input_types = vec!["TEXT".to_string(), "IMAGE".to_string()];
        let item = live_model_to_admin_item(&info, &ModelReleaseTracker::in_memory());
        assert_eq!(item.input_types, vec!["TEXT", "IMAGE"]);
    }

    #[test]
    fn test_available_models_tolerates_malformed_input_types() {
        let raw = r#"{"models":[{"modelId":"x","supportedInputTypes":null}]}"#;
        let parsed: AvailableModelsResponse =
            serde_json::from_str(raw).expect("显式 null 不应导致整份列表解析失败");
        assert!(parsed.models[0].supported_input_types.is_empty());

        // 数组内非法元素逐项丢弃，合法项保留 —— 不能让一个畸形元素拖垮整份列表
        let raw = r#"{"models":[{"modelId":"y","supportedInputTypes":["TEXT",null,{"type":"IMAGE"},1,"image"]}]}"#;
        let parsed: AvailableModelsResponse =
            serde_json::from_str(raw).expect("数组内非法元素不应导致整份列表解析失败");
        assert_eq!(
            parsed.models[0].supported_input_types,
            vec!["TEXT", "image"]
        );
    }

    #[test]
    fn test_enable_classifies_unsupported_usage_query_as_invalid_credential() {
        let manager = MultiTokenManager::new(Config::default(), vec![], None, None, false).unwrap();
        let service = AdminService::new(Arc::new(manager));

        let error =
            service.classify_enable_error(anyhow::Error::new(UsageLimitsUnsupportedError), 1);

        assert_eq!(error.status_code(), axum::http::StatusCode::BAD_REQUEST);
        match error {
            AdminServiceError::InvalidCredential(message) => {
                assert!(message.contains("账号未启用"));
                assert!(message.contains("无法确认账号 #1 的订阅等级"));
            }
            other => panic!("预期 InvalidCredential，实际: {other:?}"),
        }
    }

    #[test]
    fn test_enable_classification_uses_error_chain_without_exposing_details() {
        let manager = MultiTokenManager::new(Config::default(), vec![], None, None, false).unwrap();
        let service = AdminService::new(Arc::new(manager));
        let error = anyhow::Error::msg("timed out: proxy=http://user:password@internal")
            .context("启用前获取订阅/额度失败");

        let classified = service.classify_enable_error(error, 1);

        match classified {
            AdminServiceError::UpstreamError(message) => {
                assert_eq!(message, "账号 #1 的上游服务暂时不可用");
            }
            other => panic!("预期 UpstreamError，实际: {other:?}"),
        }
    }

    #[test]
    fn test_group_models_by_family_keeps_family_contiguous() {
        fn item(id: &str, owned_by: &str) -> AdminModelItem {
            AdminModelItem {
                model: Model {
                    id: id.to_string(),
                    object: "model".to_string(),
                    created: 0,
                    owned_by: owned_by.to_string(),
                    display_name: id.to_string(),
                    model_type: "chat".to_string(),
                    max_tokens: 64_000,
                },
                rate_multiplier: None,
                released_at: None,
                description: None,
                input_types: Vec::new(),
                pricing: super::super::model_pricing::model_pricing(id),
            }
        }

        let items = vec![
            item("auto", "kiro"),
            item("claude-opus-5", "anthropic"),
            item("claude-sonnet-5", "anthropic"),
            item("gpt-5.6-sol", "openai"),
            item("gpt-5.6-terra", "openai"),
            item("claude-opus-4.7", "anthropic"),
            item("deepseek-3.2", "deepseek"),
        ];

        let sorted = group_models_by_family(items);
        let ids: Vec<&str> = sorted.iter().map(|i| i.model.id.as_str()).collect();

        assert_eq!(
            ids,
            vec![
                "auto",
                "claude-opus-5",
                "claude-sonnet-5",
                "claude-opus-4.7",
                "gpt-5.6-sol",
                "gpt-5.6-terra",
                "deepseek-3.2",
            ]
        );
    }

    /// 基于真实抓包响应体结构构造的 JSON 字面量（字段名/嵌套与
    /// `ListAvailableModels` 实际返回一致），验证反序列化字段映射；
    /// 第三条模型故意缺失 `modelName`/`tokenLimits`，验证 `#[serde(default)]`
    /// 容错不会导致整个 `models[]` 解析失败
    #[test]
    fn test_available_models_response_deserializes_real_capture_shape() {
        let raw = r#"{
            "defaultModel": { "modelId": "auto" },
            "models": [
                {
                    "description": "自动选择模型",
                    "modelId": "auto",
                    "modelName": "Auto",
                    "promptCaching": {
                        "maximumCacheCheckpointsPerRequest": 4,
                        "minimumTokensPerCacheCheckpoint": 1024,
                        "supportsPromptCaching": true
                    },
                    "rateMultiplier": 1.0,
                    "rateUnit": "Credit",
                    "supportedInputTypes": ["TEXT"],
                    "tokenLimits": { "maxInputTokens": 1000000, "maxOutputTokens": 64000 }
                },
                {
                    "description": "Claude Sonnet 5",
                    "modelId": "claude-sonnet-5",
                    "modelName": "Claude Sonnet 5",
                    "promptCaching": {
                        "maximumCacheCheckpointsPerRequest": 4,
                        "minimumTokensPerCacheCheckpoint": 1024,
                        "supportsPromptCaching": true
                    },
                    "rateMultiplier": 1.3,
                    "rateUnit": "Credit",
                    "supportedInputTypes": ["TEXT", "IMAGE"],
                    "tokenLimits": { "maxInputTokens": 1000000, "maxOutputTokens": 64000 },
                    "additionalModelRequestFieldsSchema": { "type": "object", "properties": {} }
                },
                {
                    "additionalModelRequestFieldsSchema": {
                        "type": "object",
                        "properties": {
                            "thinking": {
                                "type": "object",
                                "properties": {
                                    "type": {
                                        "type": "string",
                                        "enum": ["adaptive", "disabled"]
                                    },
                                    "display": {
                                        "type": "string",
                                        "enum": ["summarized", "omitted"]
                                    }
                                },
                                "required": ["type"]
                            },
                            "output_config": {
                                "type": "object",
                                "properties": {
                                    "effort": {
                                        "type": "string",
                                        "enum": ["low", "medium", "high", "xhigh", "max"],
                                        "default": "high"
                                    }
                                }
                            },
                            "max_tokens": {
                                "type": "integer",
                                "minimum": 1024,
                                "maximum": 128000
                            }
                        },
                        "additionalProperties": false
                    },
                    "description": "Experimental preview of Claude Opus 5 model with 1M context window",
                    "modelId": "claude-opus-5",
                    "modelName": "claude-opus-5",
                    "promptCaching": {
                        "maximumCacheCheckpointsPerRequest": 4,
                        "minimumTokensPerCacheCheckpoint": 1024,
                        "supportsPromptCaching": true
                    },
                    "rateMultiplier": 2.2,
                    "rateUnit": "Credit",
                    "supportedInputTypes": ["TEXT", "IMAGE"],
                    "tokenLimits": { "maxInputTokens": 1000000, "maxOutputTokens": 128000 }
                },
                {
                    "modelId": "legacy-drift-model",
                    "rateMultiplier": 0.5
                }
            ]
        }"#;

        let parsed: AvailableModelsResponse =
            serde_json::from_str(raw).expect("应能反序列化真实抓包结构");
        assert_eq!(parsed.models.len(), 4);

        let auto = &parsed.models[0];
        assert_eq!(auto.model_id, "auto");
        assert_eq!(auto.model_name, "Auto");
        assert_eq!(auto.supported_input_types, vec!["TEXT"]);
        assert_eq!(auto.rate_multiplier, Some(1.0));
        assert_eq!(auto.token_limits.max_input_tokens, 1_000_000);
        assert_eq!(auto.token_limits.max_output_tokens, 64_000);

        let sonnet = &parsed.models[1];
        assert_eq!(sonnet.model_id, "claude-sonnet-5");
        assert_eq!(sonnet.supported_input_types, vec!["TEXT", "IMAGE"]);
        assert_eq!(sonnet.rate_multiplier, Some(1.3));

        let opus5 = parsed
            .models
            .iter()
            .find(|m| m.model_id == "claude-opus-5")
            .expect("claude-opus-5 抓包条目缺失");
        assert_eq!(opus5.model_name, "claude-opus-5");
        assert_eq!(opus5.rate_multiplier, Some(2.2));
        assert_eq!(
            opus5.description.as_deref(),
            Some("Experimental preview of Claude Opus 5 model with 1M context window")
        );
        assert_eq!(opus5.token_limits.max_input_tokens, 1_000_000);
        assert_eq!(opus5.token_limits.max_output_tokens, 128_000);
        assert!(opus5.additional_model_request_fields_schema.is_some());

        // 缺失 modelName/tokenLimits 时应回退到默认值，反序列化不失败
        let drift = &parsed.models[3];
        assert_eq!(drift.model_id, "legacy-drift-model");
        assert_eq!(drift.model_name, "");
        assert_eq!(drift.token_limits.max_input_tokens, 0);
        assert_eq!(drift.token_limits.max_output_tokens, 0);
        assert_eq!(drift.rate_multiplier, Some(0.5));
    }

    /// inline 测试 helper：构造一个有效 access_token/expires_at 的 KiroCredentials
    /// （替代 token_manager.rs 内私有的 make_valid_cred）
    fn make_valid_cred(token: &str) -> KiroCredentials {
        KiroCredentials {
            access_token: Some(token.to_string()),
            expires_at: Some((Utc::now() + Duration::hours(1)).to_rfc3339()),
            ..Default::default()
        }
    }

    /// 验证 `get_all_credentials` 返回的 `throttle_count` 取自 store 的 7 天窗口计数
    /// （5 条 8 天前 + 3 条 近 7 天 → 期望 3；无关 id → 0）
    #[test]
    fn get_all_credentials_uses_seven_day_count() {
        // 准备 store：5 条 8 天前（窗口外）+ 3 条 当前（窗口内）
        let store = crate::model::throttle_log::ThrottleLogStore::empty("unused");
        let now = Utc::now();
        for _ in 0..5 {
            store.record(1, "api", 429, "{}", None);
        }
        store.with_events_for_test(1, |events| {
            for e in events.iter_mut() {
                e.created_at = now - Duration::days(8);
            }
        });
        for _ in 0..3 {
            store.record(1, "api", 429, "{}", None);
        }
        // 无关 id 的事件，应被过滤
        store.record(999, "api", 429, "{}", None);

        // 构造一个真实 entry
        let cred = make_valid_cred("t1");
        let manager = Arc::new(
            MultiTokenManager::new(Config::default(), vec![cred], None, None, false)
                .expect("构造 MultiTokenManager 失败"),
        );
        let service = AdminService::new(manager).with_throttle_log_store(Arc::new(store));

        let resp = service.get_all_credentials();
        assert_eq!(resp.total, 1, "账号总数应为 1");
        let item = resp
            .credentials
            .iter()
            .find(|c| c.id == 1)
            .expect("id=1 的账号应存在");
        // 5 条 8 天前（窗口外）+ 3 条 当前（窗口内）→ 期望 3
        assert_eq!(item.throttle_count, 3);
    }

    /// KAM 实测响应形态样例（与 usage_limits.rs 测试同构），覆盖 ACTIVE/EXPIRED 混合
    const KAM_DETAIL_RESPONSE: &str = r#"{
        "subscriptionInfo": {
            "subscriptionTitle": "KIRO PRO",
            "type": "Q_DEVELOPER_STANDALONE_PRO",
            "upgradeCapability": "UPGRADE_CAPABLE"
        },
        "userInfo": {
            "email": "user@example.com",
            "userId": "d-9067c98495-44e8a498"
        },
        "usageBreakdownList": [
            {
                "resourceType": "CREDIT",
                "currency": "USD",
                "unit": "INVOCATIONS",
                "overageRate": 0.04,
                "currentUsageWithPrecision": 37.6,
                "usageLimitWithPrecision": 1000,
                "freeTrialInfo": {
                    "currentUsageWithPrecision": 5,
                    "usageLimitWithPrecision": 50,
                    "freeTrialStatus": "ACTIVE",
                    "freeTrialExpiry": 1822568100
                },
                "bonuses": [
                    {
                        "bonusCode": "0tcrw2acft3da3mmhed#0",
                        "displayName": "Trial credits",
                        "currentUsage": 0.5,
                        "usageLimit": 500,
                        "expiresAt": 1822568100,
                        "status": "ACTIVE"
                    },
                    {
                        "bonusCode": "expired#1",
                        "displayName": "Old credits",
                        "currentUsage": 12.5,
                        "usageLimit": 100,
                        "expiresAt": 1600000000,
                        "status": "EXPIRED"
                    }
                ]
            }
        ]
    }"#;

    /// 组装映射口径：仅 ACTIVE 的 freeTrial/bonus 透传，type/upgradeCapability/userId 正确映射
    #[test]
    fn build_balance_detail_filters_inactive_and_maps_fields() {
        let usage: UsageLimitsResponse = serde_json::from_str(KAM_DETAIL_RESPONSE).unwrap();
        let detail = build_balance_detail(&usage);

        assert_eq!(detail.base_usage, Some(37.6));
        assert_eq!(detail.base_limit, Some(1000.0));

        // freeTrial ACTIVE → 透传精确值与过期时间
        let trial = detail.free_trial.as_ref().unwrap();
        assert_eq!(trial.current_usage, 5.0);
        assert_eq!(trial.usage_limit, 50.0);
        assert_eq!(trial.expires_at, Some(1822568100.0));

        // bonuses 仅 ACTIVE 一条（EXPIRED 被过滤），status 恒为 ACTIVE
        let bonuses = detail.bonuses.as_ref().unwrap();
        assert_eq!(bonuses.len(), 1);
        assert_eq!(bonuses[0].code, "0tcrw2acft3da3mmhed#0");
        assert_eq!(bonuses[0].name, "Trial credits");
        assert_eq!(bonuses[0].current_usage, 0.5);
        assert_eq!(bonuses[0].status, "ACTIVE");

        let resource = detail.resource_detail.as_ref().unwrap();
        assert_eq!(resource.resource_type.as_deref(), Some("CREDIT"));
        assert_eq!(resource.currency.as_deref(), Some("USD"));
        assert_eq!(resource.unit.as_deref(), Some("INVOCATIONS"));
        assert_eq!(resource.overage_rate, Some(0.04));

        // type 键 → subscription_type；UPGRADE_CAPABLE → true
        assert_eq!(
            detail.subscription_type.as_deref(),
            Some("Q_DEVELOPER_STANDALONE_PRO")
        );
        assert_eq!(detail.upgrade_capable, Some(true));
        assert_eq!(detail.user_id.as_deref(), Some("d-9067c98495-44e8a498"));
    }

    #[test]
    fn balance_details_and_totals_agree_on_missing_and_zero_precision() {
        let usage: UsageLimitsResponse = serde_json::from_str(
            r#"{"usageBreakdownList":[{
            "usageLimit":20, "usageLimitWithPrecision":0.0, "currentUsage":4,
            "freeTrialInfo":{"freeTrialStatus":"ACTIVE", "usageLimit":10,
                "currentUsage":8, "currentUsageWithPrecision":0.0}
        }]}"#,
        )
        .unwrap();
        let detail = build_balance_detail(&usage);
        let trial = detail.free_trial.unwrap();
        assert_eq!(detail.base_limit, Some(0.0));
        assert_eq!(detail.base_usage, Some(4.0));
        assert_eq!(trial.usage_limit, 10.0);
        assert_eq!(trial.current_usage, 0.0);
        assert_eq!(usage.current_usage(), 4.0);
        assert_eq!(usage.usage_limit(), 10.0);
    }

    /// 空 breakdown / 缺失订阅信息：全字段 None/空，不 panic
    #[test]
    fn build_balance_detail_tolerates_empty_response() {
        let usage: UsageLimitsResponse = serde_json::from_str("{}").unwrap();
        let detail = build_balance_detail(&usage);

        assert_eq!(detail.base_usage, None);
        assert_eq!(detail.base_limit, None);
        assert!(detail.free_trial.is_none());
        assert!(detail.bonuses.is_none());
        assert!(detail.resource_detail.is_none());
        assert_eq!(detail.subscription_type, None);
        assert_eq!(detail.upgrade_capable, None);
        assert_eq!(detail.user_id, None);
    }

    /// EXPIRED freeTrial 不透传；upgradeCapability 非 UPGRADE_CAPABLE → false
    #[test]
    fn build_balance_detail_skips_expired_free_trial() {
        let usage: UsageLimitsResponse = serde_json::from_str(
            r#"{"subscriptionInfo": {"type": "T", "upgradeCapability": "NOT_CAPABLE"},
               "usageBreakdownList": [{"usageLimitWithPrecision": 100,
                 "freeTrialInfo": {"freeTrialStatus": "EXPIRED"}}]}"#,
        )
        .unwrap();
        let detail = build_balance_detail(&usage);

        assert!(detail.free_trial.is_none());
        assert_eq!(detail.upgrade_capable, Some(false));
    }
}
