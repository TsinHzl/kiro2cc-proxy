// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Admin「对话」页的会话存储
//!
//! 每个会话一个文件：`<dir>/<uuid>.json`，用原子写入落盘。会话之间互不影响：
//! 保存一个会话不会重写其他会话，单个文件损坏也只影响它自己。
//! 内存里只保留元数据索引（标题、时间、消息条数），消息正文按需从磁盘读取。
//!
//! 消息内容对后端是不透明的 JSON（由前端定义结构），这里只校验它是对象数组。

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use parking_lot::Mutex;
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::common::fs::atomic_write;

/// 标题最多保留的字符数
pub const MAX_TITLE_CHARS: usize = 120;
/// 单个会话最多保留的消息条数
pub const MAX_MESSAGES: usize = 5000;
/// 最多保留的会话数
pub const MAX_SESSIONS: usize = 1000;

/// 完整会话（磁盘格式，同时是 GET 单个会话的响应）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSession {
    pub id: String,
    pub title: String,
    /// 创建时间（Unix 毫秒）
    pub created_at: i64,
    /// 最近一次保存时间（Unix 毫秒）
    pub updated_at: i64,
    /// 是否置顶（旧数据缺省为 false）
    #[serde(default)]
    pub pinned: bool,
    pub messages: Vec<Value>,
}

/// 会话元数据（列表项）
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatSessionMeta {
    pub id: String,
    pub title: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub pinned: bool,
    pub message_count: usize,
}

/// 启动扫描用：只解析元数据字段，消息数组用 IgnoredAny 跳过，避免为每个会话分配完整消息树
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionHeader {
    id: String,
    title: String,
    created_at: i64,
    updated_at: i64,
    #[serde(default)]
    pinned: bool,
    messages: Vec<IgnoredAny>,
}

/// 搜索结果单条命中：会话元数据 + 命中位置说明
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSessionSearchHit {
    /// 会话元数据（前端沿用列表项渲染）
    #[serde(flatten)]
    pub meta: ChatSessionMeta,
    /// 命中来源：`title` 或 `content`
    pub matched: SearchMatchKind,
    /// 命中片段（标题命中时为空）；前后各截取若干字符
    pub snippet: String,
    /// 片段内命中词起始下标（字符数，用于前端高亮；标题命中为 None）
    pub snippet_start: Option<usize>,
    /// 片段内命中词长度（字符数，用于前端高亮；标题命中为 None）
    pub snippet_len: Option<usize>,
}

/// 命中来源
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchMatchKind {
    Title,
    Content,
}

/// 单个会话最多返回的正文命中条数，避免长会话刷屏
const SEARCH_HITS_PER_SESSION: usize = 3;
/// 片段在命中词前后各保留的字符数
const SEARCH_SNIPPET_PADDING: usize = 40;
/// 搜索关键词最大长度（字符），超出直接截断，避免超长输入放大扫描成本
pub const MAX_SEARCH_QUERY_CHARS: usize = 100;

/// 搜索专用的会话投影：只解析 `messages` 的文本字段，附件 base64 等无关字段由 serde 跳过，不建树
#[derive(Deserialize)]
struct SearchSession {
    #[serde(default)]
    messages: Vec<SearchMessage>,
}

/// 搜索专用的消息投影：只取两个文本字段；非字符串（旧数据 / 附件数组）按 None 处理
#[derive(Deserialize, Default)]
struct SearchMessage {
    #[serde(default, deserialize_with = "string_or_none")]
    content: Option<String>,
    #[serde(default, deserialize_with = "string_or_none")]
    reasoning: Option<String>,
}

/// 只接受 JSON 字符串，其余类型（数组 / 对象 / null）一律视为无文本，不让单条坏数据毁掉整个会话
fn string_or_none<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    Ok(value.as_str().map(str::to_owned))
}

#[derive(Debug)]
pub enum ChatSessionError {
    NotFound,
    /// 请求内容不合法（id 格式、消息结构、数量超限等）
    Invalid(String),
    Io(String),
}

impl fmt::Display for ChatSessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => write!(f, "会话不存在"),
            Self::Invalid(msg) => write!(f, "{}", msg),
            Self::Io(msg) => write!(f, "会话读写失败: {}", msg),
        }
    }
}

impl std::error::Error for ChatSessionError {}

pub struct ChatSessionStore {
    dir: PathBuf,
    /// 元数据索引。同时充当写锁：持锁期间完成「写文件 + 更新索引」，保证两者一致
    index: Mutex<HashMap<String, ChatSessionMeta>>,
}

/// 只接受标准小写带连字符的 UUID，既是校验也是防路径穿越
fn valid_id(id: &str) -> bool {
    uuid::Uuid::parse_str(id)
        .map(|u| u.hyphenated().to_string() == id)
        .unwrap_or(false)
}

fn normalize_title(title: &str) -> String {
    title.trim().chars().take(MAX_TITLE_CHARS).collect()
}

fn validate_messages(messages: &[Value]) -> Result<(), ChatSessionError> {
    if messages.len() > MAX_MESSAGES {
        return Err(ChatSessionError::Invalid(format!(
            "单个会话最多保存 {} 条消息",
            MAX_MESSAGES
        )));
    }
    if messages.iter().any(|m| !m.is_object()) {
        return Err(ChatSessionError::Invalid("messages 必须是对象数组".into()));
    }
    Ok(())
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl ChatSessionStore {
    /// 加载目录（不存在则创建），扫描已有会话建立索引。无法解析的文件跳过并告警，不阻止启动
    pub fn load(dir: impl AsRef<Path>) -> anyhow::Result<Self> {
        let dir = dir.as_ref().to_path_buf();
        fs::create_dir_all(&dir)?;

        let mut index = HashMap::new();
        for entry in fs::read_dir(&dir)? {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    tracing::warn!("读取对话会话目录条目失败，已跳过: {}", e);
                    continue;
                }
            };
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let stem_ok = path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(valid_id)
                .unwrap_or(false);
            if !stem_ok {
                continue;
            }
            let header = fs::read(&path)
                .map_err(anyhow::Error::from)
                .and_then(|bytes| {
                    serde_json::from_slice::<SessionHeader>(&bytes).map_err(Into::into)
                });
            match header {
                Ok(h) if path.file_stem().and_then(|s| s.to_str()) == Some(h.id.as_str()) => {
                    index.insert(
                        h.id.clone(),
                        ChatSessionMeta {
                            id: h.id,
                            title: h.title,
                            created_at: h.created_at,
                            updated_at: h.updated_at,
                            pinned: h.pinned,
                            message_count: h.messages.len(),
                        },
                    );
                }
                Ok(_) => {
                    tracing::warn!("对话会话文件 id 与文件名不一致，已跳过: {}", path.display())
                }
                Err(e) => tracing::warn!("对话会话文件解析失败，已跳过 {}: {}", path.display(), e),
            }
        }
        tracing::info!("已加载 {} 个对话会话", index.len());

        Ok(Self {
            dir,
            index: Mutex::new(index),
        })
    }

    fn path_of(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{}.json", id))
    }

    fn write_session(&self, session: &ChatSession) -> Result<(), ChatSessionError> {
        let bytes = serde_json::to_vec(session).map_err(|e| ChatSessionError::Io(e.to_string()))?;
        atomic_write(&self.path_of(&session.id), &bytes)
            .map_err(|e| ChatSessionError::Io(e.to_string()))
    }

    /// 置顶会话排在最前，同组内按最近更新时间倒序
    pub fn list(&self) -> Vec<ChatSessionMeta> {
        let mut items: Vec<_> = self.index.lock().values().cloned().collect();
        items.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        items
    }

    /// 按标题与消息正文搜索（大小写不敏感）
    ///
    /// 只读磁盘、不写索引：会话正文不在内存里，逐个读文件并只解析 `messages` 的
    /// 文本字段。单个会话最多返回 `SEARCH_HITS_PER_SESSION` 条正文命中；
    /// 标题命中优先于正文命中，同组内沿用 `list` 的排序（置顶 → 最近更新）。
    /// 空关键词返回空结果，由调用方决定是否短路。
    pub fn search(&self, query: &str) -> Vec<ChatSessionSearchHit> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let needle: String = needle.chars().take(MAX_SEARCH_QUERY_CHARS).collect();

        let mut hits: Vec<ChatSessionSearchHit> = Vec::new();
        for meta in self.list() {
            if meta.title.to_lowercase().contains(&needle) {
                hits.push(ChatSessionSearchHit {
                    matched: SearchMatchKind::Title,
                    snippet: String::new(),
                    snippet_start: None,
                    snippet_len: None,
                    meta,
                });
                continue;
            }
            // 读盘失败（文件被外部删除 / 损坏）跳过该会话，不中断整体搜索
            let Ok(bytes) = fs::read(self.path_of(&meta.id)) else {
                continue;
            };
            let Ok(session) = serde_json::from_slice::<SearchSession>(&bytes) else {
                continue;
            };
            for hit in content_hits(&session.messages, &needle) {
                hits.push(ChatSessionSearchHit {
                    meta: meta.clone(),
                    matched: SearchMatchKind::Content,
                    snippet: hit.snippet,
                    snippet_start: Some(hit.start),
                    snippet_len: Some(hit.len),
                });
            }
        }
        // 稳定排序：标题命中组整体前移，组内保持 list() 的排序（置顶 → 最近更新）
        hits.sort_by_key(|hit| hit.matched == SearchMatchKind::Content);
        hits
    }

    pub fn get(&self, id: &str) -> Result<ChatSession, ChatSessionError> {
        if !valid_id(id) {
            return Err(ChatSessionError::NotFound);
        }
        if !self.index.lock().contains_key(id) {
            return Err(ChatSessionError::NotFound);
        }
        let bytes = match fs::read(self.path_of(id)) {
            Ok(bytes) => bytes,
            // 与 delete/clear 对齐：文件已被外部删除按「不存在」处理，并清掉索引里的残留项
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.index.lock().remove(id);
                return Err(ChatSessionError::NotFound);
            }
            Err(e) => return Err(ChatSessionError::Io(e.to_string())),
        };
        serde_json::from_slice(&bytes).map_err(|e| ChatSessionError::Io(e.to_string()))
    }

    pub fn create(
        &self,
        title: &str,
        messages: Vec<Value>,
    ) -> Result<ChatSessionMeta, ChatSessionError> {
        validate_messages(&messages)?;
        let mut index = self.index.lock();
        if index.len() >= MAX_SESSIONS {
            return Err(ChatSessionError::Invalid(format!(
                "最多保存 {} 个会话，请先删除部分历史会话",
                MAX_SESSIONS
            )));
        }
        let now = now_ms();
        let session = ChatSession {
            id: uuid::Uuid::new_v4().hyphenated().to_string(),
            title: normalize_title(title),
            created_at: now,
            updated_at: now,
            pinned: false,
            messages,
        };
        self.write_session(&session)?;
        let meta = meta_of(&session);
        index.insert(session.id.clone(), meta.clone());
        Ok(meta)
    }

    /// 整体替换消息；`title` / `pinned` 为 None 时保留原值
    pub fn update(
        &self,
        id: &str,
        title: Option<&str>,
        pinned: Option<bool>,
        messages: Vec<Value>,
    ) -> Result<ChatSessionMeta, ChatSessionError> {
        if !valid_id(id) {
            return Err(ChatSessionError::NotFound);
        }
        validate_messages(&messages)?;
        let mut index = self.index.lock();
        let existing = index.get(id).ok_or(ChatSessionError::NotFound)?;
        let session = ChatSession {
            id: id.to_string(),
            title: title
                .map(normalize_title)
                .unwrap_or_else(|| existing.title.clone()),
            created_at: existing.created_at,
            updated_at: now_ms(),
            pinned: pinned.unwrap_or(existing.pinned),
            messages,
        };
        self.write_session(&session)?;
        let meta = meta_of(&session);
        index.insert(session.id.clone(), meta.clone());
        Ok(meta)
    }

    /// 仅修改会话元数据（标题 / 置顶状态），保留原有消息与更新时间
    pub fn update_meta(
        &self,
        id: &str,
        title: Option<&str>,
        pinned: Option<bool>,
    ) -> Result<ChatSessionMeta, ChatSessionError> {
        if !valid_id(id) {
            return Err(ChatSessionError::NotFound);
        }
        let mut index = self.index.lock();
        if !index.contains_key(id) {
            return Err(ChatSessionError::NotFound);
        }
        let bytes = match fs::read(self.path_of(id)) {
            Ok(bytes) => bytes,
            // 与 get/delete/clear 对齐：文件已被外部删除按「不存在」处理，并清掉索引里的残留项
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                index.remove(id);
                return Err(ChatSessionError::NotFound);
            }
            Err(e) => return Err(ChatSessionError::Io(e.to_string())),
        };
        let mut session: ChatSession =
            serde_json::from_slice(&bytes).map_err(|e| ChatSessionError::Io(e.to_string()))?;
        if let Some(t) = title {
            session.title = normalize_title(t);
        }
        if let Some(p) = pinned {
            session.pinned = p;
        }
        self.write_session(&session)?;
        let meta = meta_of(&session);
        index.insert(session.id.clone(), meta.clone());
        Ok(meta)
    }

    pub fn delete(&self, id: &str) -> Result<(), ChatSessionError> {
        if !valid_id(id) {
            return Err(ChatSessionError::NotFound);
        }
        let mut index = self.index.lock();
        if !index.contains_key(id) {
            return Err(ChatSessionError::NotFound);
        }
        match fs::remove_file(self.path_of(id)) {
            Ok(()) => {}
            // 文件已被外部删除：索引里的残留项一并清掉即可
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(ChatSessionError::Io(e.to_string())),
        }
        index.remove(id);
        Ok(())
    }

    /// 删除全部会话，返回删除的个数。中途失败时已删除的保持删除，其余仍在索引中
    pub fn clear(&self) -> Result<usize, ChatSessionError> {
        let mut index = self.index.lock();
        let ids: Vec<String> = index.keys().cloned().collect();
        let mut removed = 0;
        for id in ids {
            match fs::remove_file(self.path_of(&id)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(ChatSessionError::Io(e.to_string())),
            }
            index.remove(&id);
            removed += 1;
        }
        Ok(removed)
    }
}

fn meta_of(s: &ChatSession) -> ChatSessionMeta {
    ChatSessionMeta {
        id: s.id.clone(),
        title: s.title.clone(),
        created_at: s.created_at,
        updated_at: s.updated_at,
        pinned: s.pinned,
        message_count: s.messages.len(),
    }
}

/// 在消息数组里找正文命中，返回 `(片段, 片段内命中起点字符下标, 命中词字符长度)`
///
/// 消息结构由前端定义，后端只按约定字段取文本：`content` 为可见正文，
/// `reasoning` 为思考内容；两者都按字符串处理，非字符串（旧数据 / 附件等）跳过。
/// 每个会话最多返回 `SEARCH_HITS_PER_SESSION` 条，命中词已小写化后传入。
///
/// 同一片段（例如正文与思考内容来自同一段上下文）只返回一次：
/// 同一会话里重复的片段对用户没有信息量，只会挤占列表空间。
fn content_hits(messages: &[SearchMessage], needle: &str) -> Vec<ContentHit> {
    let mut hits: Vec<ContentHit> = Vec::new();
    for message in messages {
        for text in [message.content.as_deref(), message.reasoning.as_deref()] {
            let Some(text) = text else {
                continue;
            };
            if let Some(hit) = snippet_around(text, needle) {
                if hits.iter().any(|existing| existing.snippet == hit.snippet) {
                    continue;
                }
                hits.push(hit);
                if hits.len() >= SEARCH_HITS_PER_SESSION {
                    return hits;
                }
            }
        }
    }
    hits
}

/// 单条正文命中：片段与片段内的高亮区间（字符下标）
struct ContentHit {
    snippet: String,
    /// 片段内命中起点
    start: usize,
    /// 命中词字符长度
    len: usize,
}

/// 截取命中词前后的片段
fn snippet_around(text: &str, needle: &str) -> Option<ContentHit> {
    let lower = text.to_lowercase();
    let byte_pos = lower.find(needle)?;
    let lower_char_start = lower[..byte_pos].chars().count();
    let lower_char_len = needle.chars().count();
    // 小写化可能让一个字符膨胀成多个（İ → i + 组合点）：在原文上反查命中区间，
    // 不能直接用小写串的字符下标去切原串
    let (char_start, char_end) = map_lower_span_to_source(text, lower_char_start, lower_char_len)?;
    let chars: Vec<char> = text.chars().collect();
    let start = char_start.saturating_sub(SEARCH_SNIPPET_PADDING);
    let end = (char_end + SEARCH_SNIPPET_PADDING).min(chars.len());
    let mut snippet: String = chars[start..end].iter().collect();
    // 片段被截断时补省略号，便于前端展示「…上下文…」
    if start > 0 {
        snippet.insert(0, '…');
    }
    if end < chars.len() {
        snippet.push('…');
    }
    let highlight_start = char_start - start + usize::from(start > 0);
    Some(ContentHit {
        snippet,
        start: highlight_start,
        len: char_end - char_start,
    })
}

/// 把小写展开串的字符区间 `[lower_start, lower_start + lower_len)` 映射回原文字符区间 `[start, end)`
///
/// 按字符逐个累加 `to_lowercase()` 产出的字符数，找到与原串字符区间相交的起止字符。
/// 因为 `lower_start` / `lower_len` 来自同一个 `text.to_lowercase()`，区间必然有覆盖。
fn map_lower_span_to_source(
    text: &str,
    lower_start: usize,
    lower_len: usize,
) -> Option<(usize, usize)> {
    let lower_end = lower_start + lower_len;
    let (mut source_start, mut source_end) = (None, None);
    let mut cursor = 0usize;
    for (index, ch) in text.chars().enumerate() {
        let next = cursor + ch.to_lowercase().count();
        if source_start.is_none() && next > lower_start {
            source_start = Some(index);
        }
        if cursor < lower_end && next >= lower_end {
            source_end = Some(index + 1);
        }
        cursor = next;
    }
    let (start, end) = (source_start?, source_end?);
    (start < end).then_some((start, end))
}

#[cfg(test)]
mod tests;
