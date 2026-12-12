// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Admin 更新日志端点：返回内置 changelog 数据（changelog_data），供 UI 展示版本历史与最新版高亮。

use std::sync::OnceLock;

use axum::{
    body::Bytes,
    http::{StatusCode, header},
    response::IntoResponse,
};

use super::{
    changelog_data::build_release_notes,
    types::{
        AdminBilingualText, AdminReleaseNote, AdminReleaseNoteGroup, AdminReleaseNotesResponse,
    },
};

static CACHED_CHANGELOG_JSON: OnceLock<Bytes> = OnceLock::new();

fn cached_changelog_bytes() -> Bytes {
    CACHED_CHANGELOG_JSON
        .get_or_init(|| {
            let data = build_release_notes()
                .into_iter()
                .map(|note| AdminReleaseNote {
                    version: note.version,
                    is_latest: note.is_latest,
                    groups: note
                        .groups
                        .into_iter()
                        .map(|group| AdminReleaseNoteGroup {
                            title_zh: group.title.zh,
                            title_en: group.title.en,
                            items: group
                                .items
                                .into_iter()
                                .map(|item| AdminBilingualText {
                                    zh: item.zh,
                                    en: item.en,
                                })
                                .collect(),
                        })
                        .collect(),
                })
                .collect();

            let resp = AdminReleaseNotesResponse {
                object: "list".to_string(),
                data,
            };
            Bytes::from(serde_json::to_vec(&resp).unwrap_or_else(|_| b"{}".to_vec()))
        })
        .clone()
}

/// GET /api/admin/changelog
/// 获取更新日志列表（按版本号从新到旧降序排列；进程内只构造和序列化一次）
pub async fn get_changelog() -> impl IntoResponse {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        cached_changelog_bytes(),
    )
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use super::*;

    #[tokio::test]
    async fn test_get_changelog_returns_sorted_list_with_single_latest() {
        let response = get_changelog().await.into_response();
        assert_eq!(response.status(), StatusCode::OK);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("读取响应体失败");
        let parsed: AdminReleaseNotesResponse =
            serde_json::from_slice(&body).expect("解析响应体失败");

        assert_eq!(parsed.object, "list");
        assert!(!parsed.data.is_empty());
        // 至多一条 latest；若 current 版本在列表里，首条就是它且 is_latest=true
        assert!(parsed.data.iter().filter(|n| n.is_latest).count() <= 1);

        let versions: Vec<&str> = parsed.data.iter().map(|n| n.version.as_str()).collect();
        // 按 (major, minor, patch) 数值比较：字符串序下 "2.10.0" < "2.9.5"，会误判降序
        let semver = |v: &str| -> (u32, u32, u32) {
            let mut parts = v
                .split('.')
                .map(|p| p.parse::<u32>().expect("版本号各段必须是数字"));
            (
                parts.next().expect("缺少 major"),
                parts.next().expect("缺少 minor"),
                parts.next().expect("缺少 patch"),
            )
        };
        let mut sorted = versions.clone();
        sorted.sort_by_key(|v| std::cmp::Reverse(semver(v)));
        assert_eq!(versions, sorted, "版本号必须按降序排列");
        let current = env!("CARGO_PKG_VERSION");
        if parsed.data.iter().any(|n| n.version == current) {
            assert_eq!(parsed.data[0].version, current);
            assert!(parsed.data[0].is_latest);
        }
    }
}
