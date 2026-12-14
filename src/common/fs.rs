// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 文件写入工具：ensure_parent_dir、write_in_place 原地写入、atomic_write 临时文件+rename 原子替换，并识别跨设备替换受限错误。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Run synchronous file I/O on the calling thread, yielding its worker slot when Tokio supports it.
pub(crate) fn run_blocking_io<T>(work: impl FnOnce() -> T) -> T {
    if tokio::runtime::Handle::try_current()
        .is_ok_and(|h| h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread)
    {
        tokio::task::block_in_place(work)
    } else {
        work()
    }
}

/// One task owns all saves for a store. Even if a flush caller disconnects,
/// its blocking write finishes before the next snapshot is taken.
pub(crate) struct StoreWriter {
    dirty: std::sync::Arc<std::sync::atomic::AtomicBool>,
    requests: tokio::sync::mpsc::Sender<tokio::sync::oneshot::Sender<anyhow::Result<()>>>,
}

impl StoreWriter {
    pub(crate) fn start(
        name: &'static str,
        initially_dirty: bool,
        save: impl Fn() -> anyhow::Result<()> + Send + Sync + 'static,
    ) -> Self {
        use std::sync::{Arc, atomic::AtomicBool};
        use tokio::sync::{mpsc, oneshot};

        let dirty = Arc::new(AtomicBool::new(initially_dirty));
        let worker_dirty = Arc::clone(&dirty);
        let (requests, mut receiver) = mpsc::channel::<oneshot::Sender<anyhow::Result<()>>>(1);
        let save = Arc::new(save);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(5));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                let (reply, closing) = tokio::select! {
                    request = receiver.recv() => {
                        let closing = request.is_none();
                        (request, closing)
                    }
                    _ = interval.tick() => (None, false),
                };
                let result = if worker_dirty.swap(false, Ordering::AcqRel) {
                    let save = Arc::clone(&save);
                    let result = tokio::task::spawn_blocking(move || save())
                        .await
                        .map_err(anyhow::Error::from)
                        .and_then(|r| r);
                    if let Err(error) = &result {
                        worker_dirty.store(true, Ordering::Release);
                        tracing::error!(store = name, %error, "Failed to persist store");
                    }
                    result
                } else {
                    Ok(())
                };
                if let Some(reply) = reply {
                    let _ = reply.send(result);
                }
                if closing {
                    break;
                }
            }
        });
        Self { dirty, requests }
    }

    pub(crate) fn mark_dirty(&self) {
        self.dirty.store(true, Ordering::Release);
    }

    pub(crate) async fn flush(&self) -> anyhow::Result<()> {
        let (reply, result) = tokio::sync::oneshot::channel();
        self.requests
            .send(reply)
            .await
            .map_err(|_| anyhow::anyhow!("store writer stopped"))?;
        result.await?
    }
}

/// 同进程内临时文件唯一递增序号，避免多线程并发写同一目标文件时临时文件名冲突
static TMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

/// 确保目标文件的父目录存在。
///
/// Rust 标准库中 `Path::new("config.json").parent()` 返回 `Some(Path::new(""))`，
/// 直接调用 `create_dir_all("")` 在 Unix/macOS 上必返 `Err(NotFound)`。
/// 统一经此函数过滤空父目录，杜绝默认相对路径启动时全线持久化失败。
pub(crate) fn ensure_parent_dir(path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    Ok(())
}

/// 构造唯一临时文件路径：与目标同目录（保证 rename 原子），文件名固定为
/// `.k2cc.tmp.<pid>.<seq>`，长度不依赖目标文件名，避免目标名接近 NAME_MAX 时无法创建临时文件
fn unique_tmp_path(path: &Path) -> PathBuf {
    let seq = TMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    path.with_file_name(format!(".k2cc.tmp.{}.{seq}", std::process::id()))
}

/// 临时文件自动清理守卫：rename 之前若写盘/fsync 失败，Drop 时自动删除残留临时文件
struct TempFileCleanup<'a> {
    path: &'a Path,
    armed: bool,
}

impl<'a> TempFileCleanup<'a> {
    fn new(path: &'a Path) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempFileCleanup<'_> {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(self.path);
        }
    }
}

/// rename 覆盖目标失败是否属于「目标是挂载点 / 跨设备」类错误。
///
/// 目标文件是单文件 bind mount（Docker `-v ./config.json:/app/config/config.json`、
/// 部分平台的「配置文件挂载」）时，rename 覆盖挂载点会返回 EBUSY（`Resource busy`，
/// os error 16）；跨设备为 EXDEV（18）。此时只能原地写入。
pub(crate) fn is_replace_blocked(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::ResourceBusy | std::io::ErrorKind::CrossesDevices
    ) || matches!(e.raw_os_error(), Some(16) | Some(18))
}

/// 原地写文件（截断后写入 + fsync）：保留 inode 与权限，可用于挂载点文件。
/// 非原子——仅作为 rename 不可用时的兜底。
pub(crate) fn write_in_place(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    ensure_parent_dir(path)?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Follow the final component as well as relative or dangling symlink chains.
fn write_target(
    path: &Path,
) -> std::io::Result<(std::borrow::Cow<'_, Path>, Option<std::fs::Metadata>)> {
    use std::borrow::Cow;
    let mut target = Cow::Borrowed(path);
    for _ in 0..=40 {
        match std::fs::symlink_metadata(&target) {
            Ok(meta) if meta.is_symlink() => {
                let link = std::fs::read_link(&target)?;
                target = Cow::Owned(target.with_file_name(link));
            }
            Ok(meta) => return Ok((target, Some(meta))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((target, None)),
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        "too many symbolic links",
    ))
}

fn create_temp(
    mut next_path: impl FnMut() -> PathBuf,
) -> std::io::Result<(PathBuf, std::fs::File)> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    loop {
        let tmp = next_path();
        match options.open(&tmp) {
            Ok(file) => return Ok((tmp, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

/// 原子写文件，保留目标的符号链接及文件权限。挂载点无法替换时降级为原地写入。
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_snapshot(path, bytes, true)
}

pub(crate) fn write_snapshot(
    path: &Path,
    bytes: &[u8],
    allow_in_place: bool,
) -> std::io::Result<()> {
    let (target, metadata) = write_target(path)?;
    atomic_write_impl(target.as_ref(), bytes, metadata, allow_in_place)
}

/// 缓存只替换普通文件，不跟随末级链接，也不降级为原地截断。
pub(crate) fn atomic_replace(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Some(meta),
        Ok(_) => return Err(std::io::Error::other("缓存目标不是普通文件")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    atomic_write_impl(path, bytes, metadata, false)
}

fn atomic_write_impl(
    path: &Path,
    bytes: &[u8],
    _metadata: Option<std::fs::Metadata>,
    allow_in_place: bool,
) -> std::io::Result<()> {
    use std::io::Write;
    ensure_parent_dir(path)?;
    let (tmp, mut file) = create_temp(|| unique_tmp_path(path))?;
    let mut cleanup = TempFileCleanup::new(&tmp);
    file.write_all(bytes)?;
    #[cfg(unix)]
    if let Some(metadata) = _metadata {
        file.set_permissions(metadata.permissions())?;
    }
    file.sync_all()?;
    drop(file);

    // 原子替换目标文件
    if let Err(e) = std::fs::rename(&tmp, path) {
        drop(cleanup); // 立即清理残留临时文件
        if allow_in_place && is_replace_blocked(&e) {
            tracing::warn!(
                "rename 覆盖 {} 失败（{}），降级为原地写入",
                path.display(),
                e
            );
            return write_in_place(path, bytes);
        }
        return Err(e);
    }
    cleanup.disarm();

    // fsync 父目录，确保 rename 元数据落盘（容器持久化卷必须）。
    // rename 已生效，目标文件内容即新状态；此处失败只意味着持久性未确认。
    // 若返回 Err，写前发布的调用方（如 ApiKeyManager）会放弃发布内存状态，造成
    // 「磁盘已是新值、内存仍是旧值」的不一致，因此仅记录错误，仍视为写入成功。
    #[cfg(unix)]
    if let Err(error) = sync_parent_dir(path) {
        tracing::error!(path = %path.display(), %error, "文件已替换，父目录同步失败，持久性未确认");
    }
    Ok(())
}

#[cfg(unix)]
fn sync_parent_dir(path: &Path) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let dir = std::fs::File::open(parent)?;
    dir.sync_all().or_else(filter_directory_sync_error)
}

#[cfg(unix)]
fn filter_directory_sync_error(e: std::io::Error) -> std::io::Result<()> {
    if e.kind() == std::io::ErrorKind::Unsupported
        || matches!(
            e.raw_os_error(),
            Some(libc::EINVAL | libc::EBADF | libc::EROFS | libc::EOPNOTSUPP)
        )
    {
        Ok(())
    } else {
        Err(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn explicit_flush_waits_for_inflight_snapshot_and_saves_newer_state() {
        use std::sync::{Arc, Mutex, atomic::AtomicUsize, mpsc};
        use std::time::Duration;

        let version = Arc::new(AtomicUsize::new(1));
        let version_to_save = Arc::clone(&version);
        let committed = Arc::new(Mutex::new(Vec::new()));
        let writes = Arc::clone(&committed);
        let sampled = Arc::new(tokio::sync::Notify::new());
        let first_snapshot = Arc::clone(&sampled);
        let (release, gate) = mpsc::sync_channel(1);
        let gate = Mutex::new(gate);
        let writer = StoreWriter::start("test", true, move || {
            let snapshot = version_to_save.load(Ordering::Acquire);
            if snapshot == 1 {
                first_snapshot.notify_one();
                gate.lock().unwrap().recv_timeout(Duration::from_secs(5))?;
            }
            writes.lock().unwrap().push(snapshot);
            Ok(())
        });

        tokio::time::timeout(Duration::from_secs(5), sampled.notified())
            .await
            .unwrap();
        version.store(2, Ordering::Release);
        writer.mark_dirty();
        let mut flush = std::pin::pin!(writer.flush());
        assert!(futures::poll!(&mut flush).is_pending());
        release.send(()).unwrap();
        flush.await.unwrap();
        assert_eq!(*committed.lock().unwrap(), [1, 2]);
    }

    #[tokio::test]
    async fn flush_skips_clean_snapshots_and_retries_failed_ones() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize},
        };
        let attempts = Arc::new(AtomicUsize::new(0));
        let fail = Arc::new(AtomicBool::new(false));
        let writer = StoreWriter::start("test", true, {
            let attempts = attempts.clone();
            let fail = fail.clone();
            move || {
                attempts.fetch_add(1, Ordering::Relaxed);
                anyhow::ensure!(!fail.load(Ordering::Acquire), "disk full");
                Ok(())
            }
        });
        writer.flush().await.unwrap();
        writer.flush().await.unwrap();
        assert_eq!(attempts.load(Ordering::Relaxed), 1);
        fail.store(true, Ordering::Release);
        writer.mark_dirty();
        writer.flush().await.unwrap_err();
        let failed = attempts.load(Ordering::Relaxed);
        fail.store(false, Ordering::Release);
        writer.flush().await.unwrap();
        writer.flush().await.unwrap();
        assert_eq!(attempts.load(Ordering::Relaxed), failed + 1);
    }

    #[cfg(unix)]
    #[test]
    fn directory_sync_ignores_only_unsupported_errors() {
        use std::io::{Error, ErrorKind};
        for code in [libc::EINVAL, libc::EBADF, libc::EROFS, libc::EOPNOTSUPP] {
            assert!(filter_directory_sync_error(Error::from_raw_os_error(code)).is_ok());
        }
        assert!(filter_directory_sync_error(Error::from(ErrorKind::Unsupported)).is_ok());
        for code in [libc::EIO, libc::ENOSPC, libc::EACCES] {
            let error = filter_directory_sync_error(Error::from_raw_os_error(code)).unwrap_err();
            assert_eq!(error.raw_os_error(), Some(code));
        }
        let missing = std::env::temp_dir()
            .join(uuid::Uuid::new_v4().to_string())
            .join("file");
        assert_eq!(
            sync_parent_dir(&missing).unwrap_err().kind(),
            ErrorKind::NotFound
        );
    }

    #[test]
    fn is_replace_blocked_detects_ebusy_and_exdev() {
        assert!(is_replace_blocked(&std::io::Error::from_raw_os_error(16)));
        assert!(is_replace_blocked(&std::io::Error::from_raw_os_error(18)));
        assert!(!is_replace_blocked(&std::io::Error::from_raw_os_error(13)));
        assert!(!is_replace_blocked(&std::io::Error::from(
            std::io::ErrorKind::NotFound
        )));
    }

    #[test]
    fn ensure_parent_dir_handles_bare_filename() {
        assert!(ensure_parent_dir(Path::new("config.json")).is_ok());
    }

    #[test]
    fn unique_tmp_path_stays_in_same_dir_and_never_collides() {
        let a = unique_tmp_path(Path::new("/tmp/foo.json"));
        let b = unique_tmp_path(Path::new("/tmp/foo.json"));
        let c = unique_tmp_path(Path::new("/tmp/foo.bak"));
        assert_ne!(a, b);
        assert_ne!(a, c);
        assert_eq!(a.parent(), Some(Path::new("/tmp")));
        assert!(
            a.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(".k2cc.tmp.")
        );
        // 相对路径（无父目录）同样可用
        assert!(unique_tmp_path(Path::new("config.json")).parent() == Some(Path::new("")));
    }

    #[test]
    fn atomic_write_supports_max_length_file_name() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        // 246 字节文件名：旧实现追加 `.tmp.<pid>.<seq>` 后超过 NAME_MAX(255)
        let target = dir.join(format!("{}.json", "a".repeat(241)));
        atomic_write(&target, b"one").unwrap();
        atomic_write(&target, b"two").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"two");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn atomic_replace_rejects_links_and_special_files() {
        use std::os::unix::fs::{FileTypeExt, symlink};
        use std::os::unix::net::UnixListener;

        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&dir).unwrap();
        let target = dir.join("keep");
        let link = dir.join("link");
        let socket = dir.join("sock");
        std::fs::write(&target, b"original").unwrap();
        symlink("keep", &link).unwrap();
        let listener = UnixListener::bind(&socket).unwrap();
        let link_result = atomic_replace(&link, b"cache");
        let socket_result = atomic_replace(&socket, b"cache");
        let saved = std::fs::read(&target).unwrap();
        let is_socket = std::fs::symlink_metadata(&socket)
            .unwrap()
            .file_type()
            .is_socket();
        drop(listener);
        std::fs::remove_dir_all(dir).unwrap();

        assert!(link_result.is_err());
        assert_eq!(saved, b"original");
        assert!(socket_result.is_err() && is_socket);
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_preserves_link_chain_permissions_and_volume_contents() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let target = dir.join("volume/keys");
        let link = dir.join("api_keys.json");
        std::fs::create_dir_all(&dir).unwrap();
        symlink("alias", &link).unwrap();
        symlink("volume/keys", dir.join("alias")).unwrap();
        atomic_write(&link, b"new").unwrap(); // initially dangling
        assert_eq!(
            std::fs::metadata(&target).unwrap().permissions().mode() & 0o077,
            0
        );
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).unwrap();
        atomic_write(&link, b"revoked").unwrap();
        assert!(link.is_symlink() && dir.join("alias").is_symlink());
        assert_eq!(std::fs::read(&target).unwrap(), b"revoked");
        assert_eq!(
            std::fs::metadata(target).unwrap().permissions().mode() & 0o777,
            0o640
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn temp_creation_retries_without_modifying_stale_file() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let stale = dir.join("stale");
        let free = dir.join("free");
        std::fs::write(&stale, b"other writer").unwrap();
        let mut names = vec![stale.clone(), free.clone()].into_iter();
        let (path, file) = create_temp(|| names.next().unwrap()).unwrap();
        drop(file);
        assert_eq!(path, free);
        assert_eq!(std::fs::read(stale).unwrap(), b"other writer");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn concurrent_atomic_write_never_corrupts_or_fails() {
        let dir = std::env::temp_dir().join(format!("kiro-fs-conc-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = std::sync::Arc::new(dir.join("target.json"));
        let handles: Vec<_> = (0..8)
            .map(|t| {
                let p = path.clone();
                std::thread::spawn(move || {
                    for i in 0..20 {
                        let payload = format!(r#"{{"thread":{t},"iter":{i}}}"#);
                        atomic_write(&p, payload.as_bytes()).unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let final_content = std::fs::read_to_string(&*path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&final_content).unwrap();
        assert!(parsed.get("thread").is_some());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn write_in_place_truncates_and_keeps_inode() {
        let dir = std::env::temp_dir().join(format!("kiro-fs-inplace-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.json");
        std::fs::write(&path, "0123456789-long-old-content").unwrap();
        #[cfg(unix)]
        let inode_before = {
            use std::os::unix::fs::MetadataExt;
            std::fs::metadata(&path).unwrap().ino()
        };

        write_in_place(&path, b"short").unwrap();

        assert_eq!(std::fs::read_to_string(&path).unwrap(), "short");
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(std::fs::metadata(&path).unwrap().ino(), inode_before);
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
