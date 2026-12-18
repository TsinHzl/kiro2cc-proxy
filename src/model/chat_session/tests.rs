use super::*;
use serde_json::json;

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("chat-session-test-{}", uuid::Uuid::new_v4()));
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
    // 置顶但仅正文命中的会话，也不能排到标题命中之前
    let pinned_body = store
        .create(
            "third",
            vec![json!({ "role": "user", "content": "另一个 flutter 问题" })],
        )
        .unwrap();
    store
        .update_meta(&pinned_body.id, None, Some(true))
        .unwrap();

    let hits = store.search("flutter");
    assert_eq!(hits.len(), 3, "标题一条 + 正文两条");
    assert_eq!(hits[0].meta.id, titled.id, "标题命中应整体排在正文命中之前");
    assert_eq!(hits[0].matched, SearchMatchKind::Title);
    assert!(hits[0].snippet.is_empty(), "标题命中不需要片段");
    assert!(
        hits[1..]
            .iter()
            .all(|h| h.matched == SearchMatchKind::Content)
    );
    assert_eq!(
        hits[1].meta.id, pinned_body.id,
        "正文命中组内保留 list() 的置顶优先顺序"
    );
    assert!(hits[1].snippet.contains("flutter"));
    assert!(hits[1].snippet_start.is_some());
    assert_eq!(hits[2].meta.id, body.id);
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
            vec![json!({ "role": "assistant", "content": "", "reasoning": "hit in reasoning" })],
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
    let hit = snippet_around(&long, "needle").unwrap();
    assert!(hit.snippet.starts_with('…') && hit.snippet.ends_with('…'));
    let chars: Vec<char> = hit.snippet.chars().collect();
    assert_eq!(hit.len, 6);
    assert_eq!(
        chars[hit.start..hit.start + hit.len]
            .iter()
            .collect::<String>(),
        "needle",
        "高亮起点应指向片段内的命中词"
    );
}

#[test]
fn snippet_around_maps_expanded_lowercase_back_to_source() {
    // İ 小写化膨胀为 i + 组合点，命中下标必须回映射到原文，不能错位
    let hit = snippet_around("İabc", "abc").unwrap();
    let chars: Vec<char> = hit.snippet.chars().collect();
    assert_eq!(
        chars[hit.start..hit.start + hit.len]
            .iter()
            .collect::<String>(),
        "abc"
    );
    // 命中词自身含膨胀字符时长度也按原文计
    let hit = snippet_around("xİy", &"İ".to_lowercase()).unwrap();
    let chars: Vec<char> = hit.snippet.chars().collect();
    assert_eq!(
        chars[hit.start..hit.start + hit.len]
            .iter()
            .collect::<String>(),
        "İ"
    );
}

#[test]
fn search_does_not_panic_with_expanding_lowercase_prefix() {
    let tmp = TempDir::new();
    let store = ChatSessionStore::load(&tmp.0).unwrap();
    let content = format!("{}x", "İ".repeat(42));
    store
        .create("long", vec![json!({ "role": "user", "content": content })])
        .unwrap();
    let hits = store.search("x");
    assert_eq!(hits.len(), 1);
    let chars: Vec<char> = hits[0].snippet.chars().collect();
    let start = hits[0].snippet_start.unwrap();
    let len = hits[0].snippet_len.unwrap();
    assert_eq!(chars[start..start + len].iter().collect::<String>(), "x");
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
