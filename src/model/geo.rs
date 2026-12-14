// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 启动后更新 IPv4 XDB，日志 IP 始终在本地解析。

use crate::http_client::{ProxyConfig, client_builder};
use crate::model::config::TlsBackend;
use anyhow::ensure;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{self, Read};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

// 官方 IPv4 数据（lionsoul2014/ip2region，Apache-2.0），仓库样本仅供离线测试。
const XDB_URL: &str =
    "https://raw.githubusercontent.com/lionsoul2014/ip2region/master/data/ip2region_v4.xdb";
const XDB_FILE: &str = "ip2region_v4.xdb";
const XDB_MAX_LEN: usize = 32 * 1024 * 1024;
// 多个地址段可复用同一条记录，限制重复扫描的总字节数。
const XDB_VALIDATION_FACTOR: usize = 4;
const DOWNLOAD_TIMEOUT_SECS: u64 = 120;
#[cfg(test)]
static XDB_BYTES: &[u8] = include_bytes!("../../assets/ip2region_v4.xdb");

const XDB_HEADER_LEN: usize = 256;
const XDB_VECTOR_INDEX_ROWS: usize = 256;
const XDB_VECTOR_INDEX_COLS: usize = 256;
const XDB_VECTOR_INDEX_ENTRY_SIZE: usize = 8;
const XDB_SEGMENT_INDEX_SIZE: usize = 14;
const XDB_MIN_LEN: usize =
    XDB_HEADER_LEN + XDB_VECTOR_INDEX_ROWS * XDB_VECTOR_INDEX_COLS * XDB_VECTOR_INDEX_ENTRY_SIZE;

/// IP 归属地信息
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeoInfo {
    pub country: String,
    pub region_name: String,
    pub city: String,
}

struct GeoState {
    db: Option<GeoResolver>,
    updating: bool,
}

pub struct GeoStore {
    path: PathBuf,
    state: RwLock<GeoState>,
}

impl GeoStore {
    pub async fn load(data_dir: &Path) -> Self {
        let dir = data_dir.to_owned();
        let db = match tokio::task::spawn_blocking(move || GeoResolver::new(&dir)).await {
            Ok(Ok(db)) => Some(db),
            Ok(Err(e)) if e.kind() == io::ErrorKind::NotFound => None,
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "本地 IP 归属地库不可用，等待下载");
                None
            }
            Err(e) => {
                tracing::warn!(error = %e, "读取 IP 归属地库的任务失败，等待下载");
                None
            }
        };
        Self {
            path: data_dir.join(XDB_FILE),
            state: RwLock::new(GeoState { db, updating: true }),
        }
    }

    pub async fn refresh(&self, proxy: Option<&ProxyConfig>, tls: TlsBackend) {
        let result = match client_builder(proxy, DOWNLOAD_TIMEOUT_SECS, tls) {
            Ok(builder) => self.download(builder, XDB_URL).await,
            Err(e) => Err(e),
        };
        self.finish(result);
    }

    async fn download(
        &self,
        builder: reqwest::ClientBuilder,
        url: &str,
    ) -> anyhow::Result<GeoResolver> {
        let client = builder
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let mut response = client
            .get(url)
            .send()
            .await
            .map_err(reqwest::Error::without_url)?;
        ensure!(response.status() == 200, "下载状态 {}", response.status());
        if let Some(len) = response.content_length() {
            ensure!(len <= XDB_MAX_LEN as u64, "归属地库超过大小限制");
        }
        let mut data = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(reqwest::Error::without_url)?
        {
            ensure!(
                chunk.len() <= XDB_MAX_LEN - data.len(),
                "归属地库超过大小限制"
            );
            data.extend_from_slice(&chunk);
        }
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || {
            let db = GeoResolver::from_bytes(data)?;
            if let Err(e) = crate::common::fs::atomic_replace(&path, &db.data) {
                tracing::warn!(error = %e, "IP 归属地库保存失败，新库仅在本次运行生效");
            }
            Ok(db)
        })
        .await?
    }

    fn finish(&self, result: anyhow::Result<GeoResolver>) {
        let mut state = self.state.write();
        state.updating = false;
        match result {
            Ok(db) => {
                state.db = Some(db);
                tracing::info!("IP 归属地库已更新");
            }
            Err(e) => {
                tracing::warn!(error = %e, has_local = state.db.is_some(), "IP 归属地库更新失败");
            }
        }
    }

    pub fn query(&self, ips: Vec<&str>) -> (HashMap<String, Option<GeoInfo>>, bool) {
        // 整个批次与更新标记必须来自同一快照，否则旧结果可能被当作最终结果。
        let state = self.state.read();
        let result = ips
            .into_iter()
            .map(|ip| {
                let geo = state.db.as_ref().and_then(|db| db.resolve(ip));
                (ip.to_string(), geo)
            })
            .collect();
        (result, state.updating)
    }
}

fn le32(bytes: &[u8]) -> usize {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize
}

// v3 IPv4：头部记录末段起点，桶记录右开边界，每个桶恰好覆盖一个 /16。
fn valid_xdb(data: &[u8]) -> bool {
    if !(XDB_MIN_LEN..=XDB_MAX_LEN).contains(&data.len())
        || data[..4] != [3, 0, 1, 0]
        || data[16..20] != [4, 0, 4, 0]
        || le32(&data[12..]) != data.len() - XDB_SEGMENT_INDEX_SIZE
    {
        return false;
    }
    let first = le32(&data[8..]);
    if !(XDB_MIN_LEN..data.len()).contains(&first) {
        return false;
    }
    let mut pos = first;
    let mut remaining = data.len() * XDB_VALIDATION_FACTOR;
    let index = data[XDB_HEADER_LEN..XDB_MIN_LEN].chunks_exact(XDB_VECTOR_INDEX_ENTRY_SIZE);
    for (bucket, entry) in index.enumerate() {
        let end = le32(&entry[4..]);
        if le32(entry) != pos
            || end <= pos
            || end > data.len()
            || !(end - pos).is_multiple_of(XDB_SEGMENT_INDEX_SIZE)
        {
            return false;
        }
        let mut ip = (bucket as u64) << 16;
        for seg in data[pos..end].chunks_exact(XDB_SEGMENT_INDEX_SIZE) {
            let last = le32(&seg[4..]) as u64;
            let len = u16::from_le_bytes([seg[8], seg[9]]) as usize;
            let ptr = le32(&seg[10..]);
            if le32(seg) as u64 != ip
                || last < ip
                || ptr < XDB_MIN_LEN
                || ptr >= first
                || len == 0
                || len > first - ptr
                || len > remaining
                || std::str::from_utf8(&data[ptr..ptr + len]).is_err()
            {
                return false;
            }
            remaining -= len;
            ip = last + 1;
        }
        if ip != (bucket as u64 + 1) << 16 {
            return false;
        }
        pos = end;
    }
    pos == data.len()
}

pub struct GeoResolver {
    data: Vec<u8>,
}

impl GeoResolver {
    pub fn new(data_dir: &Path) -> io::Result<Self> {
        let path = data_dir.join(XDB_FILE);
        if !std::fs::metadata(&path)?.is_file() {
            return Err(io::Error::other("归属地库不是普通文件"));
        }
        let mut data = Vec::new();
        std::fs::File::open(path)?
            .take(XDB_MAX_LEN as u64 + 1)
            .read_to_end(&mut data)?;
        Self::from_bytes(data)
    }

    fn from_bytes(data: Vec<u8>) -> io::Result<Self> {
        if !valid_xdb(&data) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "无效或不兼容的 IPv4 XDB",
            ));
        }
        Ok(Self { data })
    }

    /// 对桶内的段索引作半开区间二分查找，返回借用的归属地字段。
    #[inline]
    fn search_ipv4(&self, ip: Ipv4Addr) -> Option<&str> {
        let ip_u32 = u32::from(ip);
        let il0 = ((ip_u32 >> 24) & 0xFF) as usize;
        let il1 = ((ip_u32 >> 16) & 0xFF) as usize;
        let v_idx =
            XDB_HEADER_LEN + (il0 * XDB_VECTOR_INDEX_COLS + il1) * XDB_VECTOR_INDEX_ENTRY_SIZE;

        let data = self.data.as_slice();
        let s_ptr = u32::from_le_bytes(data.get(v_idx..v_idx + 4)?.try_into().ok()?) as usize;
        let e_ptr = u32::from_le_bytes(data.get(v_idx + 4..v_idx + 8)?.try_into().ok()?) as usize;
        if s_ptr < XDB_MIN_LEN
            || s_ptr >= e_ptr
            || e_ptr > data.len()
            || !(e_ptr - s_ptr).is_multiple_of(XDB_SEGMENT_INDEX_SIZE)
        {
            return None;
        }

        let mut l: usize = 0;
        let mut h: usize = (e_ptr - s_ptr) / XDB_SEGMENT_INDEX_SIZE;

        while l < h {
            let m = l + ((h - l) >> 1);
            let p = s_ptr + m * XDB_SEGMENT_INDEX_SIZE;
            let seg = data.get(p..p + XDB_SEGMENT_INDEX_SIZE)?;
            let start_ip = u32::from_le_bytes([seg[0], seg[1], seg[2], seg[3]]);
            if ip_u32 < start_ip {
                h = m;
                continue;
            }
            let end_ip = u32::from_le_bytes([seg[4], seg[5], seg[6], seg[7]]);
            if ip_u32 > end_ip {
                l = m + 1;
                continue;
            }
            let data_len = u16::from_le_bytes([seg[8], seg[9]]) as usize;
            let data_ptr = u32::from_le_bytes([seg[10], seg[11], seg[12], seg[13]]) as usize;
            let end = data_ptr.checked_add(data_len)?;
            return std::str::from_utf8(data.get(data_ptr..end)?).ok();
        }
        None
    }

    /// 解析 IP 归属地；私有/环回/非法地址返回 `None`
    pub fn resolve(&self, ip: &str) -> Option<GeoInfo> {
        let v4 = parse_ipv4_fast(ip)?;
        if is_private_or_loopback(&v4) {
            return None;
        }
        let raw = self.search_ipv4(v4)?;
        let mut parts = raw.split('|');
        let country = normalize_field(parts.next().unwrap_or_default());
        let region_name = normalize_field(parts.next().unwrap_or_default());
        let city = normalize_field(parts.next().unwrap_or_default());
        if country.is_empty() && region_name.is_empty() && city.is_empty() {
            return None;
        }
        Some(GeoInfo {
            country,
            region_name,
            city,
        })
    }
}

/// 轻量 IPv4 解析器（跳过 `IpAddr` IPv6 回退分支，单遍整型解析）
#[inline]
fn parse_ipv4_fast(s: &str) -> Option<Ipv4Addr> {
    let bytes = s.as_bytes();
    if bytes.len() < 7 || bytes.len() > 15 {
        return None;
    }
    let mut octets = [0u8; 4];
    let mut part = 0usize;
    let mut acc: u16 = 0;
    let mut digits = 0u8;
    let mut leading_zero = false;
    for &b in bytes {
        if b == b'.' {
            if digits == 0 || part >= 3 {
                return None;
            }
            octets[part] = acc as u8;
            part += 1;
            acc = 0;
            digits = 0;
            leading_zero = false;
        } else if b.is_ascii_digit() {
            if leading_zero {
                return None;
            }
            if digits == 0 && b == b'0' {
                leading_zero = true;
            }
            acc = acc * 10 + (b - b'0') as u16;
            if acc > 255 {
                return None;
            }
            digits += 1;
        } else {
            return None;
        }
    }
    if part != 3 || digits == 0 {
        return None;
    }
    octets[3] = acc as u8;
    Some(Ipv4Addr::from(octets))
}

fn is_private_or_loopback(ip: &Ipv4Addr) -> bool {
    ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified()
}

/// ip2region 数据用字面量 `"0"` 表示字段缺失（如无城市颗粒度的数据），归一化为空字符串
fn normalize_field(field: &str) -> String {
    if field.is_empty() || field == "0" {
        String::new()
    } else {
        field.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolver() -> GeoResolver {
        GeoResolver {
            data: XDB_BYTES.to_vec(),
        }
    }

    #[test]
    fn resolves_public_ipv4() {
        let geo = resolver().resolve("222.35.11.141");
        assert!(geo.is_some());
        assert!(!geo.unwrap().country.is_empty());
    }

    #[test]
    fn resolves_previously_missed_boundary_segments() {
        // 回归：ip2region 0.1.0 因 while l < h 漏查首段/末段导致 ~25%-33% 公网 IP 返回 None
        let r = resolver();
        let mut hits = 0usize;
        let total = 200 * 5;
        for b in 1..=200u8 {
            for c in 0..5u8 {
                if r.resolve(&format!("114.{b}.{c}.1")).is_some() {
                    hits += 1;
                }
            }
        }
        assert_eq!(hits, total, "114.x 公网 IP 应 100% 命中");
    }

    #[test]
    fn last_bucket_includes_max_ipv4() {
        let geo = resolver();
        for ip in ["255.255.0.0", "255.255.255.255"] {
            assert_eq!(geo.resolve(ip).unwrap().country, "Reserved");
        }
    }

    #[test]
    fn missing_database_has_no_embedded_fallback() {
        let dir = std::env::temp_dir().join(format!("kiro-geo-{}", uuid::Uuid::new_v4()));
        assert!(GeoResolver::new(&dir).is_err());
        assert!(!dir.exists());
    }

    #[test]
    fn rejects_corrupt_database_even_when_length_is_valid() {
        let dir = std::env::temp_dir().join(format!("kiro-geo-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("ip2region_v4.xdb");
        let mut bytes = XDB_BYTES.to_vec();
        bytes[256..260].fill(0);
        std::fs::write(&path, bytes).unwrap();
        let result = GeoResolver::new(&dir);
        std::fs::remove_dir_all(dir).unwrap();
        assert!(result.is_err());
    }

    #[test]
    fn rejects_excessive_repeated_record_validation() {
        let mut data = XDB_BYTES.to_vec();
        let first = le32(&data[8..]);
        let record = data[first..]
            .chunks_exact(XDB_SEGMENT_INDEX_SIZE)
            .find(|seg| u16::from_le_bytes([seg[8], seg[9]]) >= 96)
            .unwrap();
        let fields = record[8..].to_vec();
        for seg in data[first..].chunks_exact_mut(XDB_SEGMENT_INDEX_SIZE) {
            seg[8..].copy_from_slice(&fields);
        }
        assert!(!valid_xdb(&data));
    }

    async fn fetch(
        store: &GeoStore,
        status: u16,
        bytes: &[u8],
        length: usize,
    ) -> anyhow::Result<GeoResolver> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/ip.xdb", listener.local_addr().unwrap());
        let builder = reqwest::Client::builder().no_proxy();
        let serve = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            drop(listener);
            let mut lines = BufReader::new(&mut stream).lines();
            let request = lines.next_line().await.unwrap().unwrap();
            assert_eq!(request, "GET /ip.xdb HTTP/1.1");
            while !lines.next_line().await.unwrap().unwrap().is_empty() {}
            let location = if status == 302 {
                "Location: /other\r\n"
            } else {
                ""
            };
            let header = format!(
                "HTTP/1.1 {status} Test\r\n{location}Connection: close\r\nContent-Length: {length}\r\n\r\n"
            );
            stream.write_all(header.as_bytes()).await.unwrap();
            stream.write_all(bytes).await.unwrap();
            stream.shutdown().await.unwrap();
        };
        let (result, ()) = tokio::join!(store.download(builder, &url), serve);
        result
    }

    #[tokio::test]
    async fn download_rejects_redirect_without_following_it() {
        let dir = std::env::temp_dir().join(format!("kiro-geo-{}", uuid::Uuid::new_v4()));
        let store = GeoStore::load(&dir).await;
        let error = fetch(&store, 302, b"", 0).await.err().unwrap();
        assert!(error.to_string().contains("302"));
        assert!(!dir.exists());
    }

    async fn update(store: &GeoStore, status: u16, bytes: &[u8]) {
        store.finish(fetch(store, status, bytes, bytes.len()).await);
    }

    #[tokio::test]
    async fn refresh_replaces_old_results_and_persists_after_validation() {
        let dir = std::env::temp_dir().join(format!("kiro-geo-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join(XDB_FILE);
        let mut bytes = XDB_BYTES.to_vec();
        let last_segment = bytes.len() - XDB_SEGMENT_INDEX_SIZE;
        let ptr = u32::from_le_bytes(bytes[last_segment + 10..].try_into().unwrap()) as usize;
        bytes[ptr..ptr + 8].copy_from_slice(b"Local DB");
        std::fs::write(&path, bytes).unwrap();
        let store = GeoStore::load(&dir).await;
        let ip = "255.255.255.255";
        let (before, updating) = store.query(vec![ip]);
        assert!(updating);
        assert_eq!(before[ip].as_ref().unwrap().country, "Local DB");
        update(&store, 200, XDB_BYTES).await;
        let (after, updating) = store.query(vec![ip, "127.0.0.1"]);
        assert!(!updating);
        assert!(after["127.0.0.1"].is_none());
        assert_eq!(after[ip].as_ref().unwrap().country, "Reserved");
        assert_eq!(std::fs::read(path).unwrap(), XDB_BYTES);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn failed_refresh_stops_polling_and_preserves_available_database() {
        let dir = std::env::temp_dir().join(format!("kiro-geo-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join(XDB_FILE);
        let ip = "8.8.8.8";
        let empty = GeoStore::load(&dir).await;
        assert!(empty.query(vec![ip]).0[ip].is_none());
        update(&empty, 503, b"").await;
        let (result, updating) = empty.query(vec![ip]);
        assert!(!updating && result[ip].is_none() && !path.exists());
        std::fs::write(&path, XDB_BYTES).unwrap();
        let store = GeoStore::load(&dir).await;
        update(&store, 200, &XDB_BYTES[..XDB_BYTES.len() - 1]).await;
        let (result, updating) = store.query(vec![ip]);
        assert!(!updating && result[ip].is_some());
        assert_eq!(std::fs::read(path).unwrap(), XDB_BYTES);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn oversize_is_rejected_and_save_failure_still_allows_in_memory_queries() {
        let dir = std::env::temp_dir().join(format!("kiro-geo-{}", uuid::Uuid::new_v4()));
        let path = dir.join(XDB_FILE);
        std::fs::create_dir_all(&path).unwrap();
        let store = GeoStore::load(&dir).await;
        let error = fetch(&store, 200, b"", XDB_MAX_LEN + 1)
            .await
            .err()
            .unwrap();
        assert!(error.to_string().contains("超过大小限制"));
        update(&store, 200, XDB_BYTES).await;
        let (result, updating) = store.query(vec!["8.8.8.8"]);
        assert!(!updating && result["8.8.8.8"].is_some());
        assert!(path.is_dir());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_misaligned_and_out_of_bounds_buckets() {
        let mut bytes = XDB_BYTES.to_vec();
        let offset = XDB_MIN_LEN - XDB_VECTOR_INDEX_ENTRY_SIZE;
        let end = bytes.len();
        for (s, e) in [(0, end), (end, end), (end - 14, end + 1), (end - 13, end)] {
            bytes[offset..offset + 4].copy_from_slice(&(s as u32).to_le_bytes());
            bytes[offset + 4..offset + 8].copy_from_slice(&(e as u32).to_le_bytes());
            let db = GeoResolver { data: bytes };
            assert!(db.resolve("255.255.255.255").is_none());
            bytes = db.data;
        }
    }

    #[test]
    fn returns_none_for_private_address() {
        assert!(resolver().resolve("127.0.0.1").is_none());
        assert!(resolver().resolve("192.168.1.1").is_none());
        assert!(resolver().resolve("10.0.0.1").is_none());
    }

    #[test]
    fn returns_none_for_invalid_format() {
        assert!(resolver().resolve("not-an-ip").is_none());
        assert!(resolver().resolve("::1").is_none());
    }

    #[test]
    fn filters_placeholder_zero_city_field() {
        // 8.8.8.8 在该 xdb 数据源中城市字段缺失，raw 为 "United States|California|0|..."
        let geo = resolver().resolve("8.8.8.8").unwrap();
        assert_ne!(geo.city, "0");
    }
}
