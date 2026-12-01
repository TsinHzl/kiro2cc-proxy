use super::*;

#[test]
fn test_exactly_one_latest_version() {
    let notes = build_release_notes();
    // 至多一条 is_latest=true（changelog 未列当前版本时全部 false）
    assert!(
        notes.iter().filter(|n| n.is_latest).count() <= 1,
        "is_latest=true 至多一条"
    );
    // 当前版本在 changelog 里时必须被标 latest
    if notes.iter().any(|n| n.version == CURRENT_VERSION) {
        assert!(
            notes
                .iter()
                .any(|n| n.version == CURRENT_VERSION && n.is_latest),
            "当前版本 {} 在 changelog 中时必须 is_latest=true",
            CURRENT_VERSION
        );
    }
}

#[test]
fn test_version_format() {
    let notes = build_release_notes();
    for note in &notes {
        assert!(
            note.version.split('.').count() == 3
                && note
                    .version
                    .split('.')
                    .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit())),
            "版本号格式非法: {}",
            note.version
        );
    }
}

#[test]
fn test_bilingual_fields_non_empty() {
    let notes = build_release_notes();
    for note in &notes {
        for group in &note.groups {
            assert!(!group.title.zh.is_empty(), "分组标题 zh 不能为空");
            assert!(!group.title.en.is_empty(), "分组标题 en 不能为空");
            for item in &group.items {
                assert!(!item.zh.is_empty(), "条目 zh 不能为空");
                assert!(!item.en.is_empty(), "条目 en 不能为空");
            }
        }
    }
}
