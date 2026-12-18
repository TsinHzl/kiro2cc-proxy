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
            let Ok(session) = serde_json::from_slice::<ChatSession>(&bytes) else {
                continue;
            };
            for (snippet, start, len) in content_hits(&session.messages, &needle) {
                hits.push(ChatSessionSearchHit {
                    meta: meta.clone(),
                    matched: SearchMatchKind::Content,
                    snippet,
                    snippet_start: Some(start),
                    snippet_len: Some(len),
                });
            }
        }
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
fn content_hits(messages: &[Value], needle: &str) -> Vec<(String, usize, usize)> {
    let mut hits: Vec<(String, usize, usize)> = Vec::new();
    for message in messages {
        for field in ["content", "reasoning"] {
            let Some(text) = message.get(field).and_then(|v| v.as_str()) else {
                continue;
            };
            if let Some(hit) = snippet_around(text, needle) {
                if hits.iter().any(|existing| existing.0 == hit.0) {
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

/// 截取命中词前后的片段；返回 `(片段, 命中起点字符下标, 命中词字符长度)`
fn snippet_around(text: &str, needle: &str) -> Option<(String, usize, usize)> {
    let lower = text.to_lowercase();
    let byte_pos = lower.find(needle)?;
    // 小写化可能改变字节长度（如土耳其语 İ），用字符边界对齐回原串
    let char_pos = lower[..byte_pos].chars().count();
    let needle_len = needle.chars().count();
    let chars: Vec<char> = text.chars().collect();
    let start = char_pos.saturating_sub(SEARCH_SNIPPET_PADDING);
    let end = (char_pos + needle_len + SEARCH_SNIPPET_PADDING).min(chars.len());
    let mut snippet: String = chars[start..end].iter().collect();
    // 片段被截断时补省略号，便于前端展示「…上下文…」
    if start > 0 {
        snippet.insert(0, '…');
    }
    if end < chars.len() {
        snippet.push('…');
    }
    let highlight_start = char_pos - start + usize::from(start > 0);
    Some((snippet, highlight_start, needle_len))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let dir =
                std::env::temp_dir().join(format!("chat-session-test-{}", uuid::Uuid::new_v4()));
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn msgs(n: usize) -> Vec<Value> {
        (0..n)
            .map(|i| json!({ "id": i.to_string(), "role": "user", "content": "hi" }))
            .collect()
    }

    #[test]
    fn search_matches_title_before_content() {
        let tmp = TempDir::new();
        let store = ChatSessionStore::load(&tmp.0).unwrap();
        let titled = store.create("Flutter 布局问题", msgs(1)).unwrap();
        let body = store
            .create(
                "other",
                vec![json!({ "role": "user", "content": "请教 flutter 的约束系统" })],
            )
            .unwrap();

        let hits = store.search("flutter");
        assert_eq!(hits.len(), 2, "标题与正文各命中一条");
        // 跨会话顺序由 list() 的置顶 / 更新时间决定，这里只校验归属与命中类型
        let titled_hit = hits.iter().find(|h| h.meta.id == titled.id).unwrap();
        assert_eq!(titled_hit.matched, SearchMatchKind::Title);
        assert!(titled_hit.snippet.is_empty(), "标题命中不需要片段");
        let body_hit = hits.iter().find(|h| h.meta.id == body.id).unwrap();
        assert_eq!(body_hit.matched, SearchMatchKind::Content);
        assert!(body_hit.snippet.contains("flutter"));
        assert!(body_hit.snippet_start.is_some());
    }

    #[test]
    fn search_is_case_insensitive_and_returns_highlight_offset() {
        let tmp = TempDir::new();
        let store = ChatSessionStore::load(&tmp.0).unwrap();
        store
            .create(
                "x",
                vec![json!({ "role": "user", "content": "前缀 Text 后缀 FLUTTER 结尾" })],
            )
            .unwrap();

        let hits = store.search("FlUtTeR");
        assert_eq!(hits.len(), 1);
        let hit = &hits[0];
        let chars: Vec<char> = hit.snippet.chars().collect();
        let start = hit.snippet_start.expect("正文命中应带高亮起点");
        let len = hit.snippet_len.expect("正文命中应带高亮长度");
        let matched: String = chars[start..start + len].iter().collect();
        assert_eq!(matched.to_lowercase(), "flutter");
    }

    #[test]
    fn search_skips_reasoning_absent_and_limits_hits_per_session() {
        let tmp = TempDir::new();
        let store = ChatSessionStore::load(&tmp.0).unwrap();
        // 5 条命中，只应返回前 3 条
        store
            .create(
                "y",
                (0..5)
                    .map(|i| json!({ "role": "user", "content": format!("hit {i}") }))
                    .collect(),
            )
            .unwrap();
        // 只有 reasoning 命中
        store
            .create(
                "z",
                vec![
                    json!({ "role": "assistant", "content": "", "reasoning": "hit in reasoning" }),
                ],
            )
            .unwrap();
        // 非字符串 content 不应 panic
        store
            .create("w", vec![json!({ "role": "user", "content": ["hit"] })])
            .unwrap();

        let hits = store.search("hit");
        assert_eq!(
            hits.iter()
                .filter(|h| h.matched == SearchMatchKind::Content)
                .count(),
            SEARCH_HITS_PER_SESSION + 1,
            "单个会话最多 3 条正文命中，reasoning 命中算 1 条"
        );
    }

    #[test]
    fn search_dedupes_identical_snippets_within_session() {
        let tmp = TempDir::new();
        let store = ChatSessionStore::load(&tmp.0).unwrap();
        // 正文与思考内容来自同一段上下文时片段相同，只应返回一条
        store
            .create(
                "dup",
                vec![
                    json!({ "role": "user", "content": "flutter 布局" }),
                    json!({ "role": "assistant", "content": "", "reasoning": "flutter 布局" }),
                ],
            )
            .unwrap();

        let hits = store.search("flutter");
        assert_eq!(hits.len(), 1, "相同片段应去重");
    }

    #[test]
    fn search_returns_empty_for_blank_query() {
        let tmp = TempDir::new();
        let store = ChatSessionStore::load(&tmp.0).unwrap();
        store.create("hello", msgs(1)).unwrap();

        assert!(store.search("   ").is_empty());
        assert!(store.search("").is_empty());
    }

    #[test]
    fn snippet_around_truncates_long_text_with_ellipsis() {
        let long = "a".repeat(200) + "needle" + &"b".repeat(200);
        let (snippet, start, len) = snippet_around(&long, "needle").unwrap();
        assert!(snippet.starts_with('…') && snippet.ends_with('…'));
        let chars: Vec<char> = snippet.chars().collect();
        assert_eq!(len, 6);
        assert_eq!(
            chars[start..start + len].iter().collect::<String>(),
            "needle",
            "高亮起点应指向片段内的命中词"
        );
    }

    #[test]
    fn create_get_update_delete_roundtrip() {
        let tmp = TempDir::new();
        let store = ChatSessionStore::load(&tmp.0).unwrap();

        let meta = store.create("  你好  ", msgs(2)).unwrap();
        assert_eq!(meta.title, "你好");
        assert_eq!(meta.message_count, 2);

        let got = store.get(&meta.id).unwrap();
        assert_eq!(got.messages.len(), 2);

        let updated = store.update(&meta.id, None, None, msgs(4)).unwrap();
        assert_eq!(updated.title, "你好", "title 为 None 时应保留原标题");
        assert_eq!(updated.message_count, 4);
        assert_eq!(updated.created_at, meta.created_at);
        assert!(updated.updated_at >= meta.updated_at);

        let renamed = store
            .update(&meta.id, Some("新标题"), None, msgs(4))
            .unwrap();
        assert_eq!(renamed.title, "新标题");

        std::thread::sleep(std::time::Duration::from_millis(5));
        let title_only = store
            .update_meta(&meta.id, Some("  仅改标题  "), None)
            .unwrap();
        assert_eq!(title_only.title, "仅改标题");
        assert_eq!(title_only.message_count, 4);
        assert_eq!(
            title_only.updated_at, renamed.updated_at,
            "仅重命名不应刷新 updated_at"
        );
        assert_eq!(store.get(&meta.id).unwrap().title, "仅改标题");

        store.delete(&meta.id).unwrap();
        assert!(matches!(
            store.get(&meta.id),
            Err(ChatSessionError::NotFound)
        ));
        assert!(matches!(
            store.delete(&meta.id),
            Err(ChatSessionError::NotFound)
        ));
        assert!(store.list().is_empty());
    }

    #[test]
    fn get_after_external_file_removal_is_not_found_and_drops_index_entry() {
        let tmp = TempDir::new();
        let store = ChatSessionStore::load(&tmp.0).unwrap();
        let meta = store.create("a", msgs(1)).unwrap();

        fs::remove_file(tmp.0.join(format!("{}.json", meta.id))).unwrap();

        assert!(matches!(
            store.get(&meta.id),
            Err(ChatSessionError::NotFound)
        ));
        assert!(store.list().is_empty(), "残留的索引项应被清掉");
    }

    #[test]
    fn reload_restores_index_from_disk() {
        let tmp = TempDir::new();
        let id = {
            let store = ChatSessionStore::load(&tmp.0).unwrap();
            store.create("a", msgs(3)).unwrap().id
        };
        let store = ChatSessionStore::load(&tmp.0).unwrap();
        let list = store.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, id);
        assert_eq!(list[0].message_count, 3);
    }

    #[test]
    fn load_skips_corrupt_and_foreign_files() {
        let tmp = TempDir::new();
        fs::create_dir_all(&tmp.0).unwrap();
        let bad = uuid::Uuid::new_v4().hyphenated().to_string();
        fs::write(tmp.0.join(format!("{}.json", bad)), b"{not json").unwrap();
        fs::write(tmp.0.join("notes.json"), b"{}").unwrap();
        fs::write(tmp.0.join("x.tmp.123"), b"junk").unwrap();

        let store = ChatSessionStore::load(&tmp.0).unwrap();
        assert!(store.list().is_empty());
    }

    #[test]
    fn rejects_invalid_ids_and_path_traversal() {
        let tmp = TempDir::new();
        let store = ChatSessionStore::load(&tmp.0).unwrap();
        for id in [
            "../config",
            "..%2Fconfig",
            "",
            "abc",
            "A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11",
        ] {
            assert!(
                matches!(store.get(id), Err(ChatSessionError::NotFound)),
                "{id}"
            );
            assert!(
                matches!(store.delete(id), Err(ChatSessionError::NotFound)),
                "{id}"
            );
            assert!(
                matches!(
                    store.update(id, None, None, vec![]),
                    Err(ChatSessionError::NotFound)
                ),
                "{id}"
            );
            assert!(
                matches!(
                    store.update_meta(id, Some("x"), Some(true)),
                    Err(ChatSessionError::NotFound)
                ),
                "{id}"
            );
        }
    }

    #[test]
    fn rejects_bad_messages() {
        let tmp = TempDir::new();
        let store = ChatSessionStore::load(&tmp.0).unwrap();
        assert!(matches!(
            store.create("t", vec![json!("not an object")]),
            Err(ChatSessionError::Invalid(_))
        ));
        assert!(matches!(
            store.create("t", msgs(MAX_MESSAGES + 1)),
            Err(ChatSessionError::Invalid(_))
        ));
    }

    #[test]
    fn title_is_truncated_by_chars() {
        let tmp = TempDir::new();
        let store = ChatSessionStore::load(&tmp.0).unwrap();
        let long = "你".repeat(MAX_TITLE_CHARS + 50);
        let meta = store.create(&long, vec![]).unwrap();
        assert_eq!(meta.title.chars().count(), MAX_TITLE_CHARS);
    }

    #[test]
    fn list_is_sorted_by_updated_desc_and_clear_removes_all() {
        let tmp = TempDir::new();
        let store = ChatSessionStore::load(&tmp.0).unwrap();
        let a = store.create("a", vec![]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let b = store.create("b", vec![]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        store.update(&a.id, None, None, msgs(1)).unwrap();

        let ids: Vec<_> = store.list().into_iter().map(|m| m.id).collect();
        assert_eq!(ids, vec![a.id.clone(), b.id.clone()]);

        // 置顶 b 后，即使 a 的 updated_at 更新，b 也应排在最前面；且后续对 b 更新消息应保留置顶状态
        let pinned_b = store.update_meta(&b.id, None, Some(true)).unwrap();
        assert!(pinned_b.pinned);
        let ids: Vec<_> = store.list().into_iter().map(|m| m.id).collect();
        assert_eq!(ids, vec![b.id.clone(), a.id.clone()]);

        let updated_b = store.update(&b.id, None, None, msgs(2)).unwrap();
        assert!(updated_b.pinned, "更新消息应保留置顶状态");

        let unpinned_b = store.update_meta(&b.id, None, Some(false)).unwrap();
        assert!(!unpinned_b.pinned);

        assert_eq!(store.clear().unwrap(), 2);
        assert!(store.list().is_empty());
        assert!(!store.path_of(&a.id).exists());
    }
}
