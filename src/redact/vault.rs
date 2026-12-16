//! 确定性占位符与内存 vault：占位符 = HMAC-SHA256(key, kind\0value) 的 base32 前 8 位。

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;

use parking_lot::RwLock;
use sha2::{Digest, Sha256};

const BLOCK: usize = 64;
const MAX_VALUES: usize = 200_000;
const BASE32: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

pub(super) struct Vault {
    key: [u8; 32],
    values: RwLock<HashMap<String, String>>,
}

fn hmac_sha256(key: &[u8; 32], msg: &[u8]) -> [u8; 32] {
    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for (i, b) in key.iter().enumerate() {
        ipad[i] ^= b;
        opad[i] ^= b;
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(msg);
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner.finalize());
    let mut out = [0u8; 32];
    out.copy_from_slice(&outer.finalize());
    out
}

impl Vault {
    pub(super) fn new(key: [u8; 32]) -> Self {
        Self {
            key,
            values: RwLock::new(HashMap::new()),
        }
    }

    /// 生成占位符并把原值登记进内存 vault；同 (kind, value) 恒得同一占位符。
    pub(super) fn placeholder(&self, kind: &str, value: &str) -> String {
        let mut msg = Vec::with_capacity(kind.len() + 1 + value.len());
        msg.extend_from_slice(kind.as_bytes());
        msg.push(0);
        msg.extend_from_slice(value.as_bytes());
        let mac = hmac_sha256(&self.key, &msg);
        let n = mac[..5]
            .iter()
            .fold(0u64, |acc, b| (acc << 8) | u64::from(*b));
        let tag: String = (0..8)
            .map(|i| BASE32[((n >> (35 - 5 * i)) & 31) as usize] as char)
            .collect();
        let ph = format!("{{{{{kind}_{tag}}}}}");
        let mut map = self.values.write();
        // 满额整表清空：在途响应里的占位符都来自刚写入的请求，下次请求会重新登记
        if map.len() >= MAX_VALUES && !map.contains_key(&ph) {
            map.clear();
        }
        map.entry(ph.clone()).or_insert_with(|| value.to_string());
        ph
    }

    pub(super) fn lookup(&self, placeholder: &str) -> Option<String> {
        self.values.read().get(placeholder).cloned()
    }
}

/// 读取持久化密钥；缺失或损坏则重新生成（权限 0600）。
pub(super) fn load_or_create_key(path: &Path) -> std::io::Result<[u8; 32]> {
    if let Ok(text) = std::fs::read_to_string(path)
        && let Ok(bytes) = hex::decode(text.trim())
        && let Ok(key) = <[u8; 32]>::try_from(bytes.as_slice())
    {
        return Ok(key);
    }
    let mut key = [0u8; 32];
    key[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    key[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)?.write_all(hex::encode(key).as_bytes())?;
    Ok(key)
}
