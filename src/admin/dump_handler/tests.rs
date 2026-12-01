use super::*;

fn temp_dump_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "kiro-dump-handler-test-{}-{}",
        tag,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// 把流式产出的所有 chunk 拼接为完整字节
async fn collect_archive(dir: PathBuf, files: Vec<dump::DumpFileMeta>) -> Vec<u8> {
    collect_archive_with_limit(dir, files, MAX_ARCHIVE_BYTES).await
}

/// 同上，但以指定归档上限跑（用于在极小数据量下覆盖截断分支）
async fn collect_archive_with_limit(
    dir: PathBuf,
    files: Vec<dump::DumpFileMeta>,
    max_bytes: u64,
) -> Vec<u8> {
    let mut out = Vec::new();
    let mut s = Box::pin(stream_archive_with_limit(dir, files, max_bytes));
    while let Some(item) = s.next().await {
        out.extend_from_slice(&item.expect("归档流不应产生 IO 错误"));
    }
    out
}

#[tokio::test]
async fn test_list_handler_empty_dir_returns_empty_list() {
    let resp = respond_with_list(Vec::new());
    assert_eq!(resp.status(), StatusCode::OK);
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["files"].as_array().unwrap().len(), 0);
    assert_eq!(json["totalBytes"], 0);
}

#[tokio::test]
async fn test_list_handler_filters_and_sums() {
    let dir = temp_dump_dir("list");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("body-1700000000000.json"), vec![b'a'; 1024]).unwrap();
    std::fs::write(dir.join("body-1700000001000.json"), vec![b'b'; 2048]).unwrap();
    // 非本功能命名的文件必须被过滤
    std::fs::write(dir.join("notes.json"), b"x").unwrap();

    let files = dump::list_dump_files_in(&dir);
    let resp = respond_with_list(files);
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();

    assert_eq!(
        json["files"].as_array().unwrap().len(),
        2,
        "应过滤掉 notes.json"
    );
    assert_eq!(json["totalBytes"], 3072);
    assert_eq!(json["maxFiles"], MAX_DUMP_FILES);
    assert_eq!(json["maxArchiveBytes"], MAX_ARCHIVE_BYTES);
    // 排序正确（按名 = 按时间）
    assert_eq!(json["files"][0]["name"], "body-1700000000000.json");
    assert_eq!(json["files"][1]["name"], "body-1700000001000.json");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_download_file_rejects_invalid_names() {
    let dir = temp_dump_dir("dl-bad");
    std::fs::create_dir_all(&dir).unwrap();
    // 可达的恶意输入：HTTP 层能送达 handler 的形态
    for name in [
        "../config.json",
        "..%2Fconfig.json",
        "body-x.json",
        "notes.json",
        "body-1.json.evil",
    ] {
        assert_eq!(
            read_dump_file_for_download(&dir, name),
            Err(StatusCode::BAD_REQUEST),
            "{name} 应返回 400 且不触达文件系统"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_download_file_defensive_depth_names_rejected() {
    // 防御深度：这两类输入经 HTTP 层实际进不到 handler
    // （`{name}` 是单个路径段不含 `/`；NUL 无法出现在合法 URI 中），
    // 但在纯函数层仍必须被拒，避免将来调用方式变化时成为漏洞。
    let dir = temp_dump_dir("dl-defensive");
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["sub/body-1.json", "body-1.json\0", "body-1é.json"] {
        assert_eq!(
            read_dump_file_for_download(&dir, name),
            Err(StatusCode::BAD_REQUEST),
            "{name:?} 应在纯函数层被拒"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_download_file_missing_returns_404() {
    let dir = temp_dump_dir("dl-404");
    std::fs::create_dir_all(&dir).unwrap();
    assert_eq!(
        read_dump_file_for_download(&dir, "body-1700000009999.json"),
        Err(StatusCode::NOT_FOUND)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_download_file_returns_exact_bytes_and_headers() {
    let dir = temp_dump_dir("dl-ok");
    std::fs::create_dir_all(&dir).unwrap();
    let payload = br#"{"hello":"dump"}"#;
    std::fs::write(dir.join("body-1700000000000.json"), payload).unwrap();

    let bytes = read_dump_file_for_download(&dir, "body-1700000000000.json").expect("应读取成功");
    assert_eq!(bytes.as_slice(), payload, "响应体应与磁盘字节一致");

    let resp = file_attachment_response("body-1700000000000.json", bytes);
    assert_eq!(
        resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/json"
    );
    assert_eq!(
        resp.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store",
        "dump 正文含敏感请求体，必须禁缓存"
    );
    assert_eq!(
        resp.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
        "nosniff"
    );
    let cd = resp
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(cd.starts_with("attachment"));
    assert!(cd.contains("body-1700000000000.json"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_archive_stream_matches_batch_build_and_sources() {
    let dir = temp_dump_dir("arch-match");
    std::fs::create_dir_all(&dir).unwrap();
    let entries: Vec<(String, Vec<u8>)> = vec![
        ("body-1700000000000.json".into(), b"aaa".to_vec()),
        ("body-1700000001000.json".into(), b"bbbb".to_vec()),
        ("body-1700000002000.json".into(), b"c".to_vec()),
    ];
    for (name, data) in &entries {
        std::fs::write(dir.join(name), data).unwrap();
    }

    let files = dump::list_dump_files_in(&dir);
    // 截断方向为从新到旧，故流内条目顺序与列表（升序）相反
    let mut expected = entries.clone();
    expected.reverse();

    let streamed = collect_archive(dir.clone(), files).await;
    let batched = zip::build_archive(&expected);

    assert_eq!(
        streamed, batched,
        "流式结果应与共用 helper 的批量构造逐字节一致"
    );

    // 解出归档内容，确认数据段与源文件逐字节一致
    let recovered = unzip_stored(&streamed);
    assert_eq!(recovered.len(), 3);
    for (name, data) in &entries {
        assert_eq!(
            recovered.get(name).map(|v| v.as_slice()),
            Some(data.as_slice())
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_blocking_list_wrapper_missing_dir_is_empty() {
    let dir = temp_dump_dir("blk-list-missing");
    let got = list_dump_files_blocking_in(dir.clone()).await;
    assert_eq!(
        got.map(|v| v.len()),
        Some(0),
        "目录不存在时应返回空清单而非 None"
    );
}

#[tokio::test]
async fn test_blocking_list_wrapper_lists_and_filters() {
    let dir = temp_dump_dir("blk-list");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("body-1700000000000.json"), b"a").unwrap();
    std::fs::write(dir.join("notes.json"), b"x").unwrap();

    let got = list_dump_files_blocking_in(dir.clone()).await.unwrap();
    assert_eq!(got.len(), 1, "外来命名文件应被过滤");
    assert_eq!(got[0].name, "body-1700000000000.json");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_blocking_read_wrapper() {
    let dir = temp_dump_dir("blk-read");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("body-1700000000000.json"), b"payload").unwrap();

    assert_eq!(
        read_dump_file_blocking(&dir, "body-1700000000000.json")
            .await
            .as_deref(),
        Some(b"payload".as_slice())
    );
    assert_eq!(
        read_dump_file_blocking(&dir, "body-1700000009999.json").await,
        None
    );
    // 非法名不触达文件系统
    assert_eq!(read_dump_file_blocking(&dir, "../config.json").await, None);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_response_mappers_cover_500_branches() {
    // 三条映射在 `None`（阻塞任务 panic）分支必须统一降级为 500
    assert_eq!(
        list_response(None).status(),
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(
        download_response(None).status(),
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(
        archive_response(temp_dump_dir("blk-500"), None).status(),
        StatusCode::INTERNAL_SERVER_ERROR
    );
    // 对照：Some 分支不误降级
    assert_eq!(list_response(Some(Vec::new())).status(), StatusCode::OK);
}

#[tokio::test]
async fn test_archive_fast_filter_skips_without_reading() {
    let dir = temp_dump_dir("arch-fastfilter");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("body-1700000000000.json"), b"a").unwrap();
    std::fs::write(dir.join("body-1700000001000.json"), b"b").unwrap();

    let files = dump::list_dump_files_in(&dir);
    // 上限小于单条下界（145）：两个文件都应被快筛跳过，且仍产出说明文件
    let streamed = collect_archive_with_limit(dir.clone(), files, 144).await;
    let recovered = unzip_stored(&streamed);
    assert!(!recovered.contains_key("body-1700000000000.json"));
    assert!(!recovered.contains_key("body-1700000001000.json"));
    let notes = String::from_utf8_lossy(recovered.get(README_ENTRY).expect("应有说明文件"));
    assert!(notes.contains("truncated: true"), "{notes}");

    // 反向：上限恰好等于单条下界 → 最新一个应被纳入
    let files = dump::list_dump_files_in(&dir);
    let streamed = collect_archive_with_limit(dir.clone(), files, 145).await;
    let recovered = unzip_stored(&streamed);
    assert_eq!(
        recovered
            .get("body-1700000001000.json")
            .map(|v| v.as_slice()),
        Some(b"b".as_slice())
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_archive_response_empty_dir_returns_404() {
    let dir = temp_dump_dir("arch-empty");
    std::fs::create_dir_all(&dir).unwrap();
    // 目录存在但无匹配文件（如仅有外来 notes.json）同样视为「无可纳入文件」
    std::fs::write(dir.join("notes.json"), b"x").unwrap();

    let files = dump::list_dump_files_in(&dir);
    let resp = archive_response_for(dir.clone(), files);
    assert_eq!(
        resp.status(),
        StatusCode::NOT_FOUND,
        "无可纳入文件时必须在响应体开始前返回 404"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_archive_response_headers() {
    let dir = temp_dump_dir("arch-headers");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("body-1700000000000.json"), b"a").unwrap();

    let files = dump::list_dump_files_in(&dir);
    let resp = archive_response_for(dir.clone(), files);
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/zip"
    );
    assert_eq!(
        resp.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-store",
        "归档含敏感请求体，必须禁缓存"
    );
    assert_eq!(
        resp.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
        "nosniff"
    );
    let cd = resp
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(
        cd.starts_with("attachment; filename=\"kiro-body-dump-"),
        "{cd}"
    );
    assert!(cd.ends_with(".zip\""), "{cd}");

    // 响应体应可被独立解析器完整还原
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let recovered = unzip_stored(&body);
    assert_eq!(
        recovered
            .get("body-1700000000000.json")
            .map(|v| v.as_slice()),
        Some(b"a".as_slice())
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_archive_truncation_keeps_newest_and_notes_it() {
    let dir = temp_dump_dir("arch-trunc");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("body-1700000000000.json"), b"a").unwrap();
    std::fs::write(dir.join("body-1700000001000.json"), b"b").unwrap();
    std::fs::write(dir.join("body-1700000002000.json"), b"c").unwrap();

    let files = dump::list_dump_files_in(&dir);
    // 上限口径现含中央目录与 EOCD：单条 = 本地头 53 + 数据 1 + 中央目录 69 + EOCD 22 = 145
    let streamed = collect_archive_with_limit(dir.clone(), files, 150).await;
    let recovered = unzip_stored(&streamed);

    assert_eq!(
        recovered
            .get("body-1700000002000.json")
            .map(|v| v.as_slice()),
        Some(b"c".as_slice()),
        "截断必须保留最新文件"
    );
    assert!(
        !recovered.contains_key("body-1700000001000.json")
            && !recovered.contains_key("body-1700000000000.json"),
        "整文件粒度：超限文件应被整体跳过而非截半"
    );

    let notes = recovered.get(README_ENTRY).expect("截断时应生成说明文件");
    let notes = String::from_utf8_lossy(notes);
    assert!(notes.contains("truncated: true"), "{notes}");
    assert!(notes.contains("body-1700000001000.json"), "{notes}");

    // README 计入归档条目总数：EOCD total entries = 1 数据 + 1 说明
    let eocd_at = streamed.len() - zip::EOCD_LEN;
    let total = u16::from_le_bytes([streamed[eocd_at + 10], streamed[eocd_at + 11]]);
    assert_eq!(total, 2, "说明文件应计入 total entries");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_archive_stream_skips_missing_mid_stream_and_notes_it() {
    let dir = temp_dump_dir("arch-missing");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("body-1700000000000.json"), b"a").unwrap();
    std::fs::write(dir.join("body-1700000001000.json"), b"b").unwrap();

    let files = dump::list_dump_files_in(&dir);
    // 在流开始前删掉其中一个，模拟滚动清理竞态
    std::fs::remove_file(dir.join("body-1700000001000.json")).unwrap();

    let streamed = collect_archive(dir.clone(), files).await;
    let recovered = unzip_stored(&streamed);

    assert!(recovered.contains_key("body-1700000000000.json"));
    assert!(
        !recovered.contains_key("body-1700000001000.json"),
        "已消失的文件不应产生损坏条目"
    );
    let notes = recovered.get(README_ENTRY).expect("应生成说明文件");
    let notes = String::from_utf8_lossy(notes);
    assert!(
        notes.contains("body-1700000001000.json"),
        "说明文件应记录被跳过的文件名"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 归档生成器状态不累积已发送文件的数据字节（数据缓冲 O(1)）。
///
/// 断言状态字段而非仅断言输出：`pending` 严格递减（处理完的条目立即移除）、
/// `central` 仅按条数累积元数据，持有量与文件数据体积无关。
#[tokio::test]
async fn test_generator_state_does_not_accumulate_sent_data() {
    let dir = temp_dump_dir("arch-o1");
    std::fs::create_dir_all(&dir).unwrap();
    let names = [
        "body-1700000000000.json",
        "body-1700000001000.json",
        "body-1700000002000.json",
    ];
    let sizes = [4 * 1024usize, 8 * 1024, 16 * 1024];
    for (name, size) in names.iter().zip(sizes) {
        std::fs::write(dir.join(name), vec![b'x'; size]).unwrap();
    }

    let files = dump::list_dump_files_in(&dir);
    let initial_pending = files.len();
    let mut st = ArchiveState {
        dir: dir.clone(),
        pending: files,
        max_bytes: MAX_ARCHIVE_BYTES,
        offset: 0,
        central_len: 0,
        central: Vec::new(),
        notes: Vec::new(),
        truncated: false,
    };

    // pop() 自尾部取出 → 最新优先，与列表（升序）相反
    let expected: Vec<(&str, usize)> = names
        .iter()
        .rev()
        .zip(sizes.iter().rev())
        .map(|(n, s)| (*n, *s))
        .collect();

    let mut emitted = 0usize;
    while let Some(chunk) = take_next_entry_chunk(&mut st).await {
        let (name, size) = expected[emitted];
        let data = vec![b'x'; size];
        let mut want = zip::local_header(name, zip::entry_crc(&data), size as u32);
        want.extend_from_slice(&data);
        assert_eq!(
            chunk,
            want,
            "第 {} 个 chunk 应只含 {name} 一个文件",
            emitted + 1
        );
        emitted += 1;

        assert_eq!(
            st.pending.len(),
            initial_pending - emitted,
            "已产出条目不得留在 pending 中累积"
        );
        assert_eq!(st.central.len(), emitted, "中央目录每条只累积一次元数据");
    }

    assert_eq!(emitted, 3);
    assert!(st.pending.is_empty());
    assert!(st.notes.is_empty() && !st.truncated);

    // 元数据总额（每条 46B + 文件名）与数据总额无关：28 KiB 数据 vs 约 0.2 KiB 元数据
    let data_total: u64 = sizes.iter().map(|s| *s as u64).sum();
    let meta_total: u64 = names
        .iter()
        .map(|n| (zip::CENTRAL_ENTRY_LEN + n.len()) as u64)
        .sum();
    assert_eq!(
        st.central_len as u64, meta_total,
        "central_len 应恰为各条元数据之和"
    );
    assert!(meta_total * 100 < data_total, "持有量应与数据体积解耦");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_archive_no_notes_when_nothing_skipped() {
    let dir = temp_dump_dir("arch-clean");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("body-1700000000000.json"), b"a").unwrap();

    let files = dump::list_dump_files_in(&dir);
    let streamed = collect_archive(dir.clone(), files).await;
    let recovered = unzip_stored(&streamed);
    assert!(
        !recovered.contains_key(README_ENTRY),
        "未发生截断或跳过时不应生成说明文件"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_archive_entry_count_includes_readme() {
    // 用纯 helper 校验「README 计入 total entries」的算术：2 数据 + 1 说明 = 3
    let archive = zip::build_archive(&[
        ("body-1.json".to_string(), b"a".to_vec()),
        ("body-2.json".to_string(), b"b".to_vec()),
        (README_ENTRY.to_string(), b"note".to_vec()),
    ]);
    let eocd_at = archive.len() - zip::EOCD_LEN;
    let total = u16::from_le_bytes([archive[eocd_at + 10], archive[eocd_at + 11]]);
    assert_eq!(total, 3, "说明文件应计入 total entries");
}

/// 最小 STORED ZIP 解析器（测试专用）：按 EOCD → 本地头遍历还原条目。
/// 独立于实现产出，用于交叉验证归档结构。
fn unzip_stored(archive: &[u8]) -> std::collections::HashMap<String, Vec<u8>> {
    let mut out = std::collections::HashMap::new();
    let mut pos = 0usize;
    while pos + zip::LOCAL_HEADER_LEN <= archive.len() {
        let sig = u32::from_le_bytes([
            archive[pos],
            archive[pos + 1],
            archive[pos + 2],
            archive[pos + 3],
        ]);
        if sig != 0x0403_4b50 {
            break;
        }
        let name_len = u16::from_le_bytes([archive[pos + 26], archive[pos + 27]]) as usize;
        let size = u32::from_le_bytes([
            archive[pos + 18],
            archive[pos + 19],
            archive[pos + 20],
            archive[pos + 21],
        ]) as usize;
        let crc = u32::from_le_bytes([
            archive[pos + 14],
            archive[pos + 15],
            archive[pos + 16],
            archive[pos + 17],
        ]);
        let name = String::from_utf8_lossy(&archive[pos + 30..pos + 30 + name_len]).into_owned();
        let data_at = pos + zip::LOCAL_HEADER_LEN + name_len;
        let data = archive[data_at..data_at + size].to_vec();
        // 顺带校验 CRC 与数据自洽
        assert_eq!(crc, zip::entry_crc(&data), "{name} 的 CRC 与数据不符");
        out.insert(name, data);
        pos = data_at + size;
    }
    out
}
