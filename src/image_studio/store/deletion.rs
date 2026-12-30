use super::*;

// 键为十进制任务编号或单张图片 UUID；值只允许规范图片文件名。
pub(super) type PendingDeletes = HashMap<String, Vec<String>>;

pub(super) fn valid_image_name(id: &str, ext: &str) -> bool {
    matches!(ext, "png" | "jpg" | "webp" | "gif")
        && uuid::Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == id)
}

pub(super) fn validate_pending(
    file: &JobsFile,
    jobs: &HashSet<u64>,
    live: &HashSet<&String>,
) -> Result<(), StoreError> {
    let mut seen = HashSet::new();
    for (key, names) in &file.pending_deletes {
        let job = key.parse::<u64>().ok();
        if names.is_empty()
            || job.is_some_and(|id| {
                id == 0 || id >= file.next_job_id || jobs.contains(&id) || id.to_string() != *key
            })
            || (job.is_none() && names.len() != 1)
        {
            return Err(StoreError::Io("待删除任务不合法".into()));
        }
        for name in names {
            let Some((id, ext)) = name.rsplit_once('.') else {
                return Err(StoreError::Io("待删除文件名不合法".into()));
            };
            if !valid_image_name(id, ext)
                || !seen.insert(id)
                || live.iter().any(|item| item.as_str() == id)
                || (job.is_none() && key != id)
            {
                return Err(StoreError::Io("待删除图片与索引不一致".into()));
            }
        }
    }
    Ok(())
}

pub(super) fn filenames(assets: &[ImageAsset]) -> Result<Vec<String>, StoreError> {
    assets
        .iter()
        .map(|a| asset_filename(a).ok_or_else(|| StoreError::Io("无效的图片标识".into())))
        .collect()
}

impl ImageStudioStore {
    pub(super) fn commit_removal(
        &self,
        inner: &mut InnerState,
        snapshot: Vec<ImageJob>,
        pending: PendingDeletes,
    ) -> Result<(), StoreError> {
        self.persist_jobs(inner.next_job_id, &snapshot, &pending)?;
        inner.pending_deletes = pending;
        inner.jobs = snapshot.into_iter().map(|j| (j.id, j)).collect();
        self.rebuild_asset_index_locked(inner);
        Ok(())
    }

    pub(super) fn remove_indexed(
        &self,
        inner: &mut InnerState,
        snapshot: Vec<ImageJob>,
        key: &str,
        assets: &[ImageAsset],
    ) -> Result<bool, StoreError> {
        let mut pending = inner.pending_deletes.clone();
        if !assets.is_empty() {
            pending.insert(key.to_owned(), filenames(assets)?);
        }
        self.commit_removal(inner, snapshot, pending)?;
        self.finish_removal(inner, key)
    }

    pub(super) fn finish_removal(
        &self,
        inner: &mut InnerState,
        key: &str,
    ) -> Result<bool, StoreError> {
        let Some(names) = inner.pending_deletes.get(key) else {
            return Ok(true);
        };
        check_assets_dir(&self.assets_dir).map_err(|e| StoreError::Io(e.to_string()))?;
        for name in names {
            if let Err(error) = fs::remove_file(self.assets_dir.join(name))
                && error.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(%error, "图片清理失败，保留待删除记录");
                return Err(StoreError::Io("图片清理失败，请重试删除".into()));
            }
        }
        let mut pending = inner.pending_deletes.clone();
        pending.remove(key);
        let jobs: Vec<_> = inner.jobs.values().cloned().collect();
        self.persist_jobs(inner.next_job_id, &jobs, &pending)?;
        inner.pending_deletes = pending;
        Ok(true)
    }

    pub(super) fn retry_pending(&self, inner: &mut InnerState) {
        let keys: Vec<_> = inner.pending_deletes.keys().cloned().collect();
        for key in keys {
            if let Err(error) = self.finish_removal(inner, &key) {
                tracing::warn!(%error, "暂未完成图片清理");
            }
        }
    }
}
