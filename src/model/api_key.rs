// Copyright (c) 2026 Harllan He. Licensed under MIT.

//! API Key 数据模型：子密钥结构、额度限制（次数/Token）与持久化读写。
//!
//! 性能与并发安全优化：
//! - 内存维护 `SHA-256(key) -> idx` 与 `id -> idx` 双哈希索引 + `constant_time_eq` 二次核验，
//!   鉴权从 O(N) 线性扫描升级为 O(1) 恒定时间查找；
//! - 带有效期的 Key 创建即激活（旧版待激活 Key 在 `load` 时迁移），认证路径不写盘、不抢写锁；
//! - `save_lock` 串行化 + `atomic_write`（含 `ensure_parent_dir`）根治并发裸写覆盖与默认相对路径写盘失败；
//! - `duration_days` 边界校验 + `checked_add_signed` 根治 `DateTime + Duration` 溢出 Panic。

use crate::common::auth::constant_time_eq;
use crate::common::fs::atomic_write;
use chrono::{DateTime, Utc};
use parking_lot::{Mutex, RwLock, RwLockUpgradableReadGuard};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, hash_map::RandomState};
use std::fs;
use std::hash::BuildHasher;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// 最大允许的 `duration_days`（100 年），避免浮点/时间溢出导致 `chrono::DateTime` panic
pub const MAX_DURATION_DAYS: f64 = 36_500.0;

/// 将 `duration_days` 转换为安全的 `chrono::Duration`（无效/越界返回 `None`）
pub fn duration_from_days(days: f64) -> Option<chrono::Duration> {
    if !days.is_finite() || days <= 0.0 || days > MAX_DURATION_DAYS {
        return None;
    }
    let ms = (days * 86_400_000.0).round() as i64;
    (ms > 0).then(|| chrono::Duration::milliseconds(ms))
}

#[derive(Debug)]
pub(crate) struct InvalidKeyParameters(String);

impl std::fmt::Display for InvalidKeyParameters {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InvalidKeyParameters {}

pub(crate) fn validate_bindings(
    kiro: Option<&[u64]>,
    codex: Option<&[u64]>,
) -> Result<(), InvalidKeyParameters> {
    if kiro.is_some_and(|ids| !ids.is_empty()) && codex.is_some_and(|ids| !ids.is_empty()) {
        return Err(InvalidKeyParameters(
            "同一 API Key 不能同时绑定 Kiro 和 Codex 账号，请先清空其中一侧".into(),
        ));
    }
    Ok(())
}

/// 校验 API Key 的 `duration_days` / `spending_limit` / `limit_unit` 合法性
fn validate_api_key_params(
    duration_days: Option<f64>,
    spending_limit: Option<f64>,
    limit_unit: Option<&str>,
) -> Result<(), InvalidKeyParameters> {
    if let Some(days) = duration_days
        && duration_from_days(days).is_none()
    {
        return Err(InvalidKeyParameters(format!(
            "durationDays 必须是有限正数且不超过 {MAX_DURATION_DAYS} 天"
        )));
    }
    if let Some(limit) = spending_limit
        && (!limit.is_finite() || limit < 0.0)
    {
        return Err(InvalidKeyParameters(
            "spendingLimit 必须是非负有限数字".to_string(),
        ));
    }
    if let Some(unit) = limit_unit
        && !unit.eq_ignore_ascii_case("usd")
        && !unit.eq_ignore_ascii_case("credits")
    {
        return Err(InvalidKeyParameters(
            "limitUnit 仅支持 \"usd\" 或 \"credits\"".to_string(),
        ));
    }
    Ok(())
}

/// 单个 API Key
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiKey {
    pub id: u32,
    pub key: String,
    pub name: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
    /// 额度限制数值，None 表示不限额（按日期模式）
    /// 单位由 `limit_unit` 决定：`"usd"`（默认，estimated_cost 累加）或 `"credits"`（真实 credits 累加）
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spending_limit: Option<f64>,
    /// 额度计量单位（"usd" | "credits"），默认 "usd" 保持向后兼容
    #[serde(default = "default_limit_unit")]
    pub limit_unit: String,
    /// 有效期天数（创建即起算）
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_days: Option<f64>,
    /// 激活时间（创建时写入；永不过期 Key 为 None）
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activated_at: Option<DateTime<Utc>>,
    /// 绑定的账号 ID 列表，None 或空列表表示不限制（使用全局策略）
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bound_credential_ids: Option<Vec<u64>>,
    /// 非空时只允许使用这些 Codex 账号；未绑定 Codex 时仅走 Kiro。
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bound_codex_ids: Option<Vec<u64>>,
}

fn default_enabled() -> bool {
    true
}

fn default_limit_unit() -> String {
    "usd".to_string()
}

impl ApiKey {
    /// 生成新的 API Key
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: u32,
        name: String,
        expires_at: Option<DateTime<Utc>>,
        spending_limit: Option<f64>,
        limit_unit: String,
        duration_days: Option<f64>,
        bound_credential_ids: Option<Vec<u64>>,
    ) -> Self {
        let mut api_key = Self {
            id,
            key: generate_api_key(),
            name,
            enabled: true,
            created_at: Utc::now(),
            expires_at,
            spending_limit,
            limit_unit,
            duration_days,
            activated_at: None,
            bound_credential_ids,
            bound_codex_ids: None,
        };
        // 创建即激活：duration_days 有值时从当前时刻起算有效期
        api_key.activate();
        api_key
    }

    /// 激活 key：设置 activated_at 并计算 expires_at。
    /// 无有效期（永不过期）、已激活或有效期非法时不做任何改动并返回 false。
    pub fn activate(&mut self) -> bool {
        if self.activated_at.is_some() {
            return false;
        }
        let Some(duration) = self.duration_days.and_then(duration_from_days) else {
            return false;
        };
        let now = Utc::now();
        let Some(expires_at) = now.checked_add_signed(duration) else {
            return false;
        };
        self.activated_at = Some(now);
        self.expires_at = Some(expires_at);
        true
    }

    /// 检查是否已过期
    /// 非法存量有效期始终视为过期。
    pub fn is_expired(&self) -> bool {
        if self
            .duration_days
            .is_some_and(|days| duration_from_days(days).is_none())
        {
            return true;
        }
        self.expires_at
            .map(|exp| Utc::now() >= exp)
            .unwrap_or(false)
    }

    /// 检查是否为活跃状态（已激活且未过期）
    pub fn is_active(&self) -> bool {
        self.activated_at.is_some() && !self.is_expired()
    }
}

/// 生成 sk- 前缀的随机 API Key
fn generate_api_key() -> String {
    let id = uuid::Uuid::new_v4();
    format!("sk-{}", id.simple())
}

/// API Key 认证结果
pub enum ApiKeyAuthResult {
    /// 认证通过，携带 key ID 和名称（`Arc<str>` 零堆分配克隆）
    Valid {
        id: u32,
        name: Arc<str>,
        spending_limit: Option<f64>,
        limit_unit: Arc<str>,
        bound_credential_ids: Option<Vec<u64>>,
        bound_codex_ids: Option<Vec<u64>>,
    },
    /// Key 已被禁用
    Disabled,
    /// Key 已过期
    Expired,
    /// Key 不存在
    NotFound,
}

/// 热路径认证元数据缓存（零堆分配返回 `Arc<str>`）
struct CachedAuthMeta {
    name: Arc<str>,
    limit_unit: Arc<str>,
}

/// 带 O(1) 索引的内存 Key 集合（进程级随机 SipHash-1-3 抗碰撞 + 恒定时间二次核验）
struct KeyStore {
    keys: Vec<ApiKey>,
    meta: Vec<CachedAuthMeta>,
    hasher: RandomState,
    by_key_hash: HashMap<u64, usize>,
    hash_collisions: Vec<(u64, usize)>,
    by_id: HashMap<u32, usize>,
}

impl KeyStore {
    fn from_vec(keys: Vec<ApiKey>) -> Self {
        let mut store = Self {
            meta: Vec::with_capacity(keys.len()),
            hasher: RandomState::new(),
            by_key_hash: HashMap::with_capacity(keys.len()),
            hash_collisions: Vec::new(),
            by_id: HashMap::with_capacity(keys.len()),
            keys,
        };
        store.rebuild_indices();
        store
    }

    #[inline]
    fn hash_key(&self, key: &str) -> u64 {
        self.hasher.hash_one(key)
    }

    fn insert_key_hash(&mut self, h: u64, idx: usize) {
        if let std::collections::hash_map::Entry::Vacant(e) = self.by_key_hash.entry(h) {
            e.insert(idx);
        } else {
            self.hash_collisions.push((h, idx));
        }
    }

    fn rebuild_indices(&mut self) {
        self.by_key_hash.clear();
        self.hash_collisions.clear();
        self.by_id.clear();
        self.meta.clear();
        self.meta.reserve(self.keys.len());
        let hasher = &self.hasher;
        let by_key_hash = &mut self.by_key_hash;
        let hash_collisions = &mut self.hash_collisions;
        let by_id = &mut self.by_id;
        let meta = &mut self.meta;
        for (idx, k) in self.keys.iter().enumerate() {
            meta.push(CachedAuthMeta {
                name: Arc::from(k.name.as_str()),
                limit_unit: Arc::from(k.limit_unit.as_str()),
            });
            let h = hasher.hash_one(&k.key);
            if let std::collections::hash_map::Entry::Vacant(e) = by_key_hash.entry(h) {
                e.insert(idx);
            } else {
                hash_collisions.push((h, idx));
            }
            by_id.insert(k.id, idx);
        }
    }

    #[inline]
    fn find_by_key_with_meta(&self, key: &str) -> Option<(&ApiKey, &CachedAuthMeta)> {
        let h = self.hash_key(key);
        let &idx = self.by_key_hash.get(&h)?;
        let candidate = self.keys.get(idx)?;
        if constant_time_eq(&candidate.key, key) {
            return Some((candidate, &self.meta[idx]));
        }
        for &(ch, cidx) in &self.hash_collisions {
            if ch == h
                && let Some(other) = self.keys.get(cidx)
                && constant_time_eq(&other.key, key)
            {
                return Some((other, &self.meta[cidx]));
            }
        }
        None
    }

    #[inline]
    fn find_by_id(&self, id: u32) -> Option<&ApiKey> {
        let &idx = self.by_id.get(&id)?;
        self.keys.get(idx)
    }

    #[inline]
    fn refresh_meta_for_id(&mut self, id: u32) {
        if let Some(&idx) = self.by_id.get(&id) {
            let k = &self.keys[idx];
            self.meta[idx] = CachedAuthMeta {
                name: Arc::from(k.name.as_str()),
                limit_unit: Arc::from(k.limit_unit.as_str()),
            };
        }
    }

    fn push(&mut self, key: ApiKey) {
        let idx = self.keys.len();
        let h = self.hash_key(&key.key);
        self.meta.push(CachedAuthMeta {
            name: Arc::from(key.name.as_str()),
            limit_unit: Arc::from(key.limit_unit.as_str()),
        });
        self.insert_key_hash(h, idx);
        self.by_id.insert(key.id, idx);
        self.keys.push(key);
    }

    fn remove_by_id(&mut self, id: u32) -> bool {
        let len_before = self.keys.len();
        self.keys.retain(|k| k.id != id);
        if self.keys.len() < len_before {
            self.rebuild_indices();
            true
        } else {
            false
        }
    }
}

/// API Key 管理器（线程安全）
pub struct ApiKeyManager {
    store: RwLock<KeyStore>,
    file_path: PathBuf,
    /// 所有 key 变更和 ID 预留共用此锁，锁内记录已提交或从历史中恢复的最大 ID。
    save_lock: Mutex<u32>,
}

impl ApiKeyManager {
    /// 从文件加载，文件不存在则创建空列表
    pub fn load<P: AsRef<Path>>(path: P) -> anyhow::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let mut keys: Vec<ApiKey> = if path.exists() {
            let content = fs::read_to_string(&path)?;
            if content.trim().is_empty() {
                Vec::new()
            } else {
                serde_json::from_str(&content)?
            }
        } else {
            Vec::new()
        };

        let max_existing = keys.iter().map(|k| k.id).max().unwrap_or(0);
        let persisted = Self::load_id_counter_from_path(&path);
        let seed = max_existing.max(persisted);

        // 存量迁移：旧版本创建后从未使用过的「待激活」Key（duration_days 有值但
        // activated_at 为空）在此统一激活，从升级时刻起算有效期。
        let mut migrated = false;
        for key in keys.iter_mut() {
            if key.duration_days.is_some() && key.activated_at.is_none() && key.activate() {
                migrated = true;
            }
        }

        let manager = Self {
            store: RwLock::new(KeyStore::from_vec(keys)),
            file_path: path,
            save_lock: Mutex::new(seed),
        };

        // 无条件落盘，自愈缺失/损坏的计数器文件（存量部署首次运行即走此路径）
        manager.seed_id_counter_at_least(seed);

        // 迁移结果落盘；否则每次启动都按当时时间重算，待激活 Key 将永不过期
        if migrated {
            let _writer = manager.save_lock.lock();
            let store = manager.store.read();
            if let Err(e) = manager.save_snapshot(store.keys.iter()) {
                tracing::warn!("迁移待激活 API Key 失败: {}", e);
            }
        }

        Ok(manager)
    }

    /// ID 计数器文件路径（与 `api_keys.json` 同目录）
    fn id_counter_path_for(api_keys_path: &Path) -> Option<PathBuf> {
        api_keys_path
            .parent()
            .map(|d| d.join("api_key_id_counter.json"))
    }

    /// 读取历史最大 ID 计数器（静态版本，供 `load()` 在实例构造前调用）；
    /// 文件缺失或解析失败均返回 0
    fn load_id_counter_from_path(api_keys_path: &Path) -> u32 {
        let Some(path) = Self::id_counter_path_for(api_keys_path) else {
            return 0;
        };
        let Ok(content) = fs::read_to_string(&path) else {
            return 0;
        };
        #[derive(Deserialize)]
        struct IdCounterFile {
            #[serde(rename = "maxId")]
            max_id: u32,
        }
        serde_json::from_str::<IdCounterFile>(&content)
            .map(|c| c.max_id)
            .unwrap_or(0)
    }

    /// 调用方持有 save_lock，预留 ID 后才可发布新 Key，保证删除后重启也不复用。
    fn save_id_counter_at_least(&self, min_value: u32) -> std::io::Result<()> {
        let Some(path) = Self::id_counter_path_for(&self.file_path) else {
            return Ok(());
        };
        let target = Self::load_id_counter_from_path(&self.file_path).max(min_value);
        let json = serde_json::json!({ "maxId": target }).to_string();
        atomic_write(&path, json.as_bytes())
    }

    /// 用外部已知的历史最大 id 补齐计数器种子（只增不减）
    pub fn seed_id_counter_at_least(&self, min_id: u32) {
        let mut counter = self.save_lock.lock();
        *counter = (*counter).max(min_id);
        if let Err(e) = self.save_id_counter_at_least(*counter) {
            tracing::warn!("保存 API Key ID 计数器失败: {}", e);
        }
    }

    // 调用方持有 save_lock，只有整个候选快照写盘成功后才可发布到 store。
    fn save_snapshot<'a>(&self, keys: impl Iterator<Item = &'a ApiKey>) -> anyhow::Result<()> {
        let snapshot: Vec<_> = keys.collect();
        atomic_write(&self.file_path, &serde_json::to_vec_pretty(&snapshot)?)?;
        Ok(())
    }

    fn save_replacement(&self, store: &KeyStore, idx: usize, new: &ApiKey) -> anyhow::Result<()> {
        let keys = store.keys[..idx]
            .iter()
            .chain(std::iter::once(new))
            .chain(&store.keys[idx + 1..]);
        self.save_snapshot(keys)
    }

    /// 验证请求中的 key（O(1) 进程随机 SipHash 索引 + 恒定时间二次核验 + 零堆分配元数据）
    pub fn authenticate(&self, key: &str) -> ApiKeyAuthResult {
        let store = self.store.read();
        match store.find_by_key_with_meta(key) {
            Some((api_key, meta)) => {
                if !api_key.enabled {
                    ApiKeyAuthResult::Disabled
                } else if api_key.is_expired() {
                    ApiKeyAuthResult::Expired
                } else {
                    ApiKeyAuthResult::Valid {
                        id: api_key.id,
                        name: Arc::clone(&meta.name),
                        spending_limit: api_key.spending_limit,
                        limit_unit: Arc::clone(&meta.limit_unit),
                        bound_credential_ids: api_key.bound_credential_ids.clone(),
                        bound_codex_ids: api_key.bound_codex_ids.clone(),
                    }
                }
            }
            None => ApiKeyAuthResult::NotFound,
        }
    }

    /// 只读认证：只要 key 存在就放行（不检查过期/禁用/额度）
    /// 用于用户查询用量等只读场景
    pub fn authenticate_readonly(&self, key: &str) -> ApiKeyAuthResult {
        let store = self.store.read();
        match store.find_by_key_with_meta(key) {
            Some((api_key, meta)) => ApiKeyAuthResult::Valid {
                id: api_key.id,
                name: Arc::clone(&meta.name),
                spending_limit: api_key.spending_limit,
                limit_unit: Arc::clone(&meta.limit_unit),
                bound_credential_ids: api_key.bound_credential_ids.clone(),
                bound_codex_ids: api_key.bound_codex_ids.clone(),
            },
            None => ApiKeyAuthResult::NotFound,
        }
    }

    /// 按 ID 查询单条 Key（O(1)，避免 User 端调用 `list()` 克隆全体用户明文 Key）
    pub fn get_by_id(&self, id: u32) -> Option<ApiKey> {
        self.store.read().find_by_id(id).cloned()
    }

    /// 获取所有 key（克隆）
    pub fn list(&self) -> Vec<ApiKey> {
        self.store.read().keys.clone()
    }

    /// 创建新 key
    #[allow(clippy::too_many_arguments)]
    pub fn create(
        &self,
        name: String,
        expires_at: Option<DateTime<Utc>>,
        spending_limit: Option<f64>,
        limit_unit: Option<String>,
        duration_days: Option<f64>,
        bound_credential_ids: Option<Vec<u64>>,
        bound_codex_ids: Option<Vec<u64>>,
    ) -> anyhow::Result<ApiKey> {
        validate_api_key_params(duration_days, spending_limit, limit_unit.as_deref())?;
        validate_bindings(bound_credential_ids.as_deref(), bound_codex_ids.as_deref())?;
        let mut counter = self.save_lock.lock();
        let next_id = counter
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("API Key ID 已耗尽"))?;
        self.save_id_counter_at_least(next_id)?;
        let mut api_key = ApiKey::new(
            next_id,
            name,
            expires_at,
            spending_limit,
            limit_unit.unwrap_or_else(default_limit_unit),
            duration_days,
            bound_credential_ids,
        );
        api_key.bound_codex_ids = bound_codex_ids;
        let store = self.store.upgradable_read();
        self.save_snapshot(store.keys.iter().chain(std::iter::once(&api_key)))?;
        RwLockUpgradableReadGuard::upgrade(store).push(api_key.clone());
        *counter = next_id;
        Ok(api_key)
    }

    /// 更新 key（name, enabled, expires_at, spending_limit, limit_unit, duration_days）
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &self,
        id: u32,
        name: Option<String>,
        enabled: Option<bool>,
        expires_at: Option<Option<DateTime<Utc>>>,
        spending_limit: Option<Option<f64>>,
        limit_unit: Option<String>,
        duration_days: Option<Option<f64>>,
        bound_credential_ids: Option<Option<Vec<u64>>>,
        bound_codex_ids: Option<Option<Vec<u64>>>,
    ) -> anyhow::Result<Option<ApiKey>> {
        validate_api_key_params(
            duration_days.flatten(),
            spending_limit.flatten(),
            limit_unit.as_deref(),
        )?;
        let explicit_expires = expires_at.is_some();
        let _writer = self.save_lock.lock();
        let store = self.store.upgradable_read();
        let Some(&idx) = store.by_id.get(&id) else {
            return Ok(None);
        };
        let mut api_key = store.keys[idx].clone();
        let disabling_only =
            enabled == Some(false) && bound_credential_ids.is_none() && bound_codex_ids.is_none();
        if let Some(name) = name {
            api_key.name = name;
        }
        if let Some(enabled) = enabled {
            api_key.enabled = enabled;
        }
        if let Some(expires_at) = expires_at {
            api_key.expires_at = expires_at;
        }
        if let Some(spending_limit) = spending_limit {
            api_key.spending_limit = spending_limit;
        }
        if let Some(limit_unit) = limit_unit {
            api_key.limit_unit = limit_unit;
        }
        if let Some(duration_days) = duration_days {
            match duration_days {
                Some(new_days) => {
                    let extension = duration_from_days(new_days)
                        .ok_or_else(|| InvalidKeyParameters("durationDays 超出合法范围".into()))?;
                    // 仅启用中且未过期的 Key 增量续期；已禁用 Key 一律从当前时刻重算，
                    // 与前端 computeEditedExpiryPreview 的 activate_now 预览保持一致。
                    // is_active() 不校验 enabled，必须显式判断，否则禁用期间计时白跑。
                    if api_key.enabled && api_key.is_active() && api_key.expires_at.is_some() {
                        // 启用中且有到期时间：在当前到期时间上增量续期
                        let new_expires = api_key
                            .expires_at
                            .unwrap()
                            .checked_add_signed(extension)
                            .ok_or_else(|| {
                                InvalidKeyParameters("续期后的到期时间超出合法范围".into())
                            })?;
                        api_key.expires_at = Some(new_expires);
                        // 重算 duration_days 为从激活到新到期的总天数
                        let total_ms =
                            (new_expires - api_key.activated_at.unwrap()).num_milliseconds();
                        let total_days = total_ms as f64 / 86_400_000.0;
                        validate_api_key_params(Some(total_days), None, None)?;
                        api_key.duration_days = Some(total_days);
                    } else {
                        // 已过期 / 已禁用 / 生效中的永不过期 Key：从当前时刻起算新有效期
                        let now = Utc::now();
                        let new_expires = now
                            .checked_add_signed(extension)
                            .ok_or_else(|| InvalidKeyParameters("到期时间超出合法范围".into()))?;
                        api_key.duration_days = Some(new_days);
                        api_key.activated_at = Some(now);
                        api_key.expires_at = Some(new_expires);
                    }
                }
                None => {
                    // 切换为"永不过期"模式：若调用方未同时指定固定 expires_at，一并清除旧到期时间
                    api_key.duration_days = None;
                    api_key.activated_at = None;
                    if !explicit_expires {
                        api_key.expires_at = None;
                    }
                }
            }
        }
        if let Some(ids) = bound_credential_ids {
            api_key.bound_credential_ids = ids;
        }
        if let Some(ids) = bound_codex_ids {
            api_key.bound_codex_ids = ids;
        }
        if !disabling_only {
            validate_bindings(
                api_key.bound_credential_ids.as_deref(),
                api_key.bound_codex_ids.as_deref(),
            )?;
        }
        self.save_replacement(&store, idx, &api_key)?;
        let mut store = RwLockUpgradableReadGuard::upgrade(store);
        store.keys[idx] = api_key.clone();
        store.refresh_meta_for_id(id);
        Ok(Some(api_key))
    }

    /// 删除 key
    pub fn delete(&self, id: u32) -> anyhow::Result<bool> {
        let _writer = self.save_lock.lock();
        let store = self.store.upgradable_read();
        if !store.by_id.contains_key(&id) {
            return Ok(false);
        }
        self.save_snapshot(store.keys.iter().filter(|k| k.id != id))?;
        Ok(RwLockUpgradableReadGuard::upgrade(store).remove_by_id(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试专用临时目录：Drop 时清理，即使中途 assert! panic 也不残留
    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("k2cc_apikey_{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn keys_path(&self) -> PathBuf {
            self.0.join("api_keys.json")
        }

        fn counter_path(&self) -> PathBuf {
            self.0.join("api_key_id_counter.json")
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn create_key(mgr: &ApiKeyManager, name: &str) -> ApiKey {
        mgr.create(name.to_string(), None, None, None, None, None, None)
            .unwrap()
    }

    #[test]
    fn write_failure_preserves_keys_auth_indices_and_renewal_baseline() {
        let dir = TempDirGuard::new();
        let path = dir.keys_path();
        let mgr = ApiKeyManager::load(&path).unwrap();
        let key = mgr
            .create("active".into(), None, None, None, Some(1.0), None, None)
            .unwrap();
        let original_expiry = mgr.get_by_id(key.id).unwrap().expires_at.unwrap();
        let renew = || {
            mgr.update(
                key.id,
                Some("renewed".into()),
                None,
                None,
                None,
                None,
                Some(Some(2.0)),
                None,
                None,
            )
        };

        // rename cannot replace a directory with the candidate file.
        fs::rename(&path, dir.0.join("previous")).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(
            mgr.create("failed".into(), None, None, None, None, None, None)
                .is_err()
        );
        assert_eq!(*mgr.save_lock.lock(), key.id);
        assert!(renew().is_err());
        assert!(mgr.delete(key.id).is_err());
        {
            let store = mgr.store.read();
            assert_eq!(store.keys.len(), 1);
            assert_eq!(store.by_id.len(), 1);
            assert_eq!(store.by_key_hash.len() + store.hash_collisions.len(), 1);
        }
        assert_eq!(
            mgr.get_by_id(key.id).unwrap().expires_at,
            Some(original_expiry)
        );
        assert!(
            matches!(mgr.authenticate(&key.key), ApiKeyAuthResult::Valid { name, .. } if &*name == "active")
        );

        fs::remove_dir(&path).unwrap();
        let renewed = renew().unwrap().unwrap();
        assert_eq!(
            renewed.expires_at.unwrap(),
            original_expiry + chrono::Duration::days(2)
        );
        assert!(mgr.delete(key.id).unwrap());
        assert!(matches!(
            mgr.authenticate(&key.key),
            ApiKeyAuthResult::NotFound
        ));
        assert!(ApiKeyManager::load(&path).unwrap().list().is_empty());
    }

    #[test]
    fn test_create_never_reuses_deleted_id_within_same_process() {
        let dir = TempDirGuard::new();
        let mgr = ApiKeyManager::load(dir.keys_path()).unwrap();

        assert_eq!(create_key(&mgr, "k1").id, 1);
        assert_eq!(create_key(&mgr, "k2").id, 2);
        assert!(mgr.delete(2).unwrap());

        assert_eq!(create_key(&mgr, "k3").id, 3);
    }

    #[test]
    fn test_create_never_reuses_deleted_id_after_restart() {
        let dir = TempDirGuard::new();
        {
            let mgr = ApiKeyManager::load(dir.keys_path()).unwrap();
            create_key(&mgr, "k1");
            create_key(&mgr, "k2");
            assert!(mgr.delete(2).unwrap());
        }

        let mgr = ApiKeyManager::load(dir.keys_path()).unwrap();
        assert_eq!(mgr.list().len(), 1);
        assert_eq!(create_key(&mgr, "k3").id, 3);
    }

    #[test]
    fn test_seed_from_usage_history_prevents_first_run_reuse() {
        let dir = TempDirGuard::new();

        let mgr = ApiKeyManager::load(dir.keys_path()).unwrap();
        create_key(&mgr, "k1");
        drop(mgr);
        std::fs::remove_file(dir.counter_path()).unwrap();

        let mgr = ApiKeyManager::load(dir.keys_path()).unwrap();
        mgr.seed_id_counter_at_least(5);

        assert_eq!(create_key(&mgr, "k2").id, 6);
    }

    #[test]
    fn test_concurrent_creates_allocate_unique_ids() {
        let dir = TempDirGuard::new();
        let mgr = std::sync::Arc::new(ApiKeyManager::load(dir.keys_path()).unwrap());

        let handles: Vec<_> = (0..20)
            .map(|_| {
                let m = mgr.clone();
                std::thread::spawn(move || create_key(&m, "new").id)
            })
            .collect();

        let mut ids: Vec<u32> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let total = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), total, "并发分配出现重复 id");
        assert!(ids.iter().all(|&id| id > 0), "id 0 保留给主密钥");
    }

    #[test]
    fn test_update_duration_on_never_expiring_key_activates_immediately() {
        let dir = TempDirGuard::new();
        let mgr = ApiKeyManager::load(dir.keys_path()).unwrap();
        let key = create_key(&mgr, "k1");
        assert!(key.activated_at.is_none());
        assert!(key.duration_days.is_none());

        let before = Utc::now();
        let updated = mgr
            .update(
                key.id,
                None,
                None,
                None,
                None,
                None,
                Some(Some(7.0)),
                None,
                None,
            )
            .unwrap()
            .unwrap();
        let after = Utc::now();

        assert!(updated.activated_at.is_some(), "应立即激活而非回到待激活");
        assert!(updated.is_active(), "应为活跃状态");
        let expires = updated.expires_at.unwrap();
        let expected_lo = before + chrono::Duration::milliseconds((7.0 * 86_400_000.0) as i64);
        let expected_hi = after + chrono::Duration::milliseconds((7.0 * 86_400_000.0) as i64);
        assert!(expires >= expected_lo && expires <= expected_hi);
    }

    /// 禁用中的 key 设置有效期也立即激活（不再保留懒激活语义）
    #[test]
    fn test_update_duration_on_disabled_key_activates_immediately() {
        let dir = TempDirGuard::new();
        let mgr = ApiKeyManager::load(dir.keys_path()).unwrap();
        let key = create_key(&mgr, "k1");
        let disabled = mgr
            .update(
                key.id,
                None,
                Some(false),
                None,
                None,
                None,
                None,
                None,
                None,
            )
            .unwrap()
            .unwrap();
        assert!(disabled.activated_at.is_none());

        let before = Utc::now();
        let updated = mgr
            .update(
                key.id,
                None,
                None,
                None,
                None,
                None,
                Some(Some(7.0)),
                None,
                None,
            )
            .unwrap()
            .unwrap();
        let after = Utc::now();

        assert_eq!(updated.duration_days, Some(7.0));
        assert!(
            updated.activated_at.is_some(),
            "禁用 key 设有效期也应立即激活"
        );
        let expires = updated.expires_at.unwrap();
        let expected_lo = before + chrono::Duration::milliseconds((7.0 * 86_400_000.0) as i64);
        let expected_hi = after + chrono::Duration::milliseconds((7.0 * 86_400_000.0) as i64);
        assert!(expires >= expected_lo && expires <= expected_hi);
    }

    /// 回归测试：已禁用但未过期的 Key 续期不得在原到期时间上累加，
    /// 否则与前端 activate_now 预览（从保存时刻起算）矛盾
    #[test]
    fn test_update_duration_on_disabled_unexpired_key_starts_from_now() {
        let dir = TempDirGuard::new();
        let mgr = ApiKeyManager::load(dir.keys_path()).unwrap();
        // 创建 7 天有效期的 Key（创建即激活，expires_at = now + 7d）
        let key = mgr
            .create("k1".to_string(), None, None, None, Some(7.0), None, None)
            .unwrap();
        assert!(key.activated_at.is_some() && key.expires_at.is_some());
        // 禁用（此时仍在有效期内）
        let disabled = mgr
            .update(
                key.id,
                None,
                Some(false),
                None,
                None,
                None,
                None,
                None,
                None,
            )
            .unwrap()
            .unwrap();
        assert!(
            !disabled.enabled && !disabled.is_expired(),
            "应为禁用未过期状态"
        );

        let before = Utc::now();
        let updated = mgr
            .update(
                key.id,
                None,
                None,
                None,
                None,
                None,
                Some(Some(30.0)),
                None,
                None,
            )
            .unwrap()
            .unwrap();
        let after = Utc::now();

        // 应从 now 起算 30 天，而非原到期时间 + 30 天
        let expires = updated.expires_at.unwrap();
        let expected_lo = before + chrono::Duration::milliseconds((30.0 * 86_400_000.0) as i64);
        let expected_hi = after + chrono::Duration::milliseconds((30.0 * 86_400_000.0) as i64);
        assert!(
            expires >= expected_lo && expires <= expected_hi,
            "禁用 Key 续期应从当前时刻起算，实际 {:?}",
            expires
        );
    }

    /// 创建带有效期的 key 时立即激活，不再停靠待激活状态
    #[test]
    fn test_create_with_duration_activates_immediately() {
        let dir = TempDirGuard::new();
        let mgr = ApiKeyManager::load(dir.keys_path()).unwrap();

        let before = Utc::now();
        let key = mgr
            .create("k1".to_string(), None, None, None, Some(3.0), None, None)
            .unwrap();
        let after = Utc::now();

        assert!(key.activated_at.is_some(), "创建即激活");
        assert!(key.is_active(), "应为活跃状态");
        let expires = key.expires_at.unwrap();
        let expected_lo = before + chrono::Duration::milliseconds((3.0 * 86_400_000.0) as i64);
        let expected_hi = after + chrono::Duration::milliseconds((3.0 * 86_400_000.0) as i64);
        assert!(expires >= expected_lo && expires <= expected_hi);
    }

    /// 永不过期的 key（无 duration_days）创建时不写入 activated_at
    #[test]
    fn test_create_without_duration_stays_never_expiring() {
        let dir = TempDirGuard::new();
        let mgr = ApiKeyManager::load(dir.keys_path()).unwrap();
        let key = create_key(&mgr, "k1");

        assert!(key.activated_at.is_none());
        assert!(key.duration_days.is_none());
        assert!(key.expires_at.is_none());
        assert!(!key.is_expired());
    }

    /// 存量迁移：加载时把历史遗留的「待激活」key 统一激活并落盘
    #[test]
    fn test_load_migrates_legacy_pending_keys() {
        let dir = TempDirGuard::new();
        let path = dir.keys_path();
        let legacy = serde_json::json!([{
            "id": 7,
            "key": "sk-legacypending",
            "name": "legacy",
            "enabled": true,
            "createdAt": "2026-01-01T00:00:00Z",
            "durationDays": 5.0
        }]);
        std::fs::write(&path, serde_json::to_string(&legacy).unwrap()).unwrap();

        let before = Utc::now();
        let mgr = ApiKeyManager::load(&path).unwrap();
        let after = Utc::now();

        let keys = mgr.list();
        assert_eq!(keys.len(), 1);
        let key = &keys[0];
        assert!(key.activated_at.is_some(), "迁移后应已激活");
        let activated = key.activated_at.unwrap();
        assert!(
            activated >= before && activated <= after,
            "应从升级时刻起算"
        );
        let expires = key.expires_at.unwrap();
        let expected_lo = before + chrono::Duration::milliseconds((5.0 * 86_400_000.0) as i64);
        let expected_hi = after + chrono::Duration::milliseconds((5.0 * 86_400_000.0) as i64);
        assert!(expires >= expected_lo && expires <= expected_hi);

        // 迁移结果已落盘：重新加载不应再按新时刻重算
        let reloaded = ApiKeyManager::load(&path).unwrap();
        assert_eq!(
            reloaded.list()[0].activated_at.unwrap(),
            activated,
            "迁移结果必须持久化，否则每次启动都续期"
        );
    }

    #[test]
    fn invalid_stored_duration_is_expired_before_first_use() {
        let mut key = ApiKey::new(1, "legacy".into(), None, None, "usd".into(), None, None);
        for days in [
            0.0,
            -1.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::MAX,
        ] {
            key.duration_days = Some(days);
            assert!(key.is_expired(), "{days}");
        }
    }

    #[test]
    fn bindings_reject_mixed_create_and_partial_update() {
        let dir = TempDirGuard::new();
        let mgr = ApiKeyManager::load(dir.keys_path()).unwrap();
        let mixed = mgr.create(
            "bad".into(),
            None,
            None,
            None,
            None,
            Some(vec![1]),
            Some(vec![1]),
        );
        assert!(mixed.unwrap_err().is::<InvalidKeyParameters>());
        assert!(mgr.list().is_empty());
        let key = mgr
            .create("k".into(), None, None, None, None, Some(vec![1, 2]), None)
            .unwrap();
        let update =
            |kiro, codex| mgr.update(key.id, None, None, None, None, None, None, kiro, codex);
        assert!(update(None, Some(Some(vec![1]))).is_err());
        assert_eq!(mgr.get_by_id(key.id).unwrap().bound_codex_ids, None);
        update(Some(None), Some(Some(vec![1, 2]))).unwrap();
        assert!(update(Some(Some(vec![2])), None).is_err());
        let saved = ApiKeyManager::load(dir.keys_path())
            .unwrap()
            .get_by_id(key.id)
            .unwrap();
        assert_eq!(saved.bound_credential_ids, None);
        assert_eq!(saved.bound_codex_ids, Some(vec![1, 2]));
        update(Some(Some(vec![1])), Some(None)).unwrap();
    }

    #[test]
    fn bound_codex_ids_roundtrip_through_create_update_and_auth() {
        let dir = TempDirGuard::new();
        let mgr = ApiKeyManager::load(dir.keys_path()).unwrap();
        let key = mgr
            .create("c".into(), None, None, None, None, None, Some(vec![3, 5]))
            .unwrap();
        let bound = |k: &str| match mgr.authenticate(k) {
            ApiKeyAuthResult::Valid {
                bound_codex_ids, ..
            } => bound_codex_ids,
            _ => panic!("认证应通过"),
        };
        assert_eq!(bound(&key.key), Some(vec![3, 5]));
        // 未传字段不改动绑定
        mgr.update(
            key.id,
            Some("c2".into()),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(bound(&key.key), Some(vec![3, 5]));
        // null 清除绑定
        mgr.update(key.id, None, None, None, None, None, None, None, Some(None))
            .unwrap();
        assert_eq!(bound(&key.key), None);
        // 落盘后重新加载仍保留
        mgr.update(
            key.id,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(Some(vec![9])),
        )
        .unwrap();
        let reloaded = ApiKeyManager::load(dir.keys_path()).unwrap();
        assert_eq!(
            reloaded.get_by_id(key.id).unwrap().bound_codex_ids,
            Some(vec![9])
        );
    }

    #[test]
    fn test_extreme_duration_days_rejected_without_panic() {
        let dir = TempDirGuard::new();
        let mgr = ApiKeyManager::load(dir.keys_path()).unwrap();
        assert!(
            mgr.create("bad1".into(), None, None, None, Some(1e12), None, None)
                .is_err()
        );
        assert!(
            mgr.create(
                "bad2".into(),
                None,
                None,
                None,
                Some(f64::INFINITY),
                None,
                None
            )
            .is_err()
        );
        assert!(
            mgr.create("bad3".into(), None, None, None, Some(-1.0), None, None)
                .is_err()
        );
        assert!(
            mgr.create("bad4".into(), None, Some(-5.0), None, None, None, None)
                .is_err()
        );
    }

    #[test]
    fn test_switch_to_never_expiring_clears_expires_at() {
        let dir = TempDirGuard::new();
        let mgr = ApiKeyManager::load(dir.keys_path()).unwrap();
        let key = create_key(&mgr, "k1");
        let active = mgr
            .update(
                key.id,
                None,
                None,
                None,
                None,
                None,
                Some(Some(7.0)),
                None,
                None,
            )
            .unwrap()
            .unwrap();
        assert!(active.expires_at.is_some());

        let never = mgr
            .update(key.id, None, None, None, None, None, Some(None), None, None)
            .unwrap()
            .unwrap();
        assert!(never.duration_days.is_none());
        assert!(never.activated_at.is_none());
        assert!(
            never.expires_at.is_none(),
            "切换永不过期必须同步清除旧 expires_at"
        );
    }
}
