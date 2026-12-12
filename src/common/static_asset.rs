// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! Admin 与 User UI 的静态资源响应和条件 GET/HEAD 协商。

use std::borrow::Cow;

use axum::{
    body::{Body, Bytes},
    http::{HeaderMap, Response, StatusCode, header},
};
use rust_embed::EmbeddedFile;

/// RFC 9110 §13.1.2 要求弱比较。opaque-tag 可以包含逗号，只有引号外的逗号分隔列表。
fn if_none_match(headers: &HeaderMap, current_etag: &[u8]) -> bool {
    headers.get_all(header::IF_NONE_MATCH).iter().any(|value| {
        let value = value.as_bytes().trim_ascii();
        if value == b"*" {
            return true;
        }
        let mut quoted = false;
        value
            .split(|&byte| {
                if byte == b'"' {
                    quoted = !quoted;
                }
                byte == b',' && !quoted
            })
            .any(|entry| {
                let tag = entry.trim_ascii();
                tag.strip_prefix(b"W/").unwrap_or(tag) == current_etag
            })
    })
}

/// 构造带 ETag 304 协商、安全响应头与零拷贝静态切片的响应
pub(crate) fn build_asset_response(
    req_headers: &HeaderMap,
    content: EmbeddedFile,
    mime: &str,
    cache_control: &'static str,
) -> Response<Body> {
    let hash = content.metadata.sha256_hash();
    let etag = format!("\"{}\"", hex_prefix_16(&hash));
    if if_none_match(req_headers, etag.as_bytes()) {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, etag)
            .header(header::CACHE_CONTROL, cache_control)
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .header(header::X_FRAME_OPTIONS, "DENY")
            .header(header::REFERRER_POLICY, "no-referrer")
            .body(Body::empty())
            .expect("Failed to build response");
    }

    let bytes = match content.data {
        Cow::Borrowed(slice) => Bytes::from_static(slice),
        Cow::Owned(vec) => Bytes::from(vec),
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, cache_control)
        .header(header::ETAG, etag)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::X_FRAME_OPTIONS, "DENY")
        .header(header::REFERRER_POLICY, "no-referrer")
        .body(Body::from(bytes))
        .expect("Failed to build response")
}

fn hex_prefix_16(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let take = bytes.len().min(16);
    let mut out = String::with_capacity(take * 2);
    for &b in &bytes[..take] {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        handler::Handler,
        http::{Method, Request},
        routing::get,
    };
    use rust_embed::Embed;

    // 使用仓库内固定文件，测试独立于可选的前端构建产物。
    #[derive(Embed)]
    #[folder = "src/common"]
    struct Asset;

    #[tokio::test]
    async fn conditional_get_and_head_use_weak_etag_comparison() {
        let route = get(|headers: HeaderMap| async move {
            build_asset_response(
                &headers,
                Asset::get("static_asset.rs").unwrap(),
                "text/plain",
                "no-cache",
            )
        });
        let response = route.clone().call(Request::new(Body::empty()), ()).await;
        assert_eq!(response.status(), StatusCode::OK);
        let etag = response.headers()[header::ETAG].to_str().unwrap();

        for method in [Method::GET, Method::HEAD] {
            for (condition, status) in [
                (etag.to_owned(), StatusCode::NOT_MODIFIED),
                (format!("W/{etag}"), StatusCode::NOT_MODIFIED),
                (
                    format!(r#""stale,one", W/{etag}, "stale2""#),
                    StatusCode::NOT_MODIFIED,
                ),
                ("*".into(), StatusCode::NOT_MODIFIED),
                (r#""stale""#.into(), StatusCode::OK),
            ] {
                let request = Request::builder()
                    .method(method.clone())
                    .header(header::IF_NONE_MATCH, condition)
                    .body(Body::empty())
                    .unwrap();
                let response = route.clone().call(request, ()).await;
                assert_eq!(response.status(), status);
                assert_eq!(response.headers()[header::ETAG], etag);
                if method == Method::HEAD || status == StatusCode::NOT_MODIFIED {
                    assert!(
                        axum::body::to_bytes(response.into_body(), 0)
                            .await
                            .unwrap()
                            .is_empty()
                    );
                }
            }
        }
    }

    #[test]
    fn comma_inside_an_opaque_tag_is_part_of_the_tag() {
        let mut headers = HeaderMap::new();
        headers.append(header::IF_NONE_MATCH, r#""absent""#.parse().unwrap());
        headers.append(
            header::IF_NONE_MATCH,
            r#"W/"one,two", "three""#.parse().unwrap(),
        );
        assert!(if_none_match(&headers, br#""one,two""#));
        assert!(!if_none_match(&headers, br#""two""#));
    }
}
