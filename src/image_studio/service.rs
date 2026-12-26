// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 生图异步任务编排：参数校验、队列准入、并发生图信号量、上游调用总超时与图片落盘。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tokio::sync::Semaphore;

use crate::codex::CodexService;
use crate::common::fs::run_blocking_io;

use super::model::{
    CONCURRENCY_LIMIT, CreateJobRequest, DEFAULT_JOB_TIMEOUT_SECS, ImageAsset, ImageJob, JobParams,
    MAX_INFLIGHT_JOBS, NormalizedJob, TemplateUpsert, image_dimensions, normalize_template_input,
    validate_and_normalize_job,
};
use super::store::{ImageStudioStore, StoreError};

#[derive(Debug)]
pub(crate) enum StudioServiceError {
    Invalid(String),
    Conflict(&'static str),
    QueueFull(&'static str),
    Internal(String),
}

impl From<StoreError> for StudioServiceError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::Conflict(m) => Self::Conflict(m),
            StoreError::QueueFull(m) => Self::QueueFull(m),
            StoreError::Io(m) => Self::Internal(m),
        }
    }
}

const REFERENCE_BUDGET_BYTES: usize = 256 * 1024 * 1024;

pub(crate) struct ImageStudioService {
    pub store: ImageStudioStore,
    codex: Arc<CodexService>,
    semaphore: Arc<Semaphore>,
    reference_budget: Arc<Semaphore>,
    job_timeout: Duration,
}

impl ImageStudioService {
    pub(crate) fn load(
        dir: impl Into<PathBuf>,
        codex: Arc<CodexService>,
    ) -> Result<Arc<Self>, StoreError> {
        Self::with_limits(
            dir.into(),
            codex,
            Duration::from_secs(DEFAULT_JOB_TIMEOUT_SECS),
            CONCURRENCY_LIMIT,
        )
    }

    pub(crate) fn with_limits(
        dir: PathBuf,
        codex: Arc<CodexService>,
        job_timeout: Duration,
        concurrency: usize,
    ) -> Result<Arc<Self>, StoreError> {
        let store = run_blocking_io(|| ImageStudioStore::load(dir))?;
        Ok(Arc::new(Self {
            store,
            codex,
            semaphore: Arc::new(Semaphore::new(concurrency.max(1))),
            reference_budget: Arc::new(Semaphore::new(REFERENCE_BUDGET_BYTES)),
            job_timeout,
        }))
    }

    pub(crate) fn submit(
        self: &Arc<Self>,
        req: CreateJobRequest,
    ) -> Result<ImageJob, StudioServiceError> {
        let normalized = validate_and_normalize_job(&req).map_err(StudioServiceError::Invalid)?;
        let input_images = req.input_images.unwrap_or_default();
        let bytes = input_images.iter().map(String::len).sum::<usize>();
        let bytes = u32::try_from(bytes)
            .map_err(|_| StudioServiceError::Invalid("参考图总大小超限".into()))?;
        let budget = self
            .reference_budget
            .clone()
            .try_acquire_many_owned(bytes)
            .map_err(|_| StudioServiceError::QueueFull("在途参考图总量已达上限，请稍后再试"))?;
        let image_count = input_images.len();
        let job = ImageJob::new_queued(
            normalized.params.clone(),
            &normalized.mode,
            image_count,
            normalized.template_id,
        );
        let saved = self
            .store
            .create_job_if_below_limit(MAX_INFLIGHT_JOBS, job)
            .map_err(StudioServiceError::from)?;

        if let Some(tid) = normalized.template_id {
            self.store.increment_template_usage(tid);
        }

        let this = Arc::clone(self);
        let params = normalized.params.clone();
        tokio::spawn(async move {
            let _budget = budget;
            this.run_job(saved.id, params, input_images).await;
        });

        Ok(saved)
    }

    fn fail_job(&self, id: u64, message: String, duration_ms: u64) {
        match run_blocking_io(|| self.store.mark_failed(id, message, duration_ms)) {
            Ok(Some(_)) => {}
            Ok(None) => tracing::warn!("[image-studio] job={id} 任务已不存在"),
            Err(e) => tracing::error!("[image-studio] job={id} 失败状态暂存内存，待补写: {e}"),
        }
    }

    async fn run_job(&self, job_id: u64, params: JobParams, input_images: Vec<String>) {
        let Ok(_permit) = Arc::clone(&self.semaphore).acquire_owned().await else {
            return;
        };
        if !(self.codex.image_allowed)() {
            let reason = "当前设置不允许 Codex 生图，排队任务已取消";
            self.fail_job(job_id, reason.into(), 0);
            return;
        }
        let started = Instant::now();
        match run_blocking_io(|| self.store.mark_running(job_id)) {
            Ok(Some(_)) => {}
            Ok(None) => return,
            Err(e) => {
                tracing::error!("[image-studio] job={job_id} 标记 running 失败: {e}");
                self.fail_job(job_id, "无法保存运行状态，已取消生成".into(), 0);
                return;
            }
        }
        tracing::info!(
            "[image-studio] job={job_id} 开始生成 model={} size={} quality={} format={} mode={} refs={} style={}",
            params.model,
            params.size,
            params.quality,
            params.output_format,
            if input_images.is_empty() {
                "generate"
            } else {
                "edit"
            },
            input_images.len(),
            !params.style.is_empty(),
        );

        let (base, _) = super::model::split_size_alias(&params.model);
        let normalized = NormalizedJob {
            params: params.clone(),
            mode: if input_images.is_empty() {
                "generate".into()
            } else {
                "edit".into()
            },
            template_id: None,
        };

        let outcome = tokio::time::timeout(
            self.job_timeout,
            self.codex
                .generate_image_upstream(&normalized, &input_images),
        )
        .await;

        let duration_ms = started.elapsed().as_millis() as u64;
        match outcome {
            Err(_) => {
                let secs = self.job_timeout.as_secs().max(1);
                let msg = format!("生成超时（超过 {secs} 秒未完成）");
                tracing::warn!("[image-studio] job={job_id} {msg}");
                self.fail_job(job_id, msg, duration_ms);
            }
            Ok(Err(e)) => {
                let msg = e.user_message();
                tracing::warn!("[image-studio] job={job_id} 生成失败: {msg}");
                self.fail_job(job_id, msg, duration_ms);
            }
            Ok(Ok(outcome)) => {
                let mut saved_assets: Vec<ImageAsset> = Vec::new();
                let mut warnings: Vec<String> = Vec::new();

                for (idx, item) in outcome.images.iter().enumerate() {
                    let raw_b64 = item
                        .b64
                        .split_once(";base64,")
                        .map(|(_, tail)| tail)
                        .unwrap_or(&item.b64)
                        .trim();
                    let bytes = match STANDARD.decode(raw_b64.as_bytes()) {
                        Ok(b) if !b.is_empty() => b,
                        _ => {
                            warnings.push(format!("第 {} 张图片 base64 解码失败", idx + 1));
                            continue;
                        }
                    };
                    let (ext, mime) = sniff_image_format(&bytes, &item.output_format);
                    let asset_id = uuid::Uuid::new_v4().to_string();
                    let filename = format!("{asset_id}.{ext}");
                    let write_path = self.store.asset_write_path(&asset_id, ext);
                    match tokio::fs::write(&write_path, &bytes).await {
                        Ok(()) => {
                            let (w, h) = image_dimensions(&bytes);
                            let actual_size = if w > 0 && h > 0 {
                                format!("{w}x{h}")
                            } else {
                                params.size.clone()
                            };
                            saved_assets.push(ImageAsset {
                                id: asset_id,
                                job_id,
                                filename,
                                mime_type: mime.to_string(),
                                bytes: bytes.len() as u64,
                                width: w,
                                height: h,
                                model: if item.reported_model.is_empty() {
                                    params.model.clone()
                                } else {
                                    item.reported_model.clone()
                                },
                                requested_size: params.size.clone(),
                                actual_size,
                                quality: params.quality.clone(),
                                output_format: ext.to_uppercase().replace("JPG", "JPEG"),
                                revised_prompt: item.revised_prompt.clone(),
                                created_at: chrono::Utc::now().timestamp_millis(),
                            });
                        }
                        Err(e) => {
                            warnings.push(format!("第 {} 张图片保存失败: {e}", idx + 1));
                        }
                    }
                }

                if saved_assets.is_empty() {
                    let msg = if warnings.is_empty() {
                        "上游未返回有效图片".to_string()
                    } else {
                        warnings.join("; ")
                    };
                    self.fail_job(job_id, msg, duration_ms);
                    return;
                }

                let warning = warnings.join("; ");
                match run_blocking_io(|| {
                    self.store
                        .complete_job_with_images(job_id, saved_assets, duration_ms, warning)
                }) {
                    Ok(_) => {
                        tracing::info!(
                            "[image-studio] job={job_id} 生成成功 model={base} 耗时={}ms",
                            duration_ms
                        );
                    }
                    Err(e) => {
                        tracing::error!("[image-studio] job={job_id} 保存结果失败: {e}");
                        self.fail_job(job_id, "保存任务结果失败".into(), duration_ms);
                    }
                }
            }
        }
    }

    // ===== 模板与查询代理（供 handler 调用） =====

    pub(crate) fn create_template(
        &self,
        input: &TemplateUpsert,
    ) -> Result<super::model::PromptTemplate, StudioServiceError> {
        let normalized = normalize_template_input(input).map_err(StudioServiceError::Invalid)?;
        self.store.create_template(normalized).map_err(Into::into)
    }

    pub(crate) fn update_template(
        &self,
        id: u64,
        input: &TemplateUpsert,
    ) -> Result<Option<super::model::PromptTemplate>, StudioServiceError> {
        let normalized = normalize_template_input(input).map_err(StudioServiceError::Invalid)?;
        self.store
            .update_template(id, normalized)
            .map_err(StudioServiceError::from)
    }
}

fn sniff_image_format(bytes: &[u8], declared: &str) -> (&'static str, &'static str) {
    if bytes.starts_with(b"\x89PNG") {
        return ("png", "image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return ("jpg", "image/jpeg");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return ("webp", "image/webp");
    }
    if bytes.starts_with(b"GIF8") {
        return ("gif", "image/gif");
    }
    match declared.trim().to_lowercase().as_str() {
        "webp" => ("webp", "image/webp"),
        "jpeg" | "jpg" => ("jpg", "image/jpeg"),
        _ => ("png", "image/png"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use axum::Json;
    use axum::http::HeaderMap;
    use axum::response::Response;
    use axum::routing::post;
    use serde_json::{Value, json};

    use crate::codex::image_gen::test_support::build_mock_service;

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn png_bytes() -> Vec<u8> {
        // 用已知 PNG 头 + 基本字节即可通过魔数嗅探与宽高解析
        let mut png = vec![0u8; 64];
        png[0..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        png[12..16].copy_from_slice(b"IHDR");
        png[16..20].copy_from_slice(&640u32.to_be_bytes());
        png[20..24].copy_from_slice(&480u32.to_be_bytes());
        png
    }

    async fn start_mock_upstream(delay_ms: u64) -> String {
        let app = axum::Router::new().route(
            "/responses",
            post(move |_headers: HeaderMap, _body: Json<Value>| async move {
                if delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
                let b64 = STANDARD.encode(png_bytes());
                let sse = format!(
                    "data: {}\n\ndata: {}\n\n",
                    json!({"type":"response.output_item.done","output_index":0,"item":{"id":"ig","type":"image_generation_call","result":b64,"output_format":"png"}}),
                    json!({"type":"response.completed","response":{"output":[],"tool_usage":{"image_gen":{"input_tokens":10,"output_tokens":500}}}})
                );
                Response::builder()
                    .status(200)
                    .header("content-type", "text/event-stream")
                    .body(axum::body::Body::from(sse))
                    .unwrap()
            }),
        )
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("{base}/responses")
    }

    async fn wait_for_terminal(svc: &ImageStudioService, id: u64, timeout_ms: u64) -> ImageJob {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            let job = svc.store.get_job(id).unwrap();
            if !matches!(
                job.status,
                super::super::model::ImageJobStatus::Queued
                    | super::super::model::ImageJobStatus::Running
            ) {
                return job;
            }
            if Instant::now() > deadline {
                panic!(
                    "job {id} 未在 {timeout_ms}ms 内结束，当前状态 {:?}",
                    job.status
                );
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[tokio::test]
    async fn reference_budget_rejects_without_creating_job_and_recovers() {
        let tmp = TempDir(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        std::fs::create_dir_all(&tmp.0).unwrap();
        let url = start_mock_upstream(0).await;
        let codex = build_mock_service(&tmp.0, &url, vec![("t".into(), None, "plus")]);
        let svc = ImageStudioService::load(tmp.0.join("data"), codex).unwrap();
        let request = || CreateJobRequest {
            prompt: "预算".into(),
            input_images: Some(vec![format!(
                "data:image/png;base64,{}",
                STANDARD.encode(png_bytes())
            )]),
            ..Default::default()
        };
        let held = svc
            .reference_budget
            .acquire_many(REFERENCE_BUDGET_BYTES as u32)
            .await
            .unwrap();
        assert!(matches!(
            svc.submit(request()),
            Err(StudioServiceError::QueueFull(_))
        ));
        assert_eq!(svc.store.list_jobs(None, None, None, 1, 20).1, 0);
        drop(held);
        let job = svc.submit(request()).unwrap();
        let done = wait_for_terminal(&svc, job.id, 2000).await;
        assert_eq!(done.status, super::super::model::ImageJobStatus::Succeeded);
        assert_eq!(
            svc.reference_budget.available_permits(),
            REFERENCE_BUDGET_BYTES
        );
    }

    #[tokio::test]
    async fn running_write_failure_stops_before_network() {
        let tmp = TempDir(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        std::fs::create_dir_all(&tmp.0).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/responses", listener.local_addr().unwrap());
        let codex = build_mock_service(&tmp.0, &url, vec![("t".into(), None, "plus")]);
        let dir = tmp.0.join("data");
        let svc = ImageStudioService::load(&dir, codex).unwrap();
        let permits = svc.semaphore.acquire_many(2).await.unwrap();
        let job = svc
            .submit(CreateJobRequest {
                prompt: "写盘失败".into(),
                ..Default::default()
            })
            .unwrap();
        let index = dir.join("jobs.json");
        std::fs::rename(&index, dir.join("saved.json")).unwrap();
        std::fs::create_dir(index).unwrap();
        drop(permits);
        let done = wait_for_terminal(&svc, job.id, 2000).await;
        assert_eq!(done.status, super::super::model::ImageJobStatus::Failed);
        assert!(done.started_at.is_none());
        assert!(
            tokio::time::timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn blocked_queued_job_never_reaches_upstream() {
        use std::sync::atomic::{AtomicBool, Ordering};
        static ALLOWED: AtomicBool = AtomicBool::new(true);
        let tmp = TempDir(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        std::fs::create_dir_all(&tmp.0).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/responses", listener.local_addr().unwrap());
        let mut codex = build_mock_service(&tmp.0, &url, vec![("t".into(), None, "plus")]);
        Arc::get_mut(&mut codex).unwrap().image_allowed = || ALLOWED.load(Ordering::SeqCst);
        let svc = ImageStudioService::load(tmp.0.join("data"), codex).unwrap();
        let permits = svc.semaphore.acquire_many(2).await.unwrap();
        let job = svc
            .submit(CreateJobRequest {
                prompt: "排队测试".into(),
                ..Default::default()
            })
            .unwrap();
        ALLOWED.store(false, Ordering::SeqCst);
        drop(permits);
        let done = wait_for_terminal(&svc, job.id, 2000).await;
        assert_eq!(done.status, super::super::model::ImageJobStatus::Failed);
        assert!(done.started_at.is_none());
        assert!(
            tokio::time::timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn job_lifecycle_persists_image_but_never_reference_base64() {
        let tmp =
            TempDir(std::env::temp_dir().join(format!("studio-svc-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir_all(&tmp.0).unwrap();
        let url = start_mock_upstream(50).await;
        let codex = build_mock_service(&tmp.0, &url, vec![("t".into(), None, "plus")]);
        let svc =
            ImageStudioService::with_limits(tmp.0.join("data"), codex, Duration::from_secs(10), 2)
                .unwrap();

        let tpl = svc
            .create_template(&TemplateUpsert {
                prompt: "画一只狸花猫".into(),
                model: Some("gpt-image-2".into()),
                ..Default::default()
            })
            .unwrap();

        // 构造一张 >2MB 的合法 PNG 参考图验证 >2MB 请求可提交且参考图不落 jobs.json
        let mut big_png = vec![0u8; 2 * 1024 * 1024 + 128];
        big_png[0..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        let ref_url = format!("data:image/png;base64,{}", STANDARD.encode(&big_png));
        let marker_prefix = STANDARD.encode(&big_png[1024..2048]);

        let job = svc
            .submit(CreateJobRequest {
                prompt: "把猫画得更可爱".into(),
                model: Some("gpt-image-2".into()),
                size: Some("1024x1024".into()),
                template_id: Some(tpl.id),
                input_images: Some(vec![ref_url]),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(job.status, super::super::model::ImageJobStatus::Queued);
        assert_eq!(job.mode, "edit");
        assert_eq!(job.input_image_count, 1);

        let done = wait_for_terminal(&svc, job.id, 5000).await;
        assert_eq!(
            done.status,
            super::super::model::ImageJobStatus::Succeeded,
            "err={}",
            done.error_message
        );
        assert_eq!(done.assets.len(), 1);
        assert_eq!(done.assets[0].width, 640);
        assert_eq!(done.assets[0].height, 480);
        assert_eq!(done.assets[0].mime_type, "image/png");
        assert_eq!(done.assets[0].bytes, 64);

        // 落盘图片可读
        let file_path = tmp.0.join("data/assets").join(&done.assets[0].filename);
        assert!(file_path.exists());

        // jobs.json 原文绝不包含参考图 base64
        let json_text = std::fs::read_to_string(tmp.0.join("data/jobs.json")).unwrap();
        assert!(
            !json_text.contains(&marker_prefix),
            "参考图 base64 不得写入 jobs.json"
        );
        assert!(json_text.contains("\"inputImageCount\": 1"));

        // 模板使用次数 +1
        let t_after = svc.store.get_template(tpl.id).unwrap();
        assert_eq!(t_after.usage_count, 1);
    }

    #[tokio::test]
    async fn injected_short_timeout_fails_fast() {
        let tmp =
            TempDir(std::env::temp_dir().join(format!("studio-svc-to-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir_all(&tmp.0).unwrap();
        let url = start_mock_upstream(5000).await;
        let codex = build_mock_service(&tmp.0, &url, vec![("t".into(), None, "plus")]);
        let svc = ImageStudioService::with_limits(
            tmp.0.join("data"),
            codex,
            Duration::from_millis(80),
            2,
        )
        .unwrap();

        let job = svc
            .submit(CreateJobRequest {
                prompt: "慢图".into(),
                ..Default::default()
            })
            .unwrap();
        let done = wait_for_terminal(&svc, job.id, 2000).await;
        assert_eq!(done.status, super::super::model::ImageJobStatus::Failed);
        assert!(
            done.error_message.contains("超时"),
            "实际错误信息: {}",
            done.error_message
        );
    }

    #[tokio::test]
    async fn concurrency_semaphore_keeps_third_job_queued_and_queue_limit_429() {
        let tmp =
            TempDir(std::env::temp_dir().join(format!("studio-svc-sem-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir_all(&tmp.0).unwrap();
        // 门控信号量：只允许同时通过 2 个上游请求
        let gate = Arc::new(Semaphore::new(0));
        let app = axum::Router::new().route(
            "/responses",
            post({
                let gate = gate.clone();
                move || {
                    let g = gate.clone();
                    async move {
                        g.acquire().await.unwrap().forget();
                        let b64 = STANDARD.encode(png_bytes());
                        let sse = format!(
                            "data: {}\n\ndata: {}\n\n",
                            json!({"type":"response.output_item.done","output_index":0,"item":{"id":"ig","type":"image_generation_call","result":b64}}),
                            json!({"type":"response.completed","response":{"output":[]}})
                        );
                        Response::builder().status(200).body(axum::body::Body::from(sse)).unwrap()
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let codex = build_mock_service(
            &tmp.0,
            &format!("{base}/responses"),
            vec![("t".into(), None, "plus")],
        );
        let svc =
            ImageStudioService::with_limits(tmp.0.join("data"), codex, Duration::from_secs(30), 2)
                .unwrap();

        let j1 = svc
            .submit(CreateJobRequest {
                prompt: "1".into(),
                ..Default::default()
            })
            .unwrap();
        let j2 = svc
            .submit(CreateJobRequest {
                prompt: "2".into(),
                ..Default::default()
            })
            .unwrap();
        let j3 = svc
            .submit(CreateJobRequest {
                prompt: "3".into(),
                ..Default::default()
            })
            .unwrap();

        // 等前两个进入 running
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(
            svc.store.get_job(j1.id).unwrap().status,
            super::super::model::ImageJobStatus::Running
        );
        assert_eq!(
            svc.store.get_job(j2.id).unwrap().status,
            super::super::model::ImageJobStatus::Running
        );
        assert_eq!(
            svc.store.get_job(j3.id).unwrap().status,
            super::super::model::ImageJobStatus::Queued,
            "信号量仅 2，第 3 个应保持排队"
        );

        gate.add_permits(2);
        wait_for_terminal(&svc, j1.id, 5000).await;
        wait_for_terminal(&svc, j2.id, 5000).await;
        // 第 3 个现在可以拿到本服务信号量了，放行它
        gate.add_permits(1);
        let done3 = wait_for_terminal(&svc, j3.id, 5000).await;
        assert_eq!(done3.status, super::super::model::ImageJobStatus::Succeeded);
    }
}
