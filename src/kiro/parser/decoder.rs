// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! AWS Event Stream 流式解码器
//!
//! 使用状态机处理流式数据，支持断点续传和容错处理
//!
//! ## 状态机设计
//!
//! 参考 kiro-kt 项目的状态机设计，采用四态模型：
//!
//! ```text
//! ┌─────────────────┐
//! │      Ready      │  (初始态，就绪接收数据)
//! └────────┬────────┘
//!          │ decode_chunk() 提供数据
//!          ↓
//! ┌─────────────────┐
//! │     Parsing     │  decode() 尝试解析
//! └────────┬────────┘
//!          │
//!     ┌────┴────────────┐
//!     ↓                 ↓
//!  [成功]            [失败]
//!     │                 │
//!     ↓                 ├─> error_count++
//! ┌─────────┐           │
//! │  Ready  │           ├─> error_count < max_errors?
//! └─────────┘           │    YES → Recovering → Ready
//!                       │    NO  ↓
//!                  ┌────────────┐
//!                  │   Stopped  │ (终止态)
//!                  └────────────┘
//! ```

use super::error::{ParseError, ParseResult};
use super::frame::{Frame, PRELUDE_SIZE, parse_frame_from_bytes_mut};
use bytes::{Buf, BytesMut};

/// 默认最大缓冲区大小 (16 MB)
pub const DEFAULT_MAX_BUFFER_SIZE: usize = 16 * 1024 * 1024;

/// 默认最大连续错误数
pub const DEFAULT_MAX_ERRORS: usize = 5;

/// 默认初始缓冲区容量
pub const DEFAULT_BUFFER_CAPACITY: usize = 8192;

/// 解码器状态
///
/// 采用四态模型，参考 kiro-kt 的设计：
/// - Ready: 就绪状态，可以接收数据
/// - Parsing: 正在解析帧
/// - Recovering: 恢复中（尝试跳过损坏数据）
/// - Stopped: 已停止（错误过多，终止态）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecoderState {
    /// 就绪，可以接收数据
    Ready,
    /// 正在解析帧
    Parsing,
    /// 恢复中（跳过损坏数据）
    Recovering,
    /// 已停止（错误过多）
    Stopped,
}

/// 流式事件解码器
///
/// 用于从字节流中解析 AWS Event Stream 消息帧
///
/// # Example
///
/// ```rust,ignore
/// use kiro_rs::kiro::parser::EventStreamDecoder;
///
/// let mut decoder = EventStreamDecoder::new();
///
/// // 交替接收数据并解码可用帧
/// for result in decoder.decode_chunk(chunk) {
///     match result {
///         Ok(frame) => println!("Got frame: {:?}", frame.event_type()),
///         Err(e) => eprintln!("Parse error: {}", e),
///     }
/// }
/// ```
pub struct EventStreamDecoder {
    /// 内部缓冲区
    buffer: BytesMut,
    /// 当前状态
    state: DecoderState,
    /// 已处理的帧数量
    frames_decoded: usize,
    /// 连续错误计数
    error_count: usize,
    /// 最大连续错误数
    max_errors: usize,
    /// 最大缓冲区大小
    max_buffer_size: usize,
    /// 跳过的字节数（用于调试）
    bytes_skipped: usize,
}

impl Default for EventStreamDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl EventStreamDecoder {
    /// 创建新的解码器
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_BUFFER_CAPACITY)
    }

    /// 创建具有指定缓冲区大小的解码器
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            buffer: BytesMut::with_capacity(capacity),
            state: DecoderState::Ready,
            frames_decoded: 0,
            error_count: 0,
            max_errors: DEFAULT_MAX_ERRORS,
            max_buffer_size: DEFAULT_MAX_BUFFER_SIZE,
            bytes_skipped: 0,
        }
    }

    /// 创建具有自定义配置的解码器
    #[cfg(test)]
    pub fn with_config(capacity: usize, max_errors: usize, max_buffer_size: usize) -> Self {
        Self {
            buffer: BytesMut::with_capacity(capacity),
            state: DecoderState::Ready,
            frames_decoded: 0,
            error_count: 0,
            max_errors,
            max_buffer_size,
            bytes_skipped: 0,
        }
    }

    /// 尝试解码下一个帧
    ///
    /// # Returns
    /// - `Ok(Some(frame))` - 成功解码一个帧
    /// - `Ok(None)` - 数据不足，需要更多数据
    /// - `Err(e)` - 解码错误
    pub fn decode(&mut self) -> ParseResult<Option<Frame>> {
        // 如果已停止，直接返回错误
        if self.state == DecoderState::Stopped {
            return Err(ParseError::TooManyErrors {
                count: self.error_count,
                last_error: "解码器已停止".to_string(),
            });
        }

        // 缓冲区为空，保持 Ready 状态
        if self.buffer.is_empty() {
            self.state = DecoderState::Ready;
            return Ok(None);
        }

        // 转移到 Parsing 状态
        self.state = DecoderState::Parsing;

        match parse_frame_from_bytes_mut(&mut self.buffer) {
            Ok(Some(frame)) => {
                // 成功解析：parse_frame_from_bytes_mut 已通过 BytesMut::split_to 零拷贝推进缓冲
                self.state = DecoderState::Ready;
                self.frames_decoded += 1;
                self.error_count = 0; // 重置连续错误计数
                Ok(Some(frame))
            }
            Ok(None) => {
                // 数据不足，回到 Ready 状态等待更多数据
                self.state = DecoderState::Ready;
                Ok(None)
            }
            Err(e) => {
                self.error_count += 1;
                let error_msg = e.to_string();

                // 检查是否超过最大错误数
                if self.error_count >= self.max_errors {
                    self.state = DecoderState::Stopped;
                    tracing::error!(
                        "解码器停止: 连续 {} 次错误，最后错误: {}",
                        self.error_count,
                        error_msg
                    );
                    return Err(ParseError::TooManyErrors {
                        count: self.error_count,
                        last_error: error_msg,
                    });
                }

                // 根据错误类型采用不同的恢复策略
                self.try_recover(&e);
                self.state = DecoderState::Recovering;
                Err(e)
            }
        }
    }

    /// 按缓冲区剩余容量分批接收数据，每次填充之间先消费已到齐的帧。
    pub fn decode_chunk<'a>(&'a mut self, data: &'a [u8]) -> DecodeIter<'a> {
        DecodeIter {
            decoder: self,
            remaining: data,
            done: false,
        }
    }

    /// 在 HTTP EOF 时检查最后一帧是否已完整解码。
    pub fn finish_eof(&self) -> ParseResult<()> {
        if self.state == DecoderState::Stopped {
            return Err(ParseError::TooManyErrors {
                count: self.error_count,
                last_error: "解码器已停止".to_string(),
            });
        }
        if self.buffer.is_empty() {
            return Ok(());
        }
        let needed = if self.buffer.len() >= PRELUDE_SIZE {
            u32::from_be_bytes(self.buffer[..4].try_into().unwrap()) as usize
        } else {
            PRELUDE_SIZE
        };
        Err(ParseError::Incomplete {
            needed,
            available: self.buffer.len(),
        })
    }

    /// 尝试容错恢复
    ///
    /// 根据错误类型采用不同的恢复策略（参考 kiro-kt 的设计）：
    /// - Prelude 阶段错误（CRC 失败、长度异常）：跳过 1 字节，尝试找下一帧边界
    /// - Data 阶段错误（Message CRC 失败、Header 解析失败）：跳过整个损坏帧
    fn try_recover(&mut self, error: &ParseError) {
        if self.buffer.is_empty() {
            return;
        }

        match error {
            // Prelude 阶段错误：可能是帧边界错位，逐字节扫描找下一个有效边界
            ParseError::PreludeCrcMismatch { .. }
            | ParseError::MessageTooSmall { .. }
            | ParseError::MessageTooLarge { .. } => {
                let skipped_byte = self.buffer[0];
                self.buffer.advance(1);
                self.bytes_skipped += 1;
                tracing::warn!(
                    "Prelude 错误恢复: 跳过字节 0x{:02x} (累计跳过 {} 字节)",
                    skipped_byte,
                    self.bytes_skipped
                );
            }

            // Data 阶段错误：帧边界正确但数据损坏，跳过整个帧
            ParseError::MessageCrcMismatch { .. }
            | ParseError::HeaderParseFailed(_)
            | ParseError::InvalidHeaderType(_) => {
                // 尝试读取 total_length 来跳过整帧
                if self.buffer.len() >= PRELUDE_SIZE {
                    let total_length = u32::from_be_bytes([
                        self.buffer[0],
                        self.buffer[1],
                        self.buffer[2],
                        self.buffer[3],
                    ]) as usize;

                    // 确保 total_length 合理且缓冲区有足够数据
                    if total_length >= 16 && total_length <= self.buffer.len() {
                        tracing::warn!("Data 错误恢复: 跳过损坏帧 ({} 字节)", total_length);
                        self.buffer.advance(total_length);
                        self.bytes_skipped += total_length;
                        return;
                    }
                }

                // 无法确定帧长度，回退到逐字节跳过
                let skipped_byte = self.buffer[0];
                self.buffer.advance(1);
                self.bytes_skipped += 1;
                tracing::warn!(
                    "Data 错误恢复 (回退): 跳过字节 0x{:02x} (累计跳过 {} 字节)",
                    skipped_byte,
                    self.bytes_skipped
                );
            }

            // 其他错误：逐字节跳过
            _ => {
                let skipped_byte = self.buffer[0];
                self.buffer.advance(1);
                self.bytes_skipped += 1;
                tracing::warn!(
                    "通用错误恢复: 跳过字节 0x{:02x} (累计跳过 {} 字节)",
                    skipped_byte,
                    self.bytes_skipped
                );
            }
        }
    }

    // ==================== 生命周期管理方法 ====================

    /// 重置解码器到初始状态
    ///
    /// 清空缓冲区和所有计数器，恢复到 Ready 状态
    #[cfg(test)]
    pub fn reset(&mut self) {
        self.buffer.clear();
        self.state = DecoderState::Ready;
        self.frames_decoded = 0;
        self.error_count = 0;
        self.bytes_skipped = 0;
    }

    /// 获取当前状态
    #[cfg(test)]
    pub fn state(&self) -> DecoderState {
        self.state
    }

    /// 检查是否处于 Ready 状态
    #[cfg(test)]
    pub fn is_ready(&self) -> bool {
        self.state == DecoderState::Ready
    }

    /// 检查是否处于 Stopped 状态
    #[cfg(test)]
    pub fn is_stopped(&self) -> bool {
        self.state == DecoderState::Stopped
    }

    /// 检查是否处于 Recovering 状态
    #[cfg(test)]
    pub fn is_recovering(&self) -> bool {
        self.state == DecoderState::Recovering
    }

    /// 获取已解码的帧数量
    #[cfg(test)]
    pub fn frames_decoded(&self) -> usize {
        self.frames_decoded
    }

    /// 获取当前连续错误计数
    #[cfg(test)]
    pub fn error_count(&self) -> usize {
        self.error_count
    }

    /// 获取缓冲区中待处理的字节数
    #[cfg(test)]
    pub fn buffer_len(&self) -> usize {
        self.buffer.len()
    }

    /// 尝试从 Stopped 状态恢复
    ///
    /// 重置错误计数并转移到 Ready 状态
    /// 注意：缓冲区内容保留，可能仍包含损坏数据
    #[cfg(test)]
    pub fn try_resume(&mut self) {
        if self.state == DecoderState::Stopped {
            self.error_count = 0;
            self.state = DecoderState::Ready;
            tracing::info!("解码器从 Stopped 状态恢复");
        }
    }
}

/// 解码迭代器
pub struct DecodeIter<'a> {
    decoder: &'a mut EventStreamDecoder,
    remaining: &'a [u8],
    done: bool,
}

impl Iterator for DecodeIter<'_> {
    type Item = ParseResult<Frame>;

    fn next(&mut self) -> Option<Self::Item> {
        while !self.done {
            match self.decoder.decode() {
                Ok(Some(frame)) => return Some(Ok(frame)),
                Err(error) => {
                    self.done = self.decoder.state == DecoderState::Stopped;
                    return Some(Err(error));
                }
                Ok(None) if self.remaining.is_empty() => self.done = true,
                Ok(None) => {
                    let free = self.decoder.max_buffer_size - self.decoder.buffer.len();
                    if free == 0 {
                        self.done = true;
                        return Some(Err(ParseError::BufferOverflow {
                            size: self.decoder.buffer.len().saturating_add(1),
                            max: self.decoder.max_buffer_size,
                        }));
                    }
                    let (next, remaining) = self.remaining.split_at(free.min(self.remaining.len()));
                    self.remaining = remaining;
                    self.decoder.buffer.extend_from_slice(next);
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decoder_new() {
        let decoder = EventStreamDecoder::new();
        assert_eq!(decoder.state(), DecoderState::Ready);
        assert_eq!(decoder.frames_decoded(), 0);
        assert_eq!(decoder.error_count(), 0);
    }

    #[test]
    fn test_decoder_feed() {
        let mut decoder = EventStreamDecoder::new();
        assert!(decoder.decode_chunk(&[1, 2, 3, 4]).next().is_none());
        assert_eq!(decoder.buffer_len(), 4);
    }

    #[test]
    fn test_decoder_buffer_overflow() {
        let mut decoder = EventStreamDecoder::with_config(8, 5, 8);
        let result = decoder.decode_chunk(&minimal_valid_frame()).next();
        assert!(matches!(
            result,
            Some(Err(ParseError::BufferOverflow { .. }))
        ));
    }

    #[test]
    fn test_decoder_insufficient_data() {
        let mut decoder = EventStreamDecoder::new();
        assert!(decoder.decode_chunk(&[0u8; 10]).next().is_none());
        assert!(matches!(
            decoder.finish_eof(),
            Err(ParseError::Incomplete { available: 10, .. })
        ));
        assert_eq!(decoder.state(), DecoderState::Ready);
    }

    #[test]
    fn test_decoder_reset() {
        let mut decoder = EventStreamDecoder::new();
        assert!(decoder.decode_chunk(&[1, 2, 3, 4]).next().is_none());

        decoder.reset();
        assert_eq!(decoder.state(), DecoderState::Ready);
        assert_eq!(decoder.buffer_len(), 0);
        assert_eq!(decoder.frames_decoded(), 0);
    }

    #[test]
    fn test_decoder_state_transitions() {
        let decoder = EventStreamDecoder::new();

        // 初始状态
        assert!(decoder.is_ready());
        assert!(!decoder.is_stopped());
        assert!(!decoder.is_recovering());
    }

    #[test]
    fn test_decoder_try_resume() {
        let mut decoder = EventStreamDecoder::new();

        // 手动设置为 Stopped 状态进行测试
        decoder.state = DecoderState::Stopped;
        decoder.error_count = 5;

        decoder.try_resume();
        assert!(decoder.is_ready());
        assert_eq!(decoder.error_count(), 0);
    }

    /// 构造一个最小合法空帧（total_length=16，无 header 无 payload）
    fn minimal_valid_frame() -> Vec<u8> {
        use crate::kiro::parser::crc::crc32;
        let mut buf = vec![0u8; 16];
        buf[0..4].copy_from_slice(&16u32.to_be_bytes()); // total_length
        buf[4..8].copy_from_slice(&0u32.to_be_bytes()); // header_length
        let prelude_crc = crc32(&buf[0..8]);
        buf[8..12].copy_from_slice(&prelude_crc.to_be_bytes());
        let message_crc = crc32(&buf[0..12]); // 整个消息不含最后 4 字节
        buf[12..16].copy_from_slice(&message_crc.to_be_bytes());
        buf
    }

    #[test]
    fn max_frame_tail_and_next_frame_in_same_chunk() {
        use crate::kiro::parser::crc::crc32;
        let size = DEFAULT_MAX_BUFFER_SIZE;
        let mut bytes = vec![0; size];
        bytes[..4].copy_from_slice(&(size as u32).to_be_bytes());
        let prelude_crc = crc32(&bytes[..8]);
        bytes[8..12].copy_from_slice(&prelude_crc.to_be_bytes());
        let crc = crc32(&bytes[..size - 4]);
        bytes[size - 4..].copy_from_slice(&crc.to_be_bytes());
        bytes.extend(minimal_valid_frame());

        // Exercise both an oversized HTTP chunk and one that straddles the boundary.
        for split in [0, size - 4] {
            let mut decoder = EventStreamDecoder::new();
            assert!(decoder.decode_chunk(&bytes[..split]).next().is_none());
            let lengths = decoder
                .decode_chunk(&bytes[split..])
                .map(|frame| frame.unwrap().payload.len())
                .collect::<Vec<_>>();
            assert_eq!(lengths, [size - 16, 0]);
            decoder.finish_eof().unwrap();
        }
    }

    #[test]
    fn stopped_decoder_fails_eof() {
        let mut decoder = EventStreamDecoder::new();
        assert!(
            decoder
                .decode_chunk(&[0xff; 32])
                .any(|r| matches!(r, Err(ParseError::TooManyErrors { .. })))
        );
        assert!(matches!(
            decoder.finish_eof(),
            Err(ParseError::TooManyErrors { .. })
        ));
    }

    #[test]
    fn invalid_header_length_preserves_next_frame_for_every_split() {
        let good = minimal_valid_frame();
        let mut bad = good.clone();
        bad[4..8].copy_from_slice(&1u32.to_be_bytes());
        let crc = crate::kiro::parser::crc::crc32(&bad[..8]);
        bad[8..12].copy_from_slice(&crc.to_be_bytes());
        let data = [good.as_slice(), &bad, &good].concat();
        for split in 0..=data.len() {
            let mut decoder = EventStreamDecoder::new();
            let mut errors = 0;
            for chunk in [&data[..split], &data[split..]] {
                errors += decoder.decode_chunk(chunk).filter(Result::is_err).count();
            }
            assert_eq!((decoder.frames_decoded(), errors), (2, 1), "split={split}");
        }
    }

    /// 回归：坏字节前缀 + 合法帧在同一次 decode_chunk 中都应被处理。
    /// 修复前 Recovering 状态会让迭代器提前 return None，导致坏帧之后
    /// 的有效帧被丢弃（若是最后一个 chunk 则永久丢失）。
    #[test]
    fn test_decode_iter_continues_after_recovery() {
        let mut decoder = EventStreamDecoder::new();
        let mut data = vec![0xFFu8]; // 1 个坏字节，触发 Prelude 错误 + 逐字节跳过
        data.extend_from_slice(&minimal_valid_frame());

        let mut frames = 0;
        let mut errors = 0;
        for result in decoder.decode_chunk(&data) {
            match result {
                Ok(_) => frames += 1,
                Err(_) => errors += 1,
            }
        }

        // 坏字节产生 1 次错误，但合法帧仍在同一次迭代中被解出
        assert_eq!(frames, 1, "坏字节之后的合法帧应在同一 chunk 内被解码");
        assert!(errors >= 1, "坏字节应产生至少一次错误");
        assert_eq!(decoder.frames_decoded(), 1);
    }
}
