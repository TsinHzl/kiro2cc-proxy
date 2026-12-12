// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! AWS Event Stream 消息帧解析
//!
//! 关键安全与性能优化：
//! 1. **Prelude CRC 前置校验（修复流卡死 P0 Bug）**：在等待 `buffer.len() < total_length` 之前
//!    先校验前 8 字节的 Prelude CRC；任意损坏或错位字节不会被误当作超大合法帧永久挂死流；
//! 2. **单遍硬件加速 CRC32**：复用 `crc32fast::Hasher` 增量从 prelude 续算 message CRC；
//! 3. **零拷贝 `Bytes` 载荷**：从 `BytesMut` 通过 `split_to` 零拷贝切分 payload，避免每帧 `to_vec()`。

use super::crc::new_crc32_hasher;
use super::error::{ParseError, ParseResult};
use super::header::{Headers, parse_headers};
use bytes::{Buf, Bytes, BytesMut};

/// Prelude 固定大小 (12 字节)
pub const PRELUDE_SIZE: usize = 12;

/// 最小消息大小 (Prelude + Message CRC)
pub const MIN_MESSAGE_SIZE: usize = PRELUDE_SIZE + 4;

/// 最大消息大小限制 (16 MB)
pub const MAX_MESSAGE_SIZE: u32 = 16 * 1024 * 1024;

/// 解析后的消息帧
#[derive(Debug, Clone)]
pub struct Frame {
    /// 消息头部
    pub headers: Headers,
    /// 消息负载（零拷贝切片）
    pub payload: Bytes,
}

impl Frame {
    /// 获取消息类型
    pub fn message_type(&self) -> Option<&str> {
        self.headers.message_type()
    }

    /// 获取事件类型
    pub fn event_type(&self) -> Option<&str> {
        self.headers.event_type()
    }

    /// 将 payload 解析为 JSON
    pub fn payload_as_json<T: serde::de::DeserializeOwned>(&self) -> ParseResult<T> {
        serde_json::from_slice(&self.payload).map_err(ParseError::PayloadDeserialize)
    }

    /// 将 payload 解析为字符串
    pub fn payload_as_str(&self) -> String {
        String::from_utf8_lossy(&self.payload).to_string()
    }
}

/// 验证 prelude（长度范围 + Prelude CRC + 头部长度上界），返回 `(total_length, header_length, prelude_hasher)`
#[inline]
fn validate_prelude(buffer: &[u8]) -> ParseResult<Option<(usize, usize, crc32fast::Hasher)>> {
    if buffer.len() < PRELUDE_SIZE {
        return Ok(None);
    }

    let total_length = u32::from_be_bytes([buffer[0], buffer[1], buffer[2], buffer[3]]);
    let header_length = u32::from_be_bytes([buffer[4], buffer[5], buffer[6], buffer[7]]);
    let prelude_crc = u32::from_be_bytes([buffer[8], buffer[9], buffer[10], buffer[11]]);

    // 先验证 Prelude CRC（仅依赖前 12 字节），严禁在未校验 CRC 前盲等 total_length 字节，
    // 否则流中错位 4 字节落入 [16, 16MB] 会永久挂死解码器。
    let mut hasher = new_crc32_hasher();
    hasher.update(&buffer[..8]);
    let actual_prelude_crc = hasher.clone().finalize();
    if actual_prelude_crc != prelude_crc {
        return Err(ParseError::PreludeCrcMismatch {
            expected: prelude_crc,
            actual: actual_prelude_crc,
        });
    }

    if total_length < MIN_MESSAGE_SIZE as u32 {
        return Err(ParseError::MessageTooSmall {
            length: total_length,
            min: MIN_MESSAGE_SIZE as u32,
        });
    }

    if total_length > MAX_MESSAGE_SIZE {
        return Err(ParseError::MessageTooLarge {
            length: total_length,
            max: MAX_MESSAGE_SIZE,
        });
    }

    let total_length = total_length as usize;
    let header_length = header_length as usize;

    if buffer.len() < total_length {
        return Ok(None);
    }

    if PRELUDE_SIZE.saturating_add(header_length) > total_length - 4 {
        return Err(ParseError::HeaderParseFailed(
            "头部长度超出消息边界".to_string(),
        ));
    }

    Ok(Some((total_length, header_length, hasher)))
}

/// 零拷贝版本：直接从 `BytesMut` 中消费并切出 `Frame`（由 `EventStreamDecoder` 热路径调用）
pub(crate) fn parse_frame_from_bytes_mut(buffer: &mut BytesMut) -> ParseResult<Option<Frame>> {
    let Some((total_length, header_length, mut hasher)) = validate_prelude(buffer)? else {
        return Ok(None);
    };

    // 增量续算 Message CRC（跳过已算过的前 8 字节，硬件加速单遍扫描）
    let message_crc = u32::from_be_bytes([
        buffer[total_length - 4],
        buffer[total_length - 3],
        buffer[total_length - 2],
        buffer[total_length - 1],
    ]);
    hasher.update(&buffer[8..total_length - 4]);
    let actual_message_crc = hasher.finalize();
    if actual_message_crc != message_crc {
        return Err(ParseError::MessageCrcMismatch {
            expected: message_crc,
            actual: actual_message_crc,
        });
    }

    let headers_start = PRELUDE_SIZE;
    let headers_end = headers_start + header_length;
    let headers = parse_headers(&buffer[headers_start..headers_end], header_length)?;

    // 零拷贝切分整帧并裁剪出 payload 子视图（无堆分配、无 memcpy）
    let mut raw_frame = buffer.split_to(total_length);
    raw_frame.advance(headers_end);
    raw_frame.truncate(total_length - 4 - headers_end);
    let payload = raw_frame.freeze();

    Ok(Some(Frame { headers, payload }))
}

/// 尝试从切片解析一个完整的帧（兼容既有纯函数 API）
#[cfg(test)]
pub fn parse_frame(buffer: &[u8]) -> ParseResult<Option<(Frame, usize)>> {
    let Some((total_length, header_length, mut hasher)) = validate_prelude(buffer)? else {
        return Ok(None);
    };

    let message_crc = u32::from_be_bytes([
        buffer[total_length - 4],
        buffer[total_length - 3],
        buffer[total_length - 2],
        buffer[total_length - 1],
    ]);
    hasher.update(&buffer[8..total_length - 4]);
    let actual_message_crc = hasher.finalize();
    if actual_message_crc != message_crc {
        return Err(ParseError::MessageCrcMismatch {
            expected: message_crc,
            actual: actual_message_crc,
        });
    }

    let headers_start = PRELUDE_SIZE;
    let headers_end = headers_start + header_length;
    let headers = parse_headers(&buffer[headers_start..headers_end], header_length)?;
    let payload = Bytes::copy_from_slice(&buffer[headers_end..total_length - 4]);

    Ok(Some((Frame { headers, payload }, total_length)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kiro::parser::crc::crc32;

    #[test]
    fn test_frame_insufficient_data() {
        let buffer = [0u8; 10];
        assert!(matches!(parse_frame(&buffer), Ok(None)));
    }

    #[test]
    fn test_frame_message_too_small() {
        let mut buffer = vec![0u8; 16];
        buffer[0..4].copy_from_slice(&10u32.to_be_bytes());
        buffer[4..8].copy_from_slice(&0u32.to_be_bytes());
        let prelude_crc = crc32(&buffer[0..8]);
        buffer[8..12].copy_from_slice(&prelude_crc.to_be_bytes());

        let result = parse_frame(&buffer);
        assert!(matches!(result, Err(ParseError::MessageTooSmall { .. })));
    }

    #[test]
    fn test_corrupted_large_length_fails_prelude_crc_immediately() {
        // 回归：错位/损坏字节若伪造出 100KB 的 total_length，必须在等待数据前立刻报 PreludeCrcMismatch
        let mut buffer = [0u8; 16];
        buffer[0..4].copy_from_slice(&100_000u32.to_be_bytes());
        buffer[4..8].copy_from_slice(&0u32.to_be_bytes());
        buffer[8..12].copy_from_slice(&0xDEAD_BEEFu32.to_be_bytes());
        let result = parse_frame(&buffer);
        assert!(matches!(result, Err(ParseError::PreludeCrcMismatch { .. })));
    }
}
