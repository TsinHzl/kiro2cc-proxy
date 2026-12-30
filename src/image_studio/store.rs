// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 生图工作台存储：模板与任务 JSON 原子落盘、独立计数器文件防 ID 复用、图片文件管理与启动自愈。
//!
//! 一致性模型：所有变更先在锁内构造新快照并 `atomic_write` 落盘 JSON，成功后才替换内存索引；
//! 失败终态写盘失败时暂存于内存，恢复新任务准入前先补写；计数器允许跳号但不复用。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::common::fs::atomic_write;

use super::model::{
    ImageAsset, ImageJob, ImageJobStatus, MAX_JOBS_RETAINED, NormalizedTemplateInput,
    PromptTemplate, split_size_alias,
};

#[derive(Debug)]
pub(crate) enum StoreError {
    Conflict(&'static str),
    QueueFull(&'static str),
    Io(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflict(m) => write!(f, "{m}"),
            Self::QueueFull(m) => write!(f, "{m}"),
            Self::Io(m) => write!(f, "存储读写失败: {m}"),
        }
    }
}

impl std::error::Error for StoreError {}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TemplatesFile {
    next_template_id: u64,
    templates: Vec<PromptTemplate>,
}

mod deletion;
use deletion::PendingDeletes;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct JobsFile {
    next_job_id: u64,
    jobs: Vec<ImageJob>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pending_deletes: PendingDeletes,
}

struct InnerState {
    templates: HashMap<u64, PromptTemplate>,
    next_template_id: u64,
    jobs: HashMap<u64, ImageJob>,
    next_job_id: u64,
    pending_failure: bool,
    pending_deletes: PendingDeletes,
    /// asset_id -> 所属 job_id
    assets_index: HashMap<String, u64>,
}

pub(crate) struct ImageStudioStore {
    assets_dir: PathBuf,
    templates_path: PathBuf,
    templates_counter_path: PathBuf,
    jobs_path: PathBuf,
    jobs_counter_path: PathBuf,
    inner: Mutex<InnerState>,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn read_counter(path: &Path) -> u64 {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

fn write_counter(path: &Path, value: u64) -> Result<(), StoreError> {
    atomic_write(path, value.to_string().as_bytes()).map_err(|e| StoreError::Io(e.to_string()))
}

fn load_templates(path: &Path) -> Result<Option<TemplatesFile>, StoreError> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(StoreError::Io(format!("读取 templates.json 失败: {e}"))),
    };
    if bytes.iter().all(|b| b.is_ascii_whitespace()) {
        return Err(StoreError::Io("模板文件为空，已保留原文件".into()));
    }
    match serde_json::from_slice(&bytes) {
        Ok(v) => Ok(Some(v)),
        Err(_) => {
            let backup = path.with_extension(format!("corrupt-{}.json", uuid::Uuid::new_v4()));
            fs::rename(path, &backup)
                .map_err(|e| StoreError::Io(format!("备份损坏模板失败: {e}")))?;
            tracing::error!("模板解析失败，原文件已备份至 {}", backup.display());
            Ok(None)
        }
    }
}

fn image_extension(mime: &str) -> Option<&'static str> {
    match mime {
        "image/png" => Some("png"),
        "image/jpeg" => Some("jpg"),
        "image/webp" => Some("webp"),
        "image/gif" => Some("gif"),
        _ => None,
    }
}

fn asset_filename(asset: &ImageAsset) -> Option<String> {
    let id = uuid::Uuid::parse_str(&asset.id).ok()?;
    let ext = image_extension(&asset.mime_type)?;
    (id.to_string() == asset.id).then(|| format!("{id}.{ext}"))
}

fn check_assets_dir(dir: &Path) -> std::io::Result<()> {
    if !fs::symlink_metadata(dir)?.is_dir() {
        return Err(std::io::Error::other("图片目录不是普通目录"));
    }
    Ok(())
}

fn validate_index(file: &JobsFile, assets: &Path) -> Result<(), StoreError> {
    let mut jobs = HashSet::new();
    let mut ids = HashSet::new();
    for job in &file.jobs {
        if !jobs.insert(job.id) {
            return Err(StoreError::Io("任务编号重复，已停止恢复".into()));
        }
        for asset in &job.assets {
            if asset.job_id != job.id
                || !ids.insert(&asset.id)
                || asset_filename(asset).as_ref() != Some(&asset.filename)
            {
                return Err(StoreError::Io("图片索引不一致，已停止恢复".into()));
            }
            match fs::symlink_metadata(assets.join(&asset.filename)) {
                Ok(meta) if meta.is_file() => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err(StoreError::Io("图片不是可访问的普通文件".into())),
            }
        }
    }
    deletion::validate_pending(file, &jobs, &ids)
}

// 任务索引是判定孤儿图片的唯一依据，不能把读取或解析失败当作空库。
fn load_jobs(path: &Path, assets: &Path) -> Result<Option<JobsFile>, StoreError> {
    let io = |e: std::io::Error| StoreError::Io(e.to_string());
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if fs::read_dir(assets)
                .map_err(io)?
                .next()
                .transpose()
                .map_err(io)?
                .is_some()
            {
                return Err(StoreError::Io(
                    "图片目录非空，缺少 jobs.json，已停止清理".into(),
                ));
            }
            return Ok(None);
        }
        Err(e) => return Err(StoreError::Io(format!("读取 jobs.json 失败: {e}"))),
    };
    let file = serde_json::from_slice(&bytes)
        .map_err(|e| StoreError::Io(format!("任务索引 jobs.json 无效，已保留原文件和图片: {e}")))?;
    validate_index(&file, assets)?;
    Ok(Some(file))
}

impl ImageStudioStore {
    pub(crate) fn load(dir: impl AsRef<Path>) -> Result<Self, StoreError> {
        let dir = dir.as_ref().to_path_buf();
        let assets_dir = dir.join("assets");
        fs::create_dir_all(&assets_dir).map_err(|e| StoreError::Io(e.to_string()))?;
        check_assets_dir(&assets_dir).map_err(|e| StoreError::Io(e.to_string()))?;

        let templates_path = dir.join("templates.json");
        let templates_counter_path = dir.join("templates.counter");
        let jobs_path = dir.join("jobs.json");
        let jobs_counter_path = dir.join("jobs.counter");

        let jobs_file = load_jobs(&jobs_path, &assets_dir)?;
        let tpl_file = load_templates(&templates_path)?;

        let mut templates: HashMap<u64, PromptTemplate> = HashMap::new();
        let mut next_template_id = 1u64;
        if let Some(f) = tpl_file {
            next_template_id = next_template_id.max(f.next_template_id);
            for t in f.templates {
                next_template_id = next_template_id.max(t.id.saturating_add(1));
                templates.insert(t.id, t);
            }
        }
        next_template_id = next_template_id
            .max(read_counter(&templates_counter_path))
            .max(1);

        let mut jobs: HashMap<u64, ImageJob> = HashMap::new();
        let mut next_job_id = 1u64;
        let jobs_path_present = jobs_file.is_some();
        let mut pending_deletes = PendingDeletes::new();
        if let Some(f) = jobs_file {
            pending_deletes = f.pending_deletes;
            next_job_id = next_job_id.max(f.next_job_id);
            for j in f.jobs {
                next_job_id = next_job_id.max(j.id.saturating_add(1));
                jobs.insert(j.id, j);
            }
        }
        next_job_id = next_job_id.max(read_counter(&jobs_counter_path)).max(1);

        let store = Self {
            assets_dir,
            templates_path,
            templates_counter_path,
            jobs_path,
            jobs_counter_path,
            inner: Mutex::new(InnerState {
                templates,
                next_template_id,
                jobs,
                next_job_id,
                pending_failure: false,
                pending_deletes,
                assets_index: HashMap::new(),
            }),
        };

        write_counter(&store.templates_counter_path, next_template_id)
            .map_err(|e| StoreError::Io(e.to_string()))?;
        write_counter(&store.jobs_counter_path, next_job_id)
            .map_err(|e| StoreError::Io(e.to_string()))?;

        // 启动恢复：上次进程退出遗留的 queued/running 全部标记失败
        {
            let mut inner = store.inner.lock();
            let interrupted_ids: Vec<u64> = inner
                .jobs
                .values()
                .filter(|j| matches!(j.status, ImageJobStatus::Queued | ImageJobStatus::Running))
                .map(|j| j.id)
                .collect();
            if !interrupted_ids.is_empty() {
                let now = now_ms();
                let mut snapshot: Vec<ImageJob> = inner.jobs.values().cloned().collect();
                for job in &mut snapshot {
                    if interrupted_ids.contains(&job.id) {
                        job.status = ImageJobStatus::Failed;
                        job.error_message = "服务重启导致任务中断".to_string();
                        job.completed_at = Some(now);
                        if job.started_at.is_none() {
                            job.started_at = Some(now);
                        }
                    }
                }
                store
                    .persist_jobs(next_job_id, &snapshot, &inner.pending_deletes)
                    .map_err(|e| StoreError::Io(e.to_string()))?;
                inner.jobs = snapshot.into_iter().map(|j| (j.id, j)).collect();
                store.rebuild_asset_index_locked(&mut inner);
            } else {
                store.rebuild_asset_index_locked(&mut inner);
            }
        }

        if jobs_path_present {
            let mut inner = store.inner.lock();
            store.retry_pending(&mut inner);
            store.cleanup_orphan_asset_files(&inner);
        }
        Ok(store)
    }

    fn cleanup_orphan_asset_files(&self, inner: &InnerState) {
        let entries = match fs::read_dir(&self.assets_dir) {
            Ok(entries) => entries,
            Err(e) => {
                tracing::warn!("读取图片目录失败，跳过孤儿清理: {e}");
                return;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    tracing::warn!("读取图片目录条目失败，已跳过: {e}");
                    continue;
                }
            };
            let path = entry.path();
            if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some((id, ext)) = name.rsplit_once('.') else {
                continue;
            };
            if !deletion::valid_image_name(id, ext) {
                continue;
            }
            if !inner.assets_index.contains_key(id)
                && let Err(e) = fs::remove_file(&path)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!("清理孤儿图片文件 {} 失败: {}", path.display(), e);
            }
        }
    }

    fn rebuild_asset_index_locked(&self, inner: &mut InnerState) {
        inner.assets_index.clear();
        for job in inner.jobs.values() {
            for asset in &job.assets {
                inner.assets_index.insert(asset.id.clone(), job.id);
            }
        }
    }

    fn persist_templates(
        &self,
        next_id: u64,
        map: &HashMap<u64, PromptTemplate>,
    ) -> Result<(), StoreError> {
        let mut list: Vec<PromptTemplate> = map.values().cloned().collect();
        list.sort_by_key(|item| std::cmp::Reverse(item.id));
        let file = TemplatesFile {
            next_template_id: next_id,
            templates: list,
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(|e| StoreError::Io(e.to_string()))?;
        atomic_write(&self.templates_path, &bytes).map_err(|e| StoreError::Io(e.to_string()))
    }

    fn persist_jobs(
        &self,
        next_id: u64,
        jobs: &[ImageJob],
        pending: &PendingDeletes,
    ) -> Result<(), StoreError> {
        let mut list: Vec<ImageJob> = jobs.to_vec();
        list.sort_by_key(|item| std::cmp::Reverse(item.id));
        let file = JobsFile {
            next_job_id: next_id,
            jobs: list,
            pending_deletes: pending.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(|e| StoreError::Io(e.to_string()))?;
        atomic_write(&self.jobs_path, &bytes).map_err(|e| StoreError::Io(e.to_string()))
    }

    /// 先写 `.counter` 再发放 ID，保证崩溃或 JSON 损坏后 ID 也不复用。
    fn alloc_job_id_locked(&self, inner: &mut InnerState) -> Result<u64, StoreError> {
        let max_existing = inner
            .jobs
            .keys()
            .copied()
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let next = inner
            .next_job_id
            .max(max_existing)
            .max(read_counter(&self.jobs_counter_path))
            .max(1);
        write_counter(&self.jobs_counter_path, next.saturating_add(1))?;
        inner.next_job_id = next.saturating_add(1);
        Ok(next)
    }

    fn alloc_template_id_locked(&self, inner: &mut InnerState) -> Result<u64, StoreError> {
        let max_existing = inner
            .templates
            .keys()
            .copied()
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let next = inner
            .next_template_id
            .max(max_existing)
            .max(read_counter(&self.templates_counter_path))
            .max(1);
        write_counter(&self.templates_counter_path, next.saturating_add(1))?;
        inner.next_template_id = next.saturating_add(1);
        Ok(next)
    }

    // ===== 模板 =====

    pub(crate) fn list_templates(&self) -> Vec<PromptTemplate> {
        let inner = self.inner.lock();
        let mut list: Vec<PromptTemplate> = inner.templates.values().cloned().collect();
        list.sort_by(|a, b| {
            b.favorite
                .cmp(&a.favorite)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| b.id.cmp(&a.id))
        });
        list
    }

    #[cfg(test)]
    pub(crate) fn get_template(&self, id: u64) -> Option<PromptTemplate> {
        self.inner.lock().templates.get(&id).cloned()
    }

    pub(crate) fn create_template(
        &self,
        input: NormalizedTemplateInput,
    ) -> Result<PromptTemplate, StoreError> {
        let mut inner = self.inner.lock();
        let id = self.alloc_template_id_locked(&mut inner)?;
        let now = now_ms();
        let tpl = PromptTemplate {
            id,
            name: input.name,
            prompt: input.prompt,
            model: input.model,
            size: input.size,
            quality: input.quality,
            output_format: input.output_format,
            background: input.background,
            style: input.style,
            tags: input.tags,
            favorite: input.favorite,
            usage_count: 0,
            last_used_at: None,
            created_at: now,
            updated_at: now,
        };
        let mut candidate = inner.templates.clone();
        candidate.insert(id, tpl.clone());
        self.persist_templates(inner.next_template_id, &candidate)?;
        inner.templates = candidate;
        Ok(tpl)
    }

    pub(crate) fn update_template(
        &self,
        id: u64,
        input: NormalizedTemplateInput,
    ) -> Result<Option<PromptTemplate>, StoreError> {
        let mut inner = self.inner.lock();
        let Some(existing) = inner.templates.get(&id).cloned() else {
            return Ok(None);
        };
        let updated = PromptTemplate {
            id,
            name: input.name,
            prompt: input.prompt,
            model: input.model,
            size: input.size,
            quality: input.quality,
            output_format: input.output_format,
            background: input.background,
            style: input.style,
            tags: input.tags,
            favorite: input.favorite,
            usage_count: existing.usage_count,
            last_used_at: existing.last_used_at,
            created_at: existing.created_at,
            updated_at: now_ms(),
        };
        let mut candidate = inner.templates.clone();
        candidate.insert(id, updated.clone());
        self.persist_templates(inner.next_template_id, &candidate)?;
        inner.templates = candidate;
        Ok(Some(updated))
    }

    pub(crate) fn set_favorite(
        &self,
        id: u64,
        favorite: bool,
    ) -> Result<Option<PromptTemplate>, StoreError> {
        let mut inner = self.inner.lock();
        let Some(mut updated) = inner.templates.get(&id).cloned() else {
            return Ok(None);
        };
        if updated.favorite != favorite {
            updated.favorite = favorite;
            updated.updated_at = now_ms();
            let mut candidate = inner.templates.clone();
            candidate.insert(id, updated.clone());
            self.persist_templates(inner.next_template_id, &candidate)?;
            inner.templates = candidate;
        }
        Ok(Some(updated))
    }

    pub(crate) fn delete_template(&self, id: u64) -> Result<bool, StoreError> {
        let mut inner = self.inner.lock();
        if !inner.templates.contains_key(&id) {
            return Ok(false);
        }
        let mut candidate = inner.templates.clone();
        candidate.remove(&id);
        self.persist_templates(inner.next_template_id, &candidate)?;
        inner.templates = candidate;
        Ok(true)
    }

    /// 任务创建成功后自增模板使用次数（不刷新 updated_at 以免打乱「最近更新」排序）。
    pub(crate) fn increment_template_usage(&self, id: u64) {
        let mut inner = self.inner.lock();
        let Some(existing) = inner.templates.get(&id).cloned() else {
            return;
        };
        let mut updated = existing;
        updated.usage_count = updated.usage_count.saturating_add(1);
        updated.last_used_at = Some(now_ms());
        let mut candidate = inner.templates.clone();
        candidate.insert(id, updated);
        if let Err(e) = self.persist_templates(inner.next_template_id, &candidate) {
            tracing::warn!("更新模板 {} 使用次数落盘失败: {}", id, e);
            return;
        }
        inner.templates = candidate;
    }

    // ===== 任务 =====

    fn count_inflight_locked(inner: &InnerState) -> usize {
        inner
            .jobs
            .values()
            .filter(|j| matches!(j.status, ImageJobStatus::Queued | ImageJobStatus::Running))
            .count()
    }

    /// 原子检查在途任务数上限后插入 queued 任务；超出返回 `StoreError::QueueFull`。
    /// 超过保留上限时淘汰最旧的非进行中任务并清理其图片文件。
    pub(crate) fn create_job_if_below_limit(
        &self,
        limit: usize,
        mut job: ImageJob,
    ) -> Result<ImageJob, StoreError> {
        let mut inner = self.inner.lock();
        if inner.pending_failure {
            let jobs: Vec<_> = inner.jobs.values().cloned().collect();
            self.persist_jobs(inner.next_job_id, &jobs, &inner.pending_deletes)?;
            inner.pending_failure = false;
        }
        let inflight = Self::count_inflight_locked(&inner);
        if inflight >= limit {
            return Err(StoreError::QueueFull("生成任务队列已满，请稍后再试"));
        }
        job.id = self.alloc_job_id_locked(&mut inner)?;

        let mut snapshot: Vec<ImageJob> = inner.jobs.values().cloned().collect();
        // 总数包含现有在途任务及即将插入的新任务。
        snapshot.sort_by_key(|item| std::cmp::Reverse(item.id));
        let mut evicted: Vec<ImageJob> = Vec::new();
        let keep_non_inflight = MAX_JOBS_RETAINED.saturating_sub(inflight + 1);
        let mut non_inflight_seen = 0usize;
        snapshot.retain(|j| {
            if matches!(j.status, ImageJobStatus::Queued | ImageJobStatus::Running) {
                return true;
            }
            non_inflight_seen += 1;
            if non_inflight_seen <= keep_non_inflight {
                true
            } else {
                evicted.push(j.clone());
                false
            }
        });
        snapshot.push(job.clone());

        let mut pending = inner.pending_deletes.clone();
        for ev in &evicted {
            if !ev.assets.is_empty() {
                pending.insert(ev.id.to_string(), deletion::filenames(&ev.assets)?);
            }
        }
        self.commit_removal(&mut inner, snapshot, pending)?;
        if !evicted.is_empty() {
            self.retry_pending(&mut inner);
        }
        Ok(job)
    }

    fn update_job<F>(&self, id: u64, f: F) -> Result<Option<ImageJob>, StoreError>
    where
        F: FnOnce(&mut ImageJob),
    {
        let mut inner = self.inner.lock();
        let Some(existing) = inner.jobs.get(&id).cloned() else {
            return Ok(None);
        };
        let mut updated = existing;
        f(&mut updated);
        let mut snapshot: Vec<ImageJob> = inner.jobs.values().cloned().collect();
        for item in &mut snapshot {
            if item.id == id {
                *item = updated.clone();
            }
        }
        if let Err(error) = self.persist_jobs(inner.next_job_id, &snapshot, &inner.pending_deletes)
        {
            if updated.status == ImageJobStatus::Failed {
                inner.jobs.insert(id, updated);
                inner.pending_failure = true;
            }
            return Err(error);
        }
        inner.pending_failure = false;
        inner.jobs = snapshot.into_iter().map(|j| (j.id, j)).collect();
        self.rebuild_asset_index_locked(&mut inner);
        Ok(Some(updated))
    }

    pub(crate) fn mark_running(&self, id: u64) -> Result<Option<ImageJob>, StoreError> {
        self.update_job(id, |job| {
            job.status = ImageJobStatus::Running;
            job.started_at = job.started_at.or_else(|| Some(now_ms()));
        })
    }

    /// 在图片文件已写入磁盘后调用：登记资产并把任务标为 succeeded。
    /// 若 `jobs.json` 落盘失败则删除本次新写入的图片文件回滚，避免孤儿文件与错误索引。
    pub(crate) fn complete_job_with_images(
        &self,
        id: u64,
        assets: Vec<ImageAsset>,
        duration_ms: u64,
        warning: String,
    ) -> Result<Option<ImageJob>, StoreError> {
        let res = self.update_job(id, |job| {
            job.status = ImageJobStatus::Succeeded;
            job.assets = assets.clone();
            job.duration_ms = duration_ms;
            job.warning = warning.clone();
            job.error_message.clear();
            job.completed_at = Some(now_ms());
        });
        match res {
            Ok(r) => Ok(r),
            Err(e) => {
                self.remove_asset_files(&assets);
                Err(e)
            }
        }
    }

    pub(crate) fn mark_failed(
        &self,
        id: u64,
        message: String,
        duration_ms: u64,
    ) -> Result<Option<ImageJob>, StoreError> {
        self.update_job(id, |job| {
            job.status = ImageJobStatus::Failed;
            job.error_message = message.clone();
            job.duration_ms = duration_ms;
            job.completed_at = Some(now_ms());
        })
    }

    pub(crate) fn get_job(&self, id: u64) -> Option<ImageJob> {
        self.inner.lock().jobs.get(&id).cloned()
    }

    pub(crate) fn list_jobs(
        &self,
        status: Option<&str>,
        q: Option<&str>,
        model: Option<&str>,
        page: usize,
        page_size: usize,
    ) -> (Vec<ImageJob>, usize) {
        let inner = self.inner.lock();
        let status = status
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "all");
        let q_norm = q
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_lowercase());
        let q_id: Option<u64> = q_norm
            .as_deref()
            .and_then(|s| s.strip_prefix('#').unwrap_or(s).parse::<u64>().ok());
        let model_filter = model
            .map(str::trim)
            .filter(|m| !m.is_empty() && *m != "all")
            .map(str::to_lowercase);

        let mut matched: Vec<ImageJob> = inner
            .jobs
            .values()
            .filter(|job| {
                if let Some(st) = status
                    && !job_status_matches(job.status, st)
                {
                    return false;
                }
                if let Some(needle) = &q_norm {
                    let hay = format!(
                        "{} {} {} {} {}",
                        job.prompt, job.params.model, job.error_message, job.warning, job.id
                    )
                    .to_lowercase();
                    let id_hit = q_id.is_some_and(|n| job.id == n);
                    if !id_hit && !hay.contains(needle) {
                        return false;
                    }
                }
                if let Some(m) = &model_filter {
                    let (base, _) = split_size_alias(&job.params.model);
                    if !job.params.model.eq_ignore_ascii_case(m) && !base.to_lowercase().eq(m) {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect();
        matched.sort_by_key(|item| std::cmp::Reverse(item.id));
        let total = matched.len();
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let start = page.saturating_sub(1).saturating_mul(page_size);
        let items = if start >= total {
            Vec::new()
        } else {
            matched[start..(start + page_size).min(total)].to_vec()
        };
        (items, total)
    }

    fn remove_asset_files(&self, assets: &[ImageAsset]) {
        for asset in assets {
            let Some(name) = asset_filename(asset) else {
                tracing::error!("跳过无效图片文件名");
                continue;
            };
            if let Err(e) = check_assets_dir(&self.assets_dir)
                .and_then(|()| fs::remove_file(self.assets_dir.join(name)))
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!("删除图片文件 {} 失败: {}", asset.filename, e);
            }
        }
    }

    pub(crate) fn delete_job(&self, id: u64) -> Result<bool, StoreError> {
        let mut inner = self.inner.lock();
        let key = id.to_string();
        if inner.pending_deletes.contains_key(&key) {
            return self.finish_removal(&mut inner, &key);
        }
        let Some(existing) = inner.jobs.get(&id).cloned() else {
            return Ok(false);
        };
        if matches!(
            existing.status,
            ImageJobStatus::Queued | ImageJobStatus::Running
        ) {
            return Err(StoreError::Conflict("任务仍在处理中，完成或失败后才能删除"));
        }
        let mut snapshot: Vec<ImageJob> = inner.jobs.values().cloned().collect();
        snapshot.retain(|j| j.id != id);
        self.remove_indexed(&mut inner, snapshot, &key, &existing.assets)
    }

    /// 校验 UUID 格式且在内存索引中存在，返回元数据与磁盘路径（不直接使用外部字符串拼路径）。
    pub(crate) fn get_asset(&self, asset_id: &str) -> Option<(ImageAsset, PathBuf)> {
        let parsed = uuid::Uuid::parse_str(asset_id).ok()?;
        let normalized = parsed.hyphenated().to_string();
        if normalized != asset_id {
            return None;
        }
        let inner = self.inner.lock();
        let job_id = inner.assets_index.get(asset_id)?;
        let job = inner.jobs.get(job_id)?;
        let asset = job.assets.iter().find(|a| a.id == asset_id)?.clone();
        let path = self.assets_dir.join(asset_filename(&asset)?);
        Some((asset, path))
    }

    pub(crate) fn read_asset(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        use std::io::Read;

        check_assets_dir(&self.assets_dir)?;
        if path.parent() != Some(self.assets_dir.as_path())
            || !fs::symlink_metadata(path)?.is_file()
        {
            return Err(std::io::Error::other("图片路径无效"));
        }
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let mut file = options.open(path)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    pub(crate) fn delete_asset(&self, asset_id: &str) -> Result<bool, StoreError> {
        if uuid::Uuid::parse_str(asset_id)
            .map(|u| u.hyphenated().to_string() != asset_id)
            .unwrap_or(true)
        {
            return Ok(false);
        }
        let mut inner = self.inner.lock();
        if inner.pending_deletes.contains_key(asset_id) {
            return self.finish_removal(&mut inner, asset_id);
        }
        let Some(job_id) = inner.assets_index.get(asset_id).copied() else {
            return Ok(false);
        };
        let Some(job) = inner.jobs.get(&job_id).cloned() else {
            return Ok(false);
        };
        let mut updated = job.clone();
        let removed: Vec<ImageAsset> = updated
            .assets
            .iter()
            .filter(|a| a.id == asset_id)
            .cloned()
            .collect();
        updated.assets.retain(|a| a.id != asset_id);

        let mut snapshot: Vec<ImageJob> = inner.jobs.values().cloned().collect();
        for item in &mut snapshot {
            if item.id == job_id {
                *item = updated.clone();
            }
        }
        self.remove_indexed(&mut inner, snapshot, asset_id, &removed)
    }

    /// 供 service 生成服务端受控落盘路径使用（调用方只传 UUID 与白名单扩展名）。
    pub(crate) fn asset_write_path(&self, asset_id: &str, ext: &str) -> PathBuf {
        debug_assert!(uuid::Uuid::parse_str(asset_id).is_ok());
        self.assets_dir.join(format!("{asset_id}.{ext}"))
    }
}

fn job_status_matches(status: ImageJobStatus, s: &str) -> bool {
    matches!(
        (status, s),
        (ImageJobStatus::Queued, "queued")
            | (ImageJobStatus::Running, "running")
            | (ImageJobStatus::Succeeded, "succeeded")
            | (ImageJobStatus::Failed, "failed")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_studio::model::JobParams;
    use std::sync::Arc;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let dir =
                std::env::temp_dir().join(format!("image-studio-store-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl AsRef<Path> for TempDir {
        fn as_ref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn make_job(prompt: &str, model: &str) -> ImageJob {
        ImageJob::new_queued(
            JobParams {
                prompt: prompt.into(),
                model: model.into(),
                size: "auto".into(),
                quality: "auto".into(),
                output_format: "png".into(),
                background: "auto".into(),
                style: String::new(),
            },
            "generate",
            0,
            None,
        )
    }

    fn make_tpl(prompt: &str, favorite: bool) -> NormalizedTemplateInput {
        NormalizedTemplateInput {
            name: String::new(),
            prompt: prompt.into(),
            model: "gpt-image-2".into(),
            size: "auto".into(),
            quality: "auto".into(),
            output_format: "png".into(),
            background: "auto".into(),
            style: String::new(),
            tags: vec!["标签A".into()],
            favorite,
        }
    }

    #[test]
    fn template_crud_sort_and_usage_counter() {
        let tmp = TempDir::new();
        let store = ImageStudioStore::load(&tmp.0).unwrap();
        let t1 = store
            .create_template(make_tpl("第一套模板", false))
            .unwrap();
        let t2 = store.create_template(make_tpl("第二套模板", true)).unwrap();
        assert_eq!((t1.id, t2.id), (1, 2));

        // t1 先增加使用次数（不刷新 updatedAt）
        store.increment_template_usage(t1.id);
        let listed = store.list_templates();
        assert_eq!(listed[0].id, t2.id, "收藏优先");
        let t1_after = store.get_template(t1.id).unwrap();
        assert_eq!(t1_after.usage_count, 1);
        assert!(t1_after.last_used_at.is_some());
        assert_eq!(
            t1_after.updated_at, t1.updated_at,
            "updatedAt 不被使用次数刷新"
        );

        // 更新 t1 标题后 updatedAt 刷新
        std::thread::sleep(std::time::Duration::from_millis(5));
        let mut upd = make_tpl("第一套模板改名", true);
        upd.favorite = true;
        let updated = store.update_template(t1.id, upd).unwrap().unwrap();
        assert!(updated.updated_at >= t1.updated_at);
        assert_eq!(updated.usage_count, 1);
        assert_eq!(store.list_templates()[0].id, t1.id);

        assert!(store.delete_template(t1.id).unwrap());
        assert!(!store.delete_template(t1.id).unwrap());
        let t3 = store.create_template(make_tpl("第三套", false)).unwrap();
        assert_eq!(t3.id, 3, "删除后模板 ID 不复用");
    }

    #[test]
    fn jobs_filter_pagination_and_inflight_limit() {
        let tmp = TempDir::new();
        let store = ImageStudioStore::load(&tmp.0).unwrap();
        let j1 = store
            .create_job_if_below_limit(3, make_job("猫猫头像", "gpt-image-2"))
            .unwrap();
        store.mark_running(j1.id).unwrap();
        let j2 = store
            .create_job_if_below_limit(3, make_job("狗狗壁纸", "gpt-image-2-4k"))
            .unwrap();
        store
            .complete_job_with_images(j2.id, vec![], 1234, String::new())
            .unwrap();
        let _j3 = store
            .create_job_if_below_limit(3, make_job("猫猫风景", "gpt-image-2.5-flare"))
            .unwrap();
        // 在途 2 个（j1 running, j3 queued）+ 加 1 个 = 3 触顶
        let _j4 = store
            .create_job_if_below_limit(3, make_job("第4个", "gpt-image-2"))
            .unwrap();
        assert!(matches!(
            store.create_job_if_below_limit(3, make_job("第5个", "gpt-image-2")),
            Err(StoreError::QueueFull(_))
        ));

        let (queued, total_q) = store.list_jobs(Some("queued"), None, None, 1, 20);
        assert_eq!(total_q, 2);
        assert_eq!(queued.len(), 2);

        // 关键词 #id
        let (by_id, total_id) = store.list_jobs(None, Some(&format!("#{}", j2.id)), None, 1, 20);
        assert_eq!(total_id, 1);
        assert_eq!(by_id[0].id, j2.id);

        // 关键词文本
        let (by_q, _) = store.list_jobs(None, Some("猫猫"), None, 1, 20);
        assert_eq!(by_q.len(), 2);

        // 模型基础名筛选能匹配 -4k 后缀任务
        let (_, total_m) = store.list_jobs(None, None, Some("gpt-image-2"), 1, 20);
        assert!(total_m >= 3, "基础模型应匹配带后缀任务，实际 {total_m}");

        // 组合筛选 + 分页越界 total 仍为筛选后总数（j1: running + 猫猫头像 + gpt-image-2 命中 1 条）
        let (empty_page, total_combo) =
            store.list_jobs(Some("running"), Some("猫猫"), Some("gpt-image-2"), 99, 1);
        assert_eq!(total_combo, 1);
        assert!(empty_page.is_empty());

        // 进行中删除冲突
        assert!(matches!(
            store.delete_job(j1.id),
            Err(StoreError::Conflict(_))
        ));
        // 已完成删除成功
        assert!(store.delete_job(j2.id).unwrap());
        assert!(store.get_job(j2.id).is_none());
    }

    #[test]
    fn job_disk_persist_restart_recovery_and_id_counter_survives_corruption() {
        let tmp = TempDir::new();
        {
            let store = ImageStudioStore::load(&tmp.0).unwrap();
            let j1 = store
                .create_job_if_below_limit(20, make_job("任务1", "gpt-image-2"))
                .unwrap();
            store
                .complete_job_with_images(j1.id, vec![], 50, String::new())
                .unwrap();
            let j2 = store
                .create_job_if_below_limit(20, make_job("任务2", "gpt-image-2"))
                .unwrap();
            store.mark_running(j2.id).unwrap();
            let j3 = store
                .create_job_if_below_limit(20, make_job("任务3", "gpt-image-2"))
                .unwrap();
            assert_eq!((j1.id, j2.id, j3.id), (1, 2, 3));
        }
        // 重启恢复：j2/j3 被标记失败，j1 保留
        let store = ImageStudioStore::load(&tmp.0).unwrap();
        assert_eq!(store.get_job(1).unwrap().status, ImageJobStatus::Succeeded);
        let j2 = store.get_job(2).unwrap();
        assert_eq!(j2.status, ImageJobStatus::Failed);
        assert!(j2.error_message.contains("重启"));
        assert_eq!(store.get_job(3).unwrap().status, ImageJobStatus::Failed);

        // 删除全部任务 + 人为写坏 jobs.json + 删除 jobs.json（模拟 JSON 与索引都丢失）
        assert!(store.delete_job(1).unwrap());
        assert!(store.delete_job(2).unwrap());
        assert!(store.delete_job(3).unwrap());
        fs::remove_file(tmp.0.join("jobs.json")).unwrap();
        drop(store);

        // 从空 jobs.json 恢复，但 jobs.counter 仍在 → 下一个 ID 必须 > 3
        let store2 = ImageStudioStore::load(&tmp.0).unwrap();
        let j4 = store2
            .create_job_if_below_limit(20, make_job("新任务", "gpt-image-2"))
            .unwrap();
        assert!(
            j4.id > 3,
            "独立 counter 文件应保证 ID 不复用，实际 {}",
            j4.id
        );

        // 再把 templates.json 写坏验证备份恢复
        drop(store2);
        fs::write(tmp.0.join("templates.json"), b"{not valid json").unwrap();
        let store3 = ImageStudioStore::load(&tmp.0).unwrap();
        assert_eq!(store3.list_templates().len(), 0);
        let has_backup = fs::read_dir(&tmp.0)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().contains(".corrupt-"));
        assert!(has_backup, "损坏 templates.json 应被备份");
    }

    #[test]
    fn failure_survives_write_error_and_is_flushed_before_next_job() {
        let tmp = TempDir::new();
        let store = ImageStudioStore::load(&tmp.0).unwrap();
        let job = store
            .create_job_if_below_limit(1, make_job("旧", "gpt-image-2"))
            .unwrap();
        store.mark_running(job.id).unwrap();
        let index = tmp.0.join("jobs.json");
        let saved = tmp.0.join("saved.json");
        fs::rename(&index, &saved).unwrap();
        fs::create_dir(&index).unwrap();
        assert!(store.mark_failed(job.id, "上游失败".into(), 42).is_err());
        assert_eq!(
            store.get_job(job.id).unwrap().status,
            ImageJobStatus::Failed
        );
        assert!(matches!(
            store.create_job_if_below_limit(1, make_job("拒绝", "gpt-image-2")),
            Err(StoreError::Io(_))
        ));
        fs::remove_dir(&index).unwrap();
        fs::rename(saved, index).unwrap();
        store
            .create_job_if_below_limit(1, make_job("新", "gpt-image-2"))
            .unwrap();
        drop(store);
        let reopened = ImageStudioStore::load(&tmp.0).unwrap();
        assert_eq!(reopened.get_job(job.id).unwrap().error_message, "上游失败");
    }

    #[test]
    fn retention_counts_active_jobs_without_evicting_them() {
        let tmp = TempDir::new();
        let store = ImageStudioStore::load(&tmp.0).unwrap();
        {
            let mut inner = store.inner.lock();
            for id in 1..=1000 {
                let mut job = make_job("历史", "gpt-image-2");
                job.id = id;
                if id != 1 {
                    job.status = ImageJobStatus::Succeeded;
                }
                inner.jobs.insert(id, job);
            }
        }
        store
            .create_job_if_below_limit(20, make_job("新", "gpt-image-2"))
            .unwrap();
        assert_eq!(store.list_jobs(None, None, None, 1, 20).1, 1000);
        assert_eq!(store.get_job(1).unwrap().status, ImageJobStatus::Queued);
        assert!(store.get_job(2).is_none());
    }

    #[test]
    fn unreadable_or_blank_templates_do_not_start_an_empty_store() {
        let tmp = TempDir::new();
        let path = tmp.0.join("templates.json");
        fs::create_dir(&path).unwrap();
        assert!(ImageStudioStore::load(&tmp.0).is_err());
        fs::remove_dir(&path).unwrap();
        fs::write(&path, b" \n").unwrap();
        assert!(ImageStudioStore::load(&tmp.0).is_err());
        assert_eq!(fs::read(path).unwrap(), b" \n");
    }

    #[test]
    fn invalid_job_metadata_stops_before_recovery_and_cleanup() {
        let mut job = make_job("历史", "gpt-image-2");
        job.id = 1;
        let mut row = serde_json::to_value(job).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let asset = serde_json::json!({
            "id":id, "jobId":1, "filename":format!("{id}.png"), "mimeType":"image/png",
            "bytes":1, "width":1, "height":1, "model":"gpt-image-2", "requestedSize":"auto",
            "actualSize":"1x1", "quality":"auto", "outputFormat":"PNG",
            "revisedPrompt":"", "createdAt":0
        });
        row["assets"] = serde_json::json!([asset]);
        serde_json::from_value::<ImageJob>(row.clone()).unwrap();
        for case in ["job", "asset", "owner", "name", "mime", "uuid"] {
            let tmp = TempDir::new();
            let dir = tmp.0.join("assets");
            fs::create_dir(&dir).unwrap();
            let keep = dir.join(format!("{}.png", uuid::Uuid::new_v4()));
            fs::write(&keep, b"keep").unwrap();
            let mut file = serde_json::json!({"nextJobId":2,"jobs":[row]});
            let jobs = &mut file["jobs"];
            match case {
                "job" => jobs.as_array_mut().unwrap().push(row.clone()),
                "asset" => jobs[0]["assets"] = serde_json::json!([asset, asset]),
                "owner" => jobs[0]["assets"][0]["jobId"] = 2.into(),
                "name" => jobs[0]["assets"][0]["filename"] = "../outside.png".into(),
                "mime" => jobs[0]["assets"][0]["mimeType"] = "image/jpeg".into(),
                _ => jobs[0]["assets"][0]["id"] = "invalid".into(),
            }
            let index = tmp.0.join("jobs.json");
            let bytes = serde_json::to_vec(&file).unwrap();
            fs::write(&index, &bytes).unwrap();
            assert!(ImageStudioStore::load(&tmp.0).is_err(), "{case}");
            assert_eq!(fs::read(index).unwrap(), bytes);
            assert_eq!(fs::read(keep).unwrap(), b"keep");
        }
    }

    #[cfg(unix)]
    #[test]
    fn linked_assets_directory_is_rejected() {
        let tmp = TempDir::new();
        let outside = TempDir::new();
        std::os::unix::fs::symlink(&outside.0, tmp.0.join("assets")).unwrap();
        assert!(ImageStudioStore::load(&tmp.0).is_err());
    }

    #[test]
    fn unavailable_job_index_preserves_existing_assets() {
        for case in ["missing", "empty", "blank", "invalid", "unreadable"] {
            let tmp = TempDir::new();
            let assets = tmp.0.join("assets");
            fs::create_dir_all(&assets).unwrap();
            let image = assets.join(format!("{}.png", uuid::Uuid::new_v4()));
            fs::write(&image, b"original image").unwrap();
            let index = tmp.0.join("jobs.json");
            match case {
                "missing" => {}
                "empty" => fs::write(&index, b"").unwrap(),
                "blank" => fs::write(&index, b" \n").unwrap(),
                "invalid" => fs::write(&index, b"{broken").unwrap(),
                "unreadable" => fs::create_dir(&index).unwrap(),
                _ => unreachable!(),
            }
            let original = fs::read(&index).ok();
            for _ in 0..2 {
                let result = ImageStudioStore::load(&tmp.0);
                assert!(image.exists(), "{case}: 不能删除存量图片");
                assert_eq!(fs::read(&image).unwrap(), b"original image");
                assert_eq!(fs::read(&index).ok(), original, "{case}");
                assert!(result.is_err(), "{case}: 不应启用空索引");
            }
        }
    }

    #[test]
    fn failed_file_removal_survives_updates_and_retries() {
        for delete_job in [true, false] {
            let tmp = TempDir::new();
            let store = ImageStudioStore::load(&tmp.0).unwrap();
            let job = store
                .create_job_if_below_limit(2, make_job("删除", "gpt-image-2"))
                .unwrap();
            let id = uuid::Uuid::new_v4().to_string();
            let path = store.asset_write_path(&id, "png");
            let asset = serde_json::from_value(serde_json::json!({
                "id":id, "jobId":job.id, "filename":format!("{id}.png"), "mimeType":"image/png",
                "bytes":1, "width":1, "height":1, "model":"gpt-image-2", "requestedSize":"auto",
                "actualSize":"1x1", "quality":"auto", "outputFormat":"PNG",
                "revisedPrompt":"", "createdAt":0
            }))
            .unwrap();
            store
                .complete_job_with_images(job.id, vec![asset], 1, String::new())
                .unwrap();
            fs::create_dir(&path).unwrap();
            if delete_job {
                assert!(store.delete_job(job.id).is_err());
            } else {
                assert!(store.delete_asset(&id).is_err());
            }
            let next = store
                .create_job_if_below_limit(2, make_job("新任务", "gpt-image-2"))
                .unwrap();
            store.mark_running(next.id).unwrap();
            let index = tmp.0.join("jobs.json");
            assert!(
                fs::read_to_string(&index)
                    .unwrap()
                    .contains("pendingDeletes")
            );
            fs::remove_dir(&path).unwrap();
            fs::write(&path, b"retry").unwrap();
            if delete_job {
                assert!(store.delete_job(job.id).unwrap());
            } else {
                drop(store);
                let reopened = ImageStudioStore::load(&tmp.0).unwrap();
                assert!(reopened.get_job(job.id).unwrap().assets.is_empty());
            }
            assert!(!path.exists());
            assert!(
                !fs::read_to_string(index)
                    .unwrap()
                    .contains("pendingDeletes")
            );
        }
    }

    #[test]
    fn asset_files_write_read_delete_and_orphan_sweep() {
        let tmp = TempDir::new();
        let store = ImageStudioStore::load(&tmp.0).unwrap();
        let job = store
            .create_job_if_below_limit(20, make_job("出图", "gpt-image-2"))
            .unwrap();

        // 造一个孤儿 UUID 文件 + 一个非 UUID 文件
        let orphan_name = format!("{}.png", uuid::Uuid::new_v4());
        fs::write(tmp.0.join("assets").join(&orphan_name), b"orphan").unwrap();
        fs::write(tmp.0.join("assets").join("keep-notes.txt"), b"keep").unwrap();

        let asset_id = uuid::Uuid::new_v4().to_string();
        let filename = format!("{asset_id}.png");
        let write_path = store.asset_write_path(&asset_id, "png");
        fs::write(&write_path, b"PNGDATA").unwrap();
        let asset = ImageAsset {
            id: asset_id.clone(),
            job_id: job.id,
            filename: filename.clone(),
            mime_type: "image/png".into(),
            bytes: 7,
            width: 10,
            height: 20,
            model: "gpt-image-2".into(),
            requested_size: "auto".into(),
            actual_size: "10x20".into(),
            quality: "auto".into(),
            output_format: "png".into(),
            revised_prompt: String::new(),
            created_at: now_ms(),
        };
        store
            .complete_job_with_images(job.id, vec![asset.clone()], 100, String::new())
            .unwrap();

        let (meta, path) = store.get_asset(&asset_id).unwrap();
        assert_eq!(meta.bytes, 7);
        assert_eq!(fs::read(&path).unwrap(), b"PNGDATA");

        // 非 UUID / 未索引 / 大写 UUID 一律拒绝
        assert!(store.get_asset("../etc/passwd").is_none());
        assert!(store.get_asset(&uuid::Uuid::new_v4().to_string()).is_none());

        // 重启后孤儿文件被清理、keep-notes.txt 保留、已登记图片保留
        drop(store);
        let store2 = ImageStudioStore::load(&tmp.0).unwrap();
        assert!(!tmp.0.join("assets").join(&orphan_name).exists());
        assert!(tmp.0.join("assets").join("keep-notes.txt").exists());
        assert!(write_path.exists());

        // 删除单个资产：任务保留且状态不变，文件删除
        assert!(store2.delete_asset(&asset_id).unwrap());
        assert!(!write_path.exists());
        let j_after = store2.get_job(job.id).unwrap();
        assert_eq!(j_after.status, ImageJobStatus::Succeeded);
        assert!(j_after.assets.is_empty());
        assert!(store2.get_asset(&asset_id).is_none());

        // 删除整个任务连带清理文件
        let a2_id = uuid::Uuid::new_v4().to_string();
        fs::write(store2.asset_write_path(&a2_id, "png"), b"P2").unwrap();
        let a2 = ImageAsset {
            id: a2_id.clone(),
            filename: format!("{a2_id}.png"),
            ..asset.clone()
        };
        store2
            .complete_job_with_images(job.id, vec![a2], 10, String::new())
            .unwrap();
        assert!(tmp.0.join("assets").join(format!("{a2_id}.png")).exists());
        assert!(store2.delete_job(job.id).unwrap());
        assert!(!tmp.0.join("assets").join(format!("{a2_id}.png")).exists());

        // 文件不存在时删任务仍成功
        let j_ok = store2
            .create_job_if_below_limit(20, make_job("无图任务", "gpt-image-2"))
            .unwrap();
        store2
            .complete_job_with_images(j_ok.id, vec![], 10, String::new())
            .unwrap();
        assert!(store2.delete_job(j_ok.id).unwrap());
        // 线程间共享 Arc 包装验证 Send + Sync 可用
        let shared = Arc::new(store2);
        assert!(shared.get_job(99999).is_none());
    }
}
