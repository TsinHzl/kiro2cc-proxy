//! MultiTokenManager 类型定义：凭据快照（CredentialEntrySnapshot）、管理器快照与多账号管理器主体结构。
use super::entry::{CredentialEntry, DisabledReason, HealthStatus};
use crate::http_client::ProxyConfig;
use crate::kiro::model::credentials::KiroCredentials;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use tokio::sync::Mutex as TokioMutex;

use crate::model::config::Config;
use chrono::{DateTime, Utc};
use parking_lot::Mutex;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicU64;
use std::time::{Duration as StdDuration, Instant};

// ============================================================================

/// 账号条目快照（用于 Admin API 读取）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialEntrySnapshot {
    /// 账号唯一 ID
    pub id: u64,
    /// 优先级
    pub priority: u32,
    /// 是否被禁用
    pub disabled: bool,
    /// 连续失败次数
    pub failure_count: u32,
    /// 认证方式
    pub auth_method: Option<String>,
    /// 是否有 Profile ARN
    pub has_profile_arn: bool,
    /// OIDC Client ID（IdC / external_idp 账号；非机密，编辑弹窗只读展示用）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// Profile ARN（非机密，编辑弹窗只读展示用）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_arn: Option<String>,
    /// 账号级 Machine ID（非机密，编辑弹窗只读展示用）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine_id: Option<String>,
    /// Token 过期时间
    pub expires_at: Option<String>,
    /// refreshToken 的 SHA-256 哈希（用于前端重复检测）
    pub refresh_token_hash: Option<String>,
    /// 用户邮箱（用于前端显示）
    pub email: Option<String>,
    /// 用户昵称/备注名（用于前端显示）
    pub nickname: Option<String>,
    /// 登录来源 / IdP 标识（social 账号存 Google / GitHub；external_idp 存 AzureAD 等）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// 账号级 Auth Region（用于 Token 刷新；未配置时回退全局）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_region: Option<String>,
    /// 账号级 API Region（用于 API 请求；未配置时回退全局）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_region: Option<String>,
    /// API 调用成功次数
    pub success_count: u64,
    /// 最后一次 API 调用时间（RFC3339 格式）
    pub last_used_at: Option<String>,
    /// Token 刷新连续失败次数
    pub refresh_failure_count: u32,
    /// 是否配置了账号级代理
    pub has_proxy: bool,
    /// 代理 URL（用于前端展示）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_url: Option<String>,
    /// 健康状态
    pub health_status: HealthStatus,
    /// 被限流次数（429 响应，累计）
    pub throttle_count: u64,
    /// 禁用原因（manual / too_many_failures / quota_exceeded / invalid_refresh_token /
    /// too_many_refresh_failures）；None = 未禁用。Admin 面板据此区分「已禁用」与「额度已用尽」
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled_reason: Option<DisabledReason>,
    /// 账号级 thinking adaptive 注入开关
    pub thinking_adaptive: bool,
    /// 账号级每分钟请求上限（0 = 不限）
    pub max_rpm: u32,
    /// 账号级按套餐百分比保留底线
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reserve_percent: Option<f64>,
    /// 账号级按固定 credits 保留底线
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reserve_credits: Option<f64>,
    /// 账号添加时间（RFC3339 格式，前端展示「添加日期」）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
}

/// 账号管理器状态快照
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagerSnapshot {
    /// 账号条目列表
    pub entries: Vec<CredentialEntrySnapshot>,
    /// 当前活跃账号 ID
    pub current_id: u64,
    /// 总账号数量
    pub total: usize,
    /// 可用账号数量
    pub available: usize,
}

/// 多账号 Token 管理器
///
/// 支持多个账号的管理，实现固定优先级 + 故障转移策略
/// 故障统计基于 API 调用结果，而非 Token 刷新结果
#[derive(Clone)]
pub struct MultiTokenManager(pub(crate) Arc<ManagerState>);

impl std::ops::Deref for MultiTokenManager {
    type Target = ManagerState;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Shared with rotation tasks so a disconnected caller cannot cancel a token commit.
pub struct ManagerState {
    pub(crate) refresh_tasks: Mutex<Option<tokio::task::JoinSet<()>>>,
    pub(crate) credentials_save_pending: AtomicBool,
    pub(crate) config: Config,
    pub(crate) config_lock: Arc<Mutex<()>>,
    pub(crate) proxy: Option<ProxyConfig>,
    /// 账号条目列表
    pub(crate) entries: Mutex<Vec<CredentialEntry>>,
    /// 当前活动账号 ID
    pub(crate) current_id: Mutex<u64>,
    /// 按账号粒度的 Token 刷新锁，不同账号可并发刷新，消除单账号慢网络阻塞全池
    pub(crate) refresh_locks: Mutex<HashMap<u64, Arc<TokioMutex<()>>>>,
    /// 身份更新锁，避免 Token 刷新期间修改认证身份而丢失轮换结果
    pub(crate) credential_identity_lock: TokioMutex<()>,
    /// 账号管理操作锁，避免启用校验期间被并发禁用、更新或删除
    pub(crate) credential_admin_lock: TokioMutex<()>,
    /// 账号文件路径（用于回写）
    pub(crate) credentials_path: Option<PathBuf>,
    /// 是否为多账号格式（数组格式才回写）
    pub(crate) is_multiple_format: AtomicBool,
    /// 负载均衡模式（运行时可修改）
    pub(crate) load_balancing_mode: Mutex<String>,
    /// 最近一次统计持久化时间（用于 debounce）
    pub(crate) last_stats_save_at: Mutex<Option<Instant>>,
    /// 统计变更与最近成功落盘快照的代数。二者不同表示需要补写。
    pub(crate) stats_generation: AtomicU64,
    pub(crate) stats_flushed_generation: AtomicU64,
    /// Round-Robin 计数器（balanced 模式下用于均匀轮转账号）
    pub(crate) rr_counter: AtomicU64,
    /// Sticky cache：agentContinuationId → 账号绑定关系
    pub(crate) sticky_cache: Mutex<HashMap<String, StickyCacheEntry>>,
    /// Sticky cache 命中次数（lock-free 统计）
    pub(crate) sticky_hits: AtomicU64,
    /// Sticky cache 未命中次数（包括无 continuation_id、TTL 过期、账号不健康）
    pub(crate) sticky_misses: AtomicU64,
    /// 持久化串行锁：串行化 credentials/stats 的序列化+写盘，避免多路径并发交错写
    pub(crate) persist_lock: Mutex<()>,
    /// 历史最大账号 ID（单调递增，跨账号删除/重启持久化，防止 ID 被复用导致
    /// 新账号继承已删除旧账号的用量/失败/限流历史记录）
    pub(crate) next_id_counter: AtomicU64,
    /// 全局 kiro-cli 请求形态开关（运行时可经 Admin API 热切换）
    pub(crate) cli_protocol: AtomicBool,
    /// 每账号实际可用模型缓存（账号 ID → 上游 ListAvailableModels 结果），
    /// 用于按模型路由；仅在内存中，重启后按需重新探测。
    /// 锁序：可在持有 `entries` 时获取，但它是叶子锁，持有期间不得再获取其它锁
    pub(crate) model_support: Mutex<HashMap<u64, ModelSupport>>,
    /// 串行化模型可用性探测，避免并发请求对同一批账号重复探测
    pub(crate) model_support_refresh_lock: TokioMutex<()>,
    /// 控制面 HTTP Client 缓存：key = effective proxy config，value = reqwest::Client
    ///
    /// 供 token 刷新 / getUsageLimits / ListAvailableModels / ListAvailableProfiles 复用连接池，
    /// 避免每次调用新建并立即 drop Client 导致 HTTP/2 立即发送 GoAway(NO_ERROR) 拆链及反复 TLS 握手。
    pub(crate) http_client_cache: Mutex<HashMap<Option<ProxyConfig>, reqwest::Client>>,
    /// 每账号余额基准快照 + 本地 metering 增量扣减缓存（仅内存中，用于账号级保留额度保护）。
    /// 锁序：叶子锁，持有期间不得再获取其它锁
    pub(crate) balance_snapshots: Mutex<HashMap<u64, AccountBalanceSnapshot>>,
    /// 按账号粒度的余额刷新异步锁（合并同一账号的并发上游余额校准查询）
    pub(crate) balance_refresh_locks: Mutex<HashMap<u64, Arc<TokioMutex<()>>>>,
    /// 全局单调递增快照序号（防止乱序返回的旧余额响应覆盖新快照）
    pub(crate) balance_snapshot_seq: AtomicU64,
}

/// 账号余额基准状态（显式区分已知基准、明确不支持与未知状态）
#[derive(Debug, Clone)]
pub(crate) enum BalanceSnapshotState {
    /// 已有上游有效余额基准（usageBreakdownList 非空）
    Known {
        usage_limit: f64,
        current_usage: f64,
        next_reset_at: Option<f64>,
    },
    /// 上游明确返回不支持 getUsageLimits（如部分 BuilderId 个人账号）
    Unsupported,
    /// 尚无有效上游基准（冷启动查询失败或仅收到本地扣减待对账）
    Unknown,
}

/// 单个账号的余额基准快照（上游 getUsageLimits + 本地 metering 增量扣减）
#[derive(Debug, Clone)]
pub(crate) struct AccountBalanceSnapshot {
    /// 绑定的凭据身份版本（与 `CredentialEntry::identity_version` 对齐）
    pub(crate) identity_version: u64,
    /// 基准状态
    pub(crate) state: BalanceSnapshotState,
    /// 上次与上游成功同步的时间（单调时钟，用于 TTL 计算；Unknown 时为 None）
    pub(crate) synced_at: Option<Instant>,
    /// 上次与上游成功同步的 UTC 墙钟时间（用于在缺失 nextDateReset 时判定跨 UTC 自然月）
    pub(crate) synced_utc: Option<DateTime<Utc>>,
    /// 上次上游查询瞬态失败的时间（用于退避，避免持续失败时每个请求都打上游）
    pub(crate) last_failed_at: Option<Instant>,
    /// 自上次上游同步以来，本代理通过 meteringEvent 观察到的累计消耗 credits
    pub(crate) local_delta_credits: f64,
    /// 快照单调序号（防止乱序旧响应覆盖新快照）
    pub(crate) snapshot_seq: u64,
}

/// 控制面 HTTP Client 缓存条目上限（防止动态修改账号代理后无限增长）
pub(crate) const HTTP_CLIENT_CACHE_MAX_ENTRIES: usize = 64;

/// 单个账号的模型可用性探测结果
pub(crate) struct ModelSupport {
    /// 小写模型 ID 集合；`None` 表示探测失败或返回空列表（视为未知，不据此排除账号）
    pub(crate) models: Option<HashSet<String>>,
    /// 探测时间
    pub(crate) checked_at: Instant,
}

impl ModelSupport {
    /// 探测结果是否仍在有效期内（成功结果长期有效，失败结果很快重试）
    pub(crate) fn is_fresh(&self) -> bool {
        let ttl = if self.models.is_some() {
            MODEL_SUPPORT_TTL
        } else {
            MODEL_SUPPORT_FAILURE_TTL
        };
        self.checked_at.elapsed() < ttl
    }
}

/// 模型可用性探测结果的有效期（账号模型权限极少变化）
pub(crate) const MODEL_SUPPORT_TTL: StdDuration = StdDuration::from_secs(30 * 60);
/// 探测失败后的重试间隔（避免上游异常时每个请求都重复探测）
pub(crate) const MODEL_SUPPORT_FAILURE_TTL: StdDuration = StdDuration::from_secs(2 * 60);

/// 每个账号最大 API 调用失败次数
pub(crate) const MAX_FAILURES_PER_CREDENTIAL: u32 = 3;
/// 「范围内全部账号均因额度用尽而不可用」的机器可识别标记
///
/// 由 `describe_unavailable` 写入错误消息，供 HTTP 层映射为 402 而非 502 —— 额度耗尽
/// 当月不可恢复，若按 5xx 返回会让客户端把它当作瞬态故障反复重试。
pub const QUOTA_EXHAUSTED_ALL_MARKER: &str = "QUOTA_EXHAUSTED_ALL";
/// 统计数据持久化防抖间隔
pub(crate) const STATS_SAVE_DEBOUNCE: StdDuration = StdDuration::from_secs(30);
/// Sticky cache 条目存活时间（60 分钟不活跃后自动淘汰）
pub(crate) const STICKY_CACHE_TTL: StdDuration = StdDuration::from_secs(60 * 60);
/// Sticky cache 容量上限，防止高基数会话 ID 导致内存无限增长
pub(crate) const MAX_STICKY_CACHE_ENTRIES: usize = 10_000;

/// 同一会话在同一账号上连续 429 多少次后才解除 sticky 绑定
///
/// Kiro 的 429 常是端点级短时限流，配合 rotation_bias 递增与端点桶封禁已足以让
/// 新会话避让该账号；过早解绑会让长会话反复丢失 prompt cache，反而放大限流。
pub(crate) const STICKY_THROTTLE_EVICT_THRESHOLD: u32 = 3;

/// 429 产生的轮转偏移有效期，过期后账号重新参与轮询
pub(crate) const ROTATION_BIAS_TTL: StdDuration = StdDuration::from_secs(60);

pub(crate) const TOKEN_REFRESH_COOLDOWN: StdDuration = StdDuration::from_secs(30);

/// Sticky cache 条目：记录会话到账号的绑定关系
pub(crate) struct StickyCacheEntry {
    pub(crate) credential_id: u64,
    /// 最后一次命中/写入时间，用于 TTL 计算
    pub(crate) inserted_at: Instant,
    /// 该会话在当前绑定账号上连续遭遇 429 的次数
    ///
    /// 单次 429 多为端点级瞬时限流，立即解绑会丢弃已建立的 prompt cache。
    /// 仅当连续限流达到 STICKY_THROTTLE_EVICT_THRESHOLD 才判定该账号确实不适合
    /// 承载此会话，执行解绑重选。任一次成功即清零。
    pub(crate) consecutive_throttles: u32,
}

/// API 调用上下文
///
/// 绑定特定账号的调用上下文，确保 token、credentials 和 id 的一致性
/// 用于解决并发调用时 current_id 竞态问题
#[derive(Clone)]
pub struct CallContext {
    /// 账号 ID（用于 report_success/report_failure）
    pub id: u64,
    /// 选中该凭据瞬间的身份版本号（随响应一路透传到每轮 metering 结算，防止在途换凭据串账）
    pub identity_version: u64,
    /// 账号信息（用于构建请求头）
    pub credentials: KiroCredentials,
    /// 访问 Token
    pub token: String,
}
