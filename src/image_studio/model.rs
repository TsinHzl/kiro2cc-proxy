// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 生图工作台数据模型、参数校验/归一矩阵与上游 Responses 请求体构造（纯函数）。

use std::collections::HashSet;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(crate) const PROMPT_MAX_CHARS: usize = 8000;
pub(crate) const MAX_INPUT_IMAGES: usize = 10;
pub(crate) const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;
const MAX_STYLE_CHARS: usize = 2000;
pub(crate) const MAX_TEMPLATE_TAGS: usize = 12;
pub(crate) const MAX_TAG_CHARS: usize = 40;
pub(crate) const MAX_NAME_CHARS: usize = 100;
pub(crate) const MAX_JOBS_RETAINED: usize = 1000;
pub(crate) const MAX_INFLIGHT_JOBS: usize = 20;
pub(crate) const CONCURRENCY_LIMIT: usize = 2;
pub(crate) const DEFAULT_JOB_TIMEOUT_SECS: u64 = 600;
pub(crate) const MAX_GPT_IMAGE2_PIXELS: u64 = 8_294_400;

pub(crate) const DEFAULT_IMAGE_MODEL: &str = "gpt-image-2.6-sunburst";

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PromptTemplate {
    pub id: u64,
    pub name: String,
    pub prompt: String,
    pub model: String,
    pub size: String,
    pub quality: String,
    pub output_format: String,
    pub background: String,
    pub style: String,
    pub tags: Vec<String>,
    pub favorite: bool,
    pub usage_count: u64,
    pub last_used_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct TemplateUpsert {
    pub name: Option<String>,
    pub prompt: String,
    pub model: Option<String>,
    pub size: Option<String>,
    pub quality: Option<String>,
    #[serde(alias = "output_format")]
    pub output_format: Option<String>,
    pub background: Option<String>,
    pub style: Option<String>,
    pub tags: Option<Vec<String>>,
    pub favorite: Option<bool>,
}

#[derive(Debug, Clone)]
pub(crate) struct NormalizedTemplateInput {
    pub name: String,
    pub prompt: String,
    pub model: String,
    pub size: String,
    pub quality: String,
    pub output_format: String,
    pub background: String,
    pub style: String,
    pub tags: Vec<String>,
    pub favorite: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ImageJobStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct JobParams {
    pub prompt: String,
    pub model: String,
    pub size: String,
    pub quality: String,
    pub output_format: String,
    pub background: String,
    pub style: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImageAsset {
    pub id: String,
    pub job_id: u64,
    pub filename: String,
    pub mime_type: String,
    pub bytes: u64,
    pub width: u32,
    pub height: u32,
    pub model: String,
    pub requested_size: String,
    pub actual_size: String,
    pub quality: String,
    pub output_format: String,
    pub revised_prompt: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImageJob {
    pub id: u64,
    pub status: ImageJobStatus,
    pub prompt: String,
    pub mode: String,
    pub params: JobParams,
    pub input_image_count: usize,
    pub template_id: Option<u64>,
    #[serde(default)]
    pub error_message: String,
    #[serde(default)]
    pub warning: String,
    #[serde(default)]
    pub duration_ms: u64,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub completed_at: Option<i64>,
    #[serde(default)]
    pub assets: Vec<ImageAsset>,
}

impl ImageJob {
    pub(crate) fn new_queued(
        params: JobParams,
        mode: &str,
        input_image_count: usize,
        template_id: Option<u64>,
    ) -> Self {
        Self {
            id: 0,
            status: ImageJobStatus::Queued,
            prompt: params.prompt.clone(),
            mode: mode.to_string(),
            params,
            input_image_count,
            template_id,
            error_message: String::new(),
            warning: String::new(),
            duration_ms: 0,
            created_at: now_ms(),
            started_at: None,
            completed_at: None,
            assets: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct CreateJobRequest {
    pub prompt: String,
    pub model: Option<String>,
    pub size: Option<String>,
    pub quality: Option<String>,
    #[serde(alias = "output_format")]
    pub output_format: Option<String>,
    pub background: Option<String>,
    pub style: Option<String>,
    #[serde(alias = "template_id")]
    pub template_id: Option<u64>,
    #[serde(alias = "input_images")]
    pub input_images: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
pub(crate) struct NormalizedJob {
    pub params: JobParams,
    pub mode: String,
    pub template_id: Option<u64>,
}

/// 拆分 `-2k` / `-4k` 尺寸档位后缀，返回 `(基础模型名, 档位标识 "1k"|"2k"|"4k")`。
pub(crate) fn split_size_alias(model: &str) -> (String, &'static str) {
    let trimmed = model.trim();
    let lower = trimmed.to_lowercase();
    for (suffix, tier) in [("-2k", "2k"), ("-4k", "4k")] {
        if let Some(base) = lower.strip_suffix(suffix)
            && !base.is_empty()
            && base.starts_with("gpt-image-")
        {
            let cut = trimmed.len() - suffix.len();
            return (trimmed[..cut].to_string(), tier);
        }
    }
    (trimmed.to_string(), "1k")
}

pub(crate) fn compose_model(base: &str, tier: &str) -> String {
    match tier {
        "2k" => format!("{base}-2k"),
        "4k" => format!("{base}-4k"),
        _ => base.to_string(),
    }
}

/// 非 `gpt-image-` 前缀或未传模型统一回落为 `DEFAULT_IMAGE_MODEL`。
pub(crate) fn normalize_studio_model(model: Option<&str>) -> String {
    let raw = model.unwrap_or("").trim();
    if raw.is_empty() {
        return DEFAULT_IMAGE_MODEL.to_string();
    }
    let (base, tier) = split_size_alias(raw);
    let lower = base.to_ascii_lowercase();
    if !lower.starts_with("gpt-image-") {
        return DEFAULT_IMAGE_MODEL.to_string();
    }
    let base = match lower.as_str() {
        "gpt-image-2"
        | "gpt-image-2.5-flare"
        | "gpt-image-2.5-sunburst"
        | "gpt-image-2.6"
        | "gpt-image-2.6-flare"
        | "gpt-image-2.6-sunburst" => lower,
        _ => base,
    };
    compose_model(&base, tier)
}

pub(crate) fn supports_extended_quality(model: &str) -> bool {
    let (base, _) = split_size_alias(model);
    let lower = base.to_lowercase();
    lower.starts_with("gpt-image-2.5") || lower.starts_with("gpt-image-2.6")
}

pub(crate) fn normalize_quality(model: &str, quality: Option<&str>) -> Result<String, String> {
    let raw = quality.unwrap_or("").trim().to_lowercase();
    if raw.is_empty() {
        return Ok("auto".to_string());
    }
    match raw.as_str() {
        "auto" | "low" | "medium" | "high" => Ok(raw),
        "xhigh" | "max" if supports_extended_quality(model) => Ok(raw),
        "xhigh" | "max" => Ok("high".to_string()),
        _ => Err(format!("不支持的质量参数: {raw}")),
    }
}

fn is_2_family(base: &str) -> bool {
    base.to_lowercase().starts_with("gpt-image-2")
}

pub(crate) fn validate_size(model: &str, size: Option<&str>) -> Result<String, String> {
    let (base, _) = split_size_alias(model);
    let raw = size.unwrap_or("").trim().to_lowercase();
    if raw.is_empty() || raw == "auto" {
        return Ok("auto".to_string());
    }
    let Some((w_str, h_str)) = raw.split_once('x') else {
        return Err(format!("图片尺寸 {raw} 无效，须为 WIDTHxHEIGHT 或 auto"));
    };
    let w: u64 = w_str
        .trim()
        .parse()
        .ok()
        .filter(|v| *v > 0 && *v <= 16384)
        .ok_or_else(|| format!("图片尺寸 {raw} 宽度无效"))?;
    let h: u64 = h_str
        .trim()
        .parse()
        .ok()
        .filter(|v| *v > 0 && *v <= 16384)
        .ok_or_else(|| format!("图片尺寸 {raw} 高度无效"))?;
    if is_2_family(&base) {
        if !w.is_multiple_of(16) || !h.is_multiple_of(16) {
            return Err(format!("图片尺寸 {raw} 的宽高须为 16 的倍数"));
        }
        if w * h > MAX_GPT_IMAGE2_PIXELS {
            return Err(format!(
                "图片尺寸 {raw} 总像素超过上限 {MAX_GPT_IMAGE2_PIXELS}"
            ));
        }
        if w.max(h) > w.min(h) * 3 {
            return Err(format!("图片尺寸 {raw} 长短边比例不能超过 3:1"));
        }
    }
    Ok(format!("{w}x{h}"))
}

pub(crate) fn normalize_output_format(value: Option<&str>) -> Result<String, String> {
    let raw = value.unwrap_or("").trim().to_lowercase();
    match raw.as_str() {
        "" | "png" => Ok("png".to_string()),
        "webp" => Ok("webp".to_string()),
        "jpeg" => Ok("jpeg".to_string()),
        _ => Err(format!("不支持的输出格式: {raw}（仅支持 png/webp/jpeg）")),
    }
}

pub(crate) fn normalize_background(value: Option<&str>) -> Result<String, String> {
    let raw = value.unwrap_or("").trim().to_lowercase();
    match raw.as_str() {
        "" | "auto" => Ok("auto".to_string()),
        "opaque" | "transparent" => Ok(raw),
        _ => Err(format!(
            "不支持的背景参数: {raw}（仅支持 auto/opaque/transparent）"
        )),
    }
}

pub(crate) fn normalize_tags(tags: Option<Vec<String>>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for tag in tags.unwrap_or_default() {
        let trimmed: String = tag.trim().chars().take(MAX_TAG_CHARS).collect();
        if trimmed.is_empty() {
            continue;
        }
        if seen.insert(trimmed.to_lowercase()) {
            out.push(trimmed);
            if out.len() >= MAX_TEMPLATE_TAGS {
                break;
            }
        }
    }
    out
}

pub(crate) fn append_style(prompt: &str, style: &str) -> String {
    let p = prompt.trim();
    let s = style.trim();
    if s.is_empty() {
        p.to_string()
    } else {
        format!("{p}\n\nStyle guidance: {s}")
    }
}

fn contains_any(lower: &str, keywords: &[&str]) -> bool {
    keywords.iter().any(|k| {
        if k.contains(':') {
            lower
                .split(|c: char| !c.is_ascii_digit() && c != ':')
                .any(|part| part.trim_matches(':') == *k)
        } else if k.is_ascii() {
            lower
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|word| word == *k)
        } else {
            lower.contains(k)
        }
    })
}

/// `gpt-image-2` 家族在比例为 auto 时按档位与提示词方向关键词推导上游尺寸。
pub(crate) fn infer_default_size(prompt: &str, tier: &str) -> &'static str {
    let lower = prompt.to_lowercase();
    let square = contains_any(
        &lower,
        &[
            "方图",
            "方形",
            "square",
            "1:1",
            "头像",
            "图标",
            "徽标",
            "贴纸",
            "表情包",
            "logo",
            "icon",
            "avatar",
        ],
    );
    let portrait = !square
        && contains_any(
            &lower,
            &[
                "竖版", "竖屏", "纵向", "竖向", "portrait", "vertical", "9:16", "海报", "poster",
                "封面", "cover",
            ],
        );
    let landscape = !square
        && !portrait
        && contains_any(
            &lower,
            &[
                "横版",
                "横屏",
                "横向",
                "宽屏",
                "landscape",
                "horizontal",
                "wide",
                "16:9",
                "壁纸",
                "wallpaper",
                "电影感",
                "cinematic",
                "banner",
            ],
        );

    match (tier, square, portrait, landscape) {
        ("2k", _, true, _) => "1440x2560",
        ("2k", _, _, true) => "2560x1440",
        ("2k", _, _, _) => "2048x2048",
        ("4k", _, true, _) => "2160x3840",
        ("4k", _, _, true) => "3840x2160",
        ("4k", _, _, _) => "2880x2880",
        (_, _, true, _) => "864x1536",
        (_, _, _, true) => "1536x864",
        _ => "1024x1024",
    }
}

fn magic_matches(mime: &str, bytes: &[u8]) -> bool {
    match mime {
        "image/png" => bytes.starts_with(b"\x89PNG"),
        "image/jpeg" => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        "image/gif" => bytes.starts_with(b"GIF8"),
        "image/webp" => bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        _ => false,
    }
}

/// 校验参考图 data URL：格式、声明 MIME 白名单、base64 解码、20MB 上限与魔数一致性。
pub(crate) fn validate_input_image(data_url: &str) -> Result<(), String> {
    let rest = data_url
        .get(..5)
        .filter(|prefix| prefix.eq_ignore_ascii_case("data:"))
        .map(|_| &data_url[5..])
        .ok_or_else(|| "参考图必须是 data:image/...;base64, 格式的字符串".to_string())?;
    let Some(sep) = rest.find(";base64,") else {
        return Err("参考图必须使用 base64 data URL 格式".to_string());
    };
    let mime = rest[..sep].trim().to_lowercase();
    if !matches!(
        mime.as_str(),
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    ) {
        return Err(format!("不支持的参考图类型: {mime}"));
    }
    let b64 = rest[sep + ";base64,".len()..].trim();
    if b64.len() > MAX_IMAGE_BYTES.div_ceil(3) * 4 {
        return Err("单张参考图大小不能超过 20MB".to_string());
    }
    let bytes = STANDARD
        .decode(b64)
        .map_err(|_| "参考图 base64 解码失败".to_string())?;
    if bytes.is_empty() {
        return Err("参考图内容为空".to_string());
    }
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err("单张参考图大小不能超过 20MB".to_string());
    }
    if !magic_matches(&mime, &bytes) {
        return Err(format!("参考图文件内容与声明格式 {mime} 不符"));
    }
    Ok(())
}

fn validate_prompt(prompt: &str) -> Result<String, String> {
    let trimmed = prompt.trim().to_string();
    let len = trimmed.chars().count();
    if len == 0 {
        return Err("提示词不能为空".to_string());
    }
    if len > PROMPT_MAX_CHARS {
        return Err(format!("提示词不能超过 {PROMPT_MAX_CHARS} 个字符"));
    }
    Ok(trimmed)
}

fn normalize_style(value: Option<&str>) -> Result<String, String> {
    let style = value.unwrap_or_default().trim();
    if style.chars().count() > MAX_STYLE_CHARS {
        return Err(format!("风格词不能超过 {MAX_STYLE_CHARS} 个字符"));
    }
    Ok(style.to_owned())
}

pub(crate) fn validate_and_normalize_job(req: &CreateJobRequest) -> Result<NormalizedJob, String> {
    let prompt = validate_prompt(&req.prompt)?;
    let model = normalize_studio_model(req.model.as_deref());
    let size = validate_size(&model, req.size.as_deref())?;
    let quality = normalize_quality(&model, req.quality.as_deref())?;
    let output_format = normalize_output_format(req.output_format.as_deref())?;
    let background = normalize_background(req.background.as_deref())?;
    let style = normalize_style(req.style.as_deref())?;

    let input_images = req.input_images.as_deref().unwrap_or(&[]);
    if input_images.len() > MAX_INPUT_IMAGES {
        return Err(format!("参考图数量不能超过 {MAX_INPUT_IMAGES} 张"));
    }
    for img in input_images {
        validate_input_image(img)?;
    }

    let mode = if input_images.is_empty() {
        "generate"
    } else {
        "edit"
    };
    Ok(NormalizedJob {
        params: JobParams {
            prompt,
            model,
            size,
            quality,
            output_format,
            background,
            style,
        },
        mode: mode.to_string(),
        template_id: req.template_id.filter(|id| *id > 0),
    })
}

pub(crate) fn normalize_template_input(
    input: &TemplateUpsert,
) -> Result<NormalizedTemplateInput, String> {
    let prompt = validate_prompt(&input.prompt)?;
    let raw_name = input.name.as_deref().unwrap_or("").trim();
    if raw_name.chars().count() > MAX_NAME_CHARS {
        return Err(format!("模板名称不能超过 {MAX_NAME_CHARS} 个字符"));
    }
    let name = if raw_name.is_empty() {
        prompt.chars().take(24).collect::<String>()
    } else {
        raw_name.to_string()
    };
    let model = normalize_studio_model(input.model.as_deref());
    let size = validate_size(&model, input.size.as_deref())?;
    let quality = normalize_quality(&model, input.quality.as_deref())?;
    let output_format = normalize_output_format(input.output_format.as_deref())?;
    let background = normalize_background(input.background.as_deref())?;
    let style = normalize_style(input.style.as_deref())?;
    let tags = normalize_tags(input.tags.clone());

    Ok(NormalizedTemplateInput {
        name: if name.is_empty() {
            "未命名模板".to_string()
        } else {
            name
        },
        prompt,
        model,
        size,
        quality,
        output_format,
        background,
        style,
        tags,
        favorite: input.favorite.unwrap_or(false),
    })
}

/// 构造发给 Codex Responses 上游的完整请求体。
pub(crate) fn build_upstream_body(
    driver_model: &str,
    job: &NormalizedJob,
    input_images: &[String],
) -> Value {
    let (base, tier) = split_size_alias(&job.params.model);
    let mut tool = json!({
        "type": "image_generation",
        "action": job.mode,
        "model": base,
        "output_format": job.params.output_format,
    });
    if job.params.quality != "auto" {
        tool["quality"] = Value::String(job.params.quality.clone());
    }
    if job.params.background != "auto" {
        tool["background"] = Value::String(job.params.background.clone());
    }
    if job.params.size != "auto" {
        tool["size"] = Value::String(job.params.size.clone());
    } else if is_2_family(&base) {
        tool["size"] = Value::String(infer_default_size(&job.params.prompt, tier).to_string());
    }

    let mut content = vec![json!({
        "type": "input_text",
        "text": append_style(&job.params.prompt, &job.params.style),
    })];
    for img in input_images {
        if !img.trim().is_empty() {
            content.push(json!({"type": "input_image", "image_url": img}));
        }
    }

    json!({
        "model": driver_model,
        "instructions": "",
        "stream": true,
        "store": false,
        "parallel_tool_calls": true,
        "reasoning": { "summary": "auto" },
        "include": ["reasoning.encrypted_content"],
        "tool_choice": { "type": "image_generation" },
        "tools": [tool],
        "input": [{
            "type": "message",
            "role": "user",
            "content": content,
        }],
    })
}

/// 直接从图片二进制头解析宽高（PNG / JPEG / WebP / GIF），失败返回 `(0, 0)`。
pub(crate) fn image_dimensions(data: &[u8]) -> (u32, u32) {
    if data.len() >= 24 && data.starts_with(b"\x89PNG\r\n\x1a\n") {
        let w = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
        let h = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
        return (w, h);
    }
    if data.len() >= 10 && data.starts_with(b"GIF8") {
        let w = u16::from_le_bytes([data[6], data[7]]) as u32;
        let h = u16::from_le_bytes([data[8], data[9]]) as u32;
        return (w, h);
    }
    if data.len() >= 4 && data.starts_with(&[0xFF, 0xD8]) {
        let mut pos = 2usize;
        while pos + 4 <= data.len() {
            if data[pos] != 0xFF {
                pos += 1;
                continue;
            }
            while pos < data.len() && data[pos] == 0xFF {
                pos += 1;
            }
            if pos >= data.len() {
                break;
            }
            let marker = data[pos];
            pos += 1;
            if marker == 0xD8 || marker == 0xD9 || (0xD0..=0xD7).contains(&marker) {
                continue;
            }
            if pos + 2 > data.len() {
                break;
            }
            let seg_len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
            if seg_len < 2 {
                break;
            }
            if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                if pos + 7 <= data.len() {
                    let h = u16::from_be_bytes([data[pos + 3], data[pos + 4]]) as u32;
                    let w = u16::from_be_bytes([data[pos + 5], data[pos + 6]]) as u32;
                    return (w, h);
                }
                break;
            }
            pos += seg_len;
        }
        return (0, 0);
    }
    if data.len() >= 30 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        match &data[12..16] {
            b"VP8X" => {
                let w = 1
                    + u32::from(data[24])
                    + (u32::from(data[25]) << 8)
                    + (u32::from(data[26]) << 16);
                let h = 1
                    + u32::from(data[27])
                    + (u32::from(data[28]) << 8)
                    + (u32::from(data[29]) << 16);
                return (w, h);
            }
            b"VP8L" if data.len() >= 25 && data[20] == 0x2F => {
                let bits = u32::from_le_bytes([data[21], data[22], data[23], data[24]]);
                return ((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1);
            }
            b"VP8 "
                if data.len() >= 30 && data[23] == 0x9D && data[24] == 0x01 && data[25] == 0x2A =>
            {
                let w = u16::from_le_bytes([data[26], data[27]]) & 0x3FFF;
                let h = u16::from_le_bytes([data[28], data[29]]) & 0x3FFF;
                return (w as u32, h as u32);
            }
            _ => {}
        }
    }
    (0, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_png_b64(w: u32, h: u32) -> String {
        let mut png = vec![0u8; 24];
        png[0..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        png[12..16].copy_from_slice(b"IHDR");
        png[16..20].copy_from_slice(&w.to_be_bytes());
        png[20..24].copy_from_slice(&h.to_be_bytes());
        format!("data:image/png;base64,{}", STANDARD.encode(png))
    }

    #[test]
    fn auto_size_accepts_colon_separators() {
        assert_eq!(infer_default_size("style:landscape", "1k"), "1536x864");
        assert_eq!(infer_default_size("ratio:16:9", "1k"), "1536x864");
        assert_eq!(infer_default_size("11:10 landscape", "1k"), "1536x864");
    }

    #[test]
    fn model_and_tier_split_compose() {
        assert_eq!(
            split_size_alias("gpt-image-2-2k"),
            ("gpt-image-2".into(), "2k")
        );
        assert_eq!(
            split_size_alias(" gpt-image-2.6-sunburst-4k "),
            ("gpt-image-2.6-sunburst".into(), "4k")
        );
        assert_eq!(
            split_size_alias("gpt-image-2"),
            ("gpt-image-2".into(), "1k")
        );
        assert_eq!(
            normalize_studio_model(Some("gpt-image-2-4k")),
            "gpt-image-2-4k"
        );
        assert_eq!(
            normalize_studio_model(Some("claude-sonnet-4-5")),
            "gpt-image-2.6-sunburst"
        );
        assert_eq!(normalize_studio_model(None), "gpt-image-2.6-sunburst");
        assert_eq!(normalize_studio_model(Some("")), "gpt-image-2.6-sunburst");
        assert_eq!(
            compose_model("gpt-image-2.5-flare", "2k"),
            "gpt-image-2.5-flare-2k"
        );
    }

    #[test]
    fn known_models_are_canonical_but_custom_names_survive() {
        assert_eq!(
            normalize_studio_model(Some("GPT-IMAGE-2.6-SUNBURST-4K")),
            "gpt-image-2.6-sunburst-4k"
        );
        assert_eq!(
            normalize_studio_model(Some("gpt-image-Custom-2K")),
            "gpt-image-Custom-2k"
        );
    }

    #[test]
    fn auto_size_matches_whole_keywords() {
        for (prompt, size) in [
            ("16:9 Silicon Valley landscape", "1536x864"),
            ("discover a wide valley", "1536x864"),
            ("logo, landscape", "1024x1024"),
            ("画一张竖版海报", "864x1536"),
            ("比例16:9", "1536x864"),
        ] {
            assert_eq!(infer_default_size(prompt, "1k"), size, "{prompt}");
        }
    }

    #[test]
    fn size_validation_matrix() {
        assert_eq!(validate_size("gpt-image-2", Some("auto")).unwrap(), "auto");
        assert_eq!(
            validate_size("gpt-image-2", Some("1536x864")).unwrap(),
            "1536x864"
        );
        assert_eq!(
            validate_size("gpt-image-2-4k", Some("2880x2880")).unwrap(),
            "2880x2880"
        );
        // 非 16 倍数
        assert!(validate_size("gpt-image-2", Some("1025x1024")).is_err());
        // 超像素 2880*2880=8,294,400 刚好允许，3072x3072 超上限
        assert!(validate_size("gpt-image-2", Some("3072x3072")).is_err());
        // 超 3:1 比例 3024x1008 是 3:1 允许，3120x1008 超
        assert!(validate_size("gpt-image-2", Some("3024x1008")).is_ok());
        assert!(validate_size("gpt-image-2", Some("3120x1008")).is_err());
        // 畸形
        assert!(validate_size("gpt-image-2", Some("abc")).is_err());
        assert!(validate_size("gpt-image-2", Some("0x1024")).is_err());
        // 非 2 家族仅校验正整数 WxH（非 16 倍数也允许）
        assert_eq!(
            validate_size("gpt-image-1.5", Some("1536x1024")).unwrap(),
            "1536x1024"
        );
        assert!(validate_size("gpt-image-1.5", Some("foo")).is_err());
    }

    #[test]
    fn quality_format_background_matrix() {
        assert_eq!(
            normalize_quality("gpt-image-2", Some("xhigh")).unwrap(),
            "high"
        );
        assert_eq!(
            normalize_quality("gpt-image-2", Some("max")).unwrap(),
            "high"
        );
        assert_eq!(
            normalize_quality("gpt-image-2.5-flare", Some("xhigh")).unwrap(),
            "xhigh"
        );
        assert_eq!(
            normalize_quality("gpt-image-2.6-sunburst", Some("max")).unwrap(),
            "max"
        );
        assert_eq!(
            normalize_quality("gpt-image-2.6", Some("MAX")).unwrap(),
            "max"
        );
        assert_eq!(normalize_quality("gpt-image-2", Some("")).unwrap(), "auto");
        assert!(normalize_quality("gpt-image-2.6", Some("ultra")).is_err());

        assert_eq!(normalize_output_format(None).unwrap(), "png");
        assert_eq!(normalize_output_format(Some("WebP")).unwrap(), "webp");
        assert!(normalize_output_format(Some("bmp")).is_err());

        assert_eq!(normalize_background(None).unwrap(), "auto");
        assert_eq!(
            normalize_background(Some("transparent")).unwrap(),
            "transparent"
        );
        assert!(normalize_background(Some("clear")).is_err());
    }

    #[test]
    fn tags_and_style_normalization() {
        let tags = normalize_tags(Some(vec![
            " 人像 ".into(),
            "人像".into(),
            "".into(),
            "风景".into(),
            "a".repeat(50),
            "b".into(),
            "c".into(),
            "d".into(),
            "e".into(),
            "f".into(),
            "g".into(),
            "h".into(),
            "i".into(),
            "j".into(),
            "k".into(),
        ]));
        assert_eq!(tags.len(), MAX_TEMPLATE_TAGS);
        assert_eq!(tags[0], "人像");
        assert_eq!(tags[2].chars().count(), MAX_TAG_CHARS);

        assert_eq!(append_style(" 一只猫 ", ""), "一只猫");
        assert_eq!(
            append_style("一只猫", " cinematic "),
            "一只猫\n\nStyle guidance: cinematic"
        );
    }

    #[test]
    fn input_image_validation_rules() {
        assert!(validate_input_image(&tiny_png_b64(16, 16)).is_ok());
        // 声明 png 但内容不是 PNG 魔数
        let fake = format!("data:image/png;base64,{}", STANDARD.encode(b"not a png"));
        assert!(validate_input_image(&fake).is_err());
        // 不支持的 MIME
        let svg = format!("data:image/svg+xml;base64,{}", STANDARD.encode(b"<svg/>"));
        assert!(validate_input_image(&svg).is_err());
        // 非 base64
        assert!(validate_input_image("https://example.com/a.png").is_err());
        // 超 20MB
        let huge = vec![0x89u8, b'P', b'N', b'G'];
        let mut payload = huge.clone();
        payload.resize(MAX_IMAGE_BYTES + 1, 0);
        let huge_url = format!("data:image/png;base64,{}", STANDARD.encode(payload));
        assert!(validate_input_image(&huge_url).is_err());
    }

    #[test]
    fn style_limit_applies_to_jobs_and_templates() {
        for (count, valid) in [(2000, true), (2001, false)] {
            let style = Some("𠮷".repeat(count));
            let job = CreateJobRequest {
                prompt: "测试".into(),
                style: style.clone(),
                ..Default::default()
            };
            let template = TemplateUpsert {
                prompt: "测试".into(),
                style,
                ..Default::default()
            };
            assert_eq!(validate_and_normalize_job(&job).is_ok(), valid);
            assert_eq!(normalize_template_input(&template).is_ok(), valid);
        }
    }

    #[test]
    fn job_validation_boundaries() {
        let mut req = CreateJobRequest {
            prompt: "  一只狸花猫  ".into(),
            model: Some("unknown-model".into()),
            size: Some("1024x1024".into()),
            quality: Some("high".into()),
            output_format: None,
            background: None,
            style: None,
            template_id: Some(5),
            input_images: None,
        };
        let job = validate_and_normalize_job(&req).unwrap();
        assert_eq!(job.params.prompt, "一只狸花猫");
        assert_eq!(job.params.model, "gpt-image-2.6-sunburst");
        assert_eq!(job.params.output_format, "png");
        assert_eq!(job.params.background, "auto");
        assert_eq!(job.mode, "generate");
        assert_eq!(job.template_id, Some(5));

        req.model = None;
        assert_eq!(
            validate_and_normalize_job(&req).unwrap().params.model,
            "gpt-image-2.6-sunburst"
        );

        req.prompt = "".into();
        assert!(validate_and_normalize_job(&req).is_err());
        req.prompt = "字".repeat(PROMPT_MAX_CHARS + 1);
        assert!(validate_and_normalize_job(&req).is_err());
        req.prompt = "字".repeat(PROMPT_MAX_CHARS);
        assert!(validate_and_normalize_job(&req).is_ok());

        // 超过 10 张参考图
        req.input_images = Some(vec![tiny_png_b64(16, 16); 11]);
        assert!(validate_and_normalize_job(&req).is_err());
        req.input_images = Some(vec![tiny_png_b64(16, 16); 2]);
        let edit = validate_and_normalize_job(&req).unwrap();
        assert_eq!(edit.mode, "edit");
    }

    #[test]
    fn template_input_rules() {
        let input = TemplateUpsert {
            prompt: "  长提示词测试名称超过二十四字的情况应该被自动截断到二十四字以内哦  ".into(),
            tags: Some(vec!["A".into(), "a".into(), "B".into()]),
            ..Default::default()
        };
        let norm = normalize_template_input(&input).unwrap();
        assert_eq!(norm.name.chars().count(), 24);
        assert_eq!(norm.tags, vec!["A".to_string(), "B".to_string()]);

        let long_name = TemplateUpsert {
            prompt: "ok".into(),
            name: Some("x".repeat(101)),
            ..Default::default()
        };
        assert!(normalize_template_input(&long_name).is_err());
    }

    #[test]
    fn upstream_body_mapping_all_tiers_and_ratios() {
        let ratios = [
            ["1024x1024", "2048x2048", "2880x2880"],
            ["1536x864", "2560x1440", "3840x2160"],
            ["864x1536", "1440x2560", "2160x3840"],
        ];
        for row in ratios.iter() {
            for (t_idx, suffix) in ["", "-2k", "-4k"].iter().enumerate() {
                let model = format!("gpt-image-2{suffix}");
                let req = CreateJobRequest {
                    prompt: "一只猫".into(),
                    model: Some(model),
                    size: Some(row[t_idx].to_string()),
                    quality: Some("high".into()),
                    output_format: Some("webp".into()),
                    background: Some("opaque".into()),
                    style: Some("cinematic".into()),
                    ..Default::default()
                };
                let job = validate_and_normalize_job(&req).unwrap();
                let imgs = vec!["data:image/png;base64,AA".to_string()];
                let body = build_upstream_body("gpt-5.6-luna", &job, &imgs);
                assert_eq!(body["model"], "gpt-5.6-luna");
                assert_eq!(body["stream"], true);
                assert_eq!(body["store"], false);
                assert_eq!(body["tool_choice"]["type"], "image_generation");
                assert_eq!(body["tools"].as_array().unwrap().len(), 1);
                let tool = &body["tools"][0];
                assert_eq!(tool["model"], "gpt-image-2");
                assert_eq!(tool["action"], "generate");
                assert_eq!(tool["size"], row[t_idx]);
                assert_eq!(tool["quality"], "high");
                assert_eq!(tool["background"], "opaque");
                assert_eq!(tool["output_format"], "webp");
                let content = body["input"][0]["content"].as_array().unwrap();
                assert_eq!(content.len(), 2);
                assert_eq!(content[0]["type"], "input_text");
                assert_eq!(content[0]["text"], "一只猫\n\nStyle guidance: cinematic");
                assert_eq!(content[1]["type"], "input_image");
            }
        }
    }

    #[test]
    fn upstream_body_auto_and_explicit_size_precedence() {
        // 显式 size 优先于 -4k 后缀
        let req = CreateJobRequest {
            prompt: "一只猫".into(),
            model: Some("gpt-image-2-4k".into()),
            size: Some("1024x1024".into()),
            ..Default::default()
        };
        let job = validate_and_normalize_job(&req).unwrap();
        let body = build_upstream_body("gpt-5.6-luna", &job, &[]);
        let tool = &body["tools"][0];
        assert_eq!(tool["model"], "gpt-image-2");
        assert_eq!(tool["size"], "1024x1024");
        assert!(tool.get("quality").is_none());
        assert!(tool.get("background").is_none());
        assert_eq!(tool["output_format"], "png");

        // auto + 关键词方向推导
        let cases = [
            ("手机壁纸风景", "-2k", "2560x1440"),
            ("海报封面设计", "-4k", "2160x3840"),
            ("cute sticker icon", "-2k", "2048x2048"),
        ];
        for (prompt, model_suffix, expected) in cases {
            let req = CreateJobRequest {
                prompt: prompt.into(),
                model: Some(format!("gpt-image-2{model_suffix}")),
                size: Some("auto".into()),
                ..Default::default()
            };
            let job = validate_and_normalize_job(&req).unwrap();
            let body = build_upstream_body("gpt-5.6-luna", &job, &[]);
            assert_eq!(body["tools"][0]["size"], expected, "prompt={prompt}");
        }
        // 默认无关键词 square
        let req = CreateJobRequest {
            prompt: "一只猫".into(),
            model: Some("gpt-image-2-4k".into()),
            size: Some("auto".into()),
            ..Default::default()
        };
        let job = validate_and_normalize_job(&req).unwrap();
        let body = build_upstream_body("gpt-5.6-luna", &job, &[]);
        assert_eq!(body["tools"][0]["size"], "2880x2880");

        // 非 2 前缀 + auto 不写 size，edit action 正确
        let req = CreateJobRequest {
            prompt: "重绘".into(),
            model: Some("gpt-image-1.5".into()),
            input_images: Some(vec!["a".into(), "b".into()]),
            ..Default::default()
        };
        // 这里的 a/b 不是合法 data URL，直接构造 NormalizedJob 测 body
        assert!(validate_and_normalize_job(&req).is_err());
        let job = NormalizedJob {
            params: JobParams {
                prompt: "重绘".into(),
                model: "gpt-image-1.5".into(),
                size: "auto".into(),
                quality: "auto".into(),
                output_format: "png".into(),
                background: "auto".into(),
                style: String::new(),
            },
            mode: "edit".to_string(),
            template_id: None,
        };
        let body = build_upstream_body(
            "gpt-5.5",
            &job,
            &[
                "data:image/png;base64,A".into(),
                "data:image/png;base64,B".into(),
            ],
        );
        assert_eq!(body["tools"][0]["action"], "edit");
        assert!(body["tools"][0].get("size").is_none());
        assert_eq!(body["input"][0]["content"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn dimensions_parsing_formats() {
        // PNG
        let mut png = vec![0u8; 24];
        png[0..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        png[16..20].copy_from_slice(&1024u32.to_be_bytes());
        png[20..24].copy_from_slice(&1536u32.to_be_bytes());
        assert_eq!(image_dimensions(&png), (1024, 1536));

        // JPEG SOF0
        let jpeg = [
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x05,
            0xDC, 0x07, 0x80, 0x03, 0x01, 0x11, 0x00,
        ];
        assert_eq!(image_dimensions(&jpeg), (1920, 1500));

        // GIF89a
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&320u16.to_le_bytes());
        gif.extend_from_slice(&240u16.to_le_bytes());
        assert_eq!(image_dimensions(&gif), (320, 240));

        // WebP VP8X
        let mut webp = b"RIFF".to_vec();
        webp.extend_from_slice(&30u32.to_le_bytes());
        webp.extend_from_slice(b"WEBPVP8X");
        webp.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0]);
        webp.push(0xFF);
        webp.push(0x03);
        webp.push(0x00); // 1024-1 = 0x3FF → [0xFF, 0x03, 0x00]
        webp.push(0xFF);
        webp.push(0x07);
        webp.push(0x00); // 2048-1 = 0x7FF → [0xFF, 0x07, 0x00]
        assert_eq!(image_dimensions(&webp), (1024, 2048));

        assert_eq!(image_dimensions(b"unknown"), (0, 0));
    }
}
