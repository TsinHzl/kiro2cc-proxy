// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! IP 归属地离线解析。优先使用本地 XDB，默认直接查询内嵌静态切片。

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::io;
use std::net::Ipv4Addr;
use std::path::Path;

/// 内嵌的官方 `ip2region_v4.xdb` 数据文件（Apache-2.0，来自 lionsoul2014/ip2region）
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

/// 没有本地数据库时借用内嵌数据，部署方可用文件覆盖。
pub struct GeoResolver {
    data: Cow<'static, [u8]>,
}

impl GeoResolver {
    pub fn new(data_dir: &Path) -> io::Result<Self> {
        let data = match std::fs::read(data_dir.join("ip2region_v4.xdb")) {
            Ok(bytes) => Cow::Owned(bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Cow::Borrowed(XDB_BYTES),
            Err(e) => return Err(e),
        };
        if data.len() < XDB_MIN_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "XDB vector index is truncated",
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

        let data = self.data.as_ref();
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
            data: Cow::Borrowed(XDB_BYTES),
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
    fn missing_database_is_borrowed_and_local_database_takes_priority() {
        let dir = std::env::temp_dir().join(format!("kiro-geo-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("ip2region_v4.xdb");
        let embedded = GeoResolver::new(&dir).unwrap();
        assert!(matches!(embedded.data, Cow::Borrowed(_)));
        assert!(!path.exists());

        let mut bytes = XDB_BYTES.to_vec();
        let last_segment = bytes.len() - XDB_SEGMENT_INDEX_SIZE;
        let ptr = u32::from_le_bytes(bytes[last_segment + 10..].try_into().unwrap()) as usize;
        bytes[ptr..ptr + 8].copy_from_slice(b"Local DB");
        std::fs::write(&path, bytes).unwrap();
        let local = GeoResolver::new(&dir).unwrap();
        assert_eq!(
            local.resolve("255.255.255.255").unwrap().country,
            "Local DB"
        );

        std::fs::write(&path, [0u8; 12]).unwrap();
        assert_eq!(
            GeoResolver::new(&dir).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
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
            let db = GeoResolver {
                data: Cow::Owned(bytes),
            };
            assert!(db.resolve("255.255.255.255").is_none());
            bytes = db.data.into_owned();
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
