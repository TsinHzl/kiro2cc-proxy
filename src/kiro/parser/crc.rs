// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! CRC32 校验实现（基于硬件加速 `crc32fast` — ARMv8 CRC32 / x86 PCLMULQDQ）
//!
//! AWS Event Stream 使用 CRC32 (ISO-HDLC/以太网/ZIP 标准，多项式 0xEDB88320)

/// 计算 CRC32 校验和 (ISO-HDLC 标准)
#[inline]
pub fn crc32(data: &[u8]) -> u32 {
    crc32fast::hash(data)
}

/// 创建增量 CRC32 计算器：用于 EventStream 单遍同时校验 prelude CRC 与 message CRC，
/// 消除前 8 字节重复计算。
#[inline]
pub fn new_crc32_hasher() -> crc32fast::Hasher {
    crc32fast::Hasher::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_crc32_empty() {
        assert_eq!(crc32(&[]), 0);
    }

    #[test]
    fn test_crc32_known_value() {
        let data = b"123456789";
        assert_eq!(crc32(data), 0xCBF43926);
    }
}
