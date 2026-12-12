// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! AWS Event Stream 头部解析
//!
//! 高性能零分配热路径优化：
//! - 99.9% 的 Kiro 流式帧仅携带 `:message-type`、`:event-type`、`:content-type`、
//!   `:exception-type`、`:error-code` 这几个已知短字符串头；
//! - 内联字段 + 常见枚举值静态字符串匹配（`Cow<'static, str>`），完全消除每帧
//!   `HashMap` 与 6 次 `String` 堆分配；非标准自定义头才惰性分配 `extra` 哈希表；
//! - 严格以 `&data[..header_length]` 切片解析，杜绝越界读入 payload。

use super::error::{ParseError, ParseResult};
use std::borrow::Cow;
use std::collections::HashMap;

/// 头部值类型标识
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderValueType {
    BoolTrue = 0,
    BoolFalse = 1,
    Byte = 2,
    Short = 3,
    Integer = 4,
    Long = 5,
    ByteArray = 6,
    String = 7,
    Timestamp = 8,
    Uuid = 9,
}

impl TryFrom<u8> for HeaderValueType {
    type Error = ParseError;

    fn try_from(value: u8) -> ParseResult<Self> {
        match value {
            0 => Ok(Self::BoolTrue),
            1 => Ok(Self::BoolFalse),
            2 => Ok(Self::Byte),
            3 => Ok(Self::Short),
            4 => Ok(Self::Integer),
            5 => Ok(Self::Long),
            6 => Ok(Self::ByteArray),
            7 => Ok(Self::String),
            8 => Ok(Self::Timestamp),
            9 => Ok(Self::Uuid),
            _ => Err(ParseError::InvalidHeaderType(value)),
        }
    }
}

/// 头部值
#[derive(Debug, Clone, PartialEq)]
pub enum HeaderValue {
    Bool(bool),
    Byte(i8),
    Short(i16),
    Integer(i32),
    Long(i64),
    ByteArray(Vec<u8>),
    String(String),
    Timestamp(i64),
    Uuid([u8; 16]),
}

impl HeaderValue {
    /// 尝试获取字符串值
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }
}

/// 将高频 AWS EventStream 已知字符串头值映射为 `&'static str`，完全零堆分配
#[inline]
fn intern_known_header_str(bytes: &[u8]) -> Cow<'static, str> {
    match bytes {
        b"event" => Cow::Borrowed("event"),
        b"exception" => Cow::Borrowed("exception"),
        b"error" => Cow::Borrowed("error"),
        b"application/json" => Cow::Borrowed("application/json"),
        b"assistantResponseEvent" => Cow::Borrowed("assistantResponseEvent"),
        b"toolUseEvent" => Cow::Borrowed("toolUseEvent"),
        b"meteringEvent" => Cow::Borrowed("meteringEvent"),
        b"contextUsageEvent" => Cow::Borrowed("contextUsageEvent"),
        b"reasoningContentEvent" => Cow::Borrowed("reasoningContentEvent"),
        b"codeReferenceEvent" => Cow::Borrowed("codeReferenceEvent"),
        b"supplementaryWebLinksEvent" => Cow::Borrowed("supplementaryWebLinksEvent"),
        b"invalidStateEvent" => Cow::Borrowed("invalidStateEvent"),
        b"followupPromptEvent" => Cow::Borrowed("followupPromptEvent"),
        _ => Cow::Owned(String::from_utf8_lossy(bytes).into_owned()),
    }
}

/// 消息头部集合（高频已知标准头内联零分配存储，其他自定义头惰性落入 `extra`）
#[derive(Debug, Clone, Default)]
pub struct Headers {
    message_type: Option<Cow<'static, str>>,
    event_type: Option<Cow<'static, str>>,
    exception_type: Option<Cow<'static, str>>,
    error_code: Option<Cow<'static, str>>,
    content_type: Option<Cow<'static, str>>,
    extra: Option<HashMap<String, HeaderValue>>,
}

impl Headers {
    /// 创建空的头部集合
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// 插入头部（保持与既有 API 完全兼容）
    pub fn insert(&mut self, name: String, value: HeaderValue) {
        if let HeaderValue::String(ref s) = value {
            match name.as_str() {
                ":message-type" => {
                    self.message_type = Some(intern_known_header_str(s.as_bytes()));
                    return;
                }
                ":event-type" => {
                    self.event_type = Some(intern_known_header_str(s.as_bytes()));
                    return;
                }
                ":exception-type" => {
                    self.exception_type = Some(intern_known_header_str(s.as_bytes()));
                    return;
                }
                ":error-code" => {
                    self.error_code = Some(intern_known_header_str(s.as_bytes()));
                    return;
                }
                ":content-type" => {
                    self.content_type = Some(intern_known_header_str(s.as_bytes()));
                    return;
                }
                _ => {}
            }
        }
        self.extra
            .get_or_insert_with(HashMap::new)
            .insert(name, value);
    }

    /// 获取非标准自定义头部值
    #[cfg(test)]
    pub fn get(&self, name: &str) -> Option<&HeaderValue> {
        self.extra.as_ref()?.get(name)
    }

    /// 获取字符串类型的头部值
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn get_string(&self, name: &str) -> Option<&str> {
        match name {
            ":message-type" => self.message_type.as_deref(),
            ":event-type" => self.event_type.as_deref(),
            ":exception-type" => self.exception_type.as_deref(),
            ":error-code" => self.error_code.as_deref(),
            ":content-type" => self.content_type.as_deref(),
            _ => self.extra.as_ref()?.get(name).and_then(HeaderValue::as_str),
        }
    }

    /// 获取消息类型 (:message-type)
    #[inline]
    pub fn message_type(&self) -> Option<&str> {
        self.message_type.as_deref()
    }

    /// 获取事件类型 (:event-type)
    #[inline]
    pub fn event_type(&self) -> Option<&str> {
        self.event_type.as_deref()
    }

    /// 获取异常类型 (:exception-type)
    #[inline]
    pub fn exception_type(&self) -> Option<&str> {
        self.exception_type.as_deref()
    }

    /// 获取错误代码 (:error-code)
    #[inline]
    pub fn error_code(&self) -> Option<&str> {
        self.error_code.as_deref()
    }
}

/// 从字节流解析头部（严格限制在 `&data[..header_length]` 切片内，零 HashMap / 零热路径 String 分配）
pub fn parse_headers(data: &[u8], header_length: usize) -> ParseResult<Headers> {
    if data.len() < header_length {
        return Err(ParseError::Incomplete {
            needed: header_length,
            available: data.len(),
        });
    }
    let data = &data[..header_length];

    let mut headers = Headers::new();
    let mut offset = 0;

    while offset < header_length {
        let name_len = data[offset] as usize;
        offset += 1;

        if name_len == 0 {
            return Err(ParseError::HeaderParseFailed(
                "头部名称长度不能为 0".to_string(),
            ));
        }

        if offset + name_len > header_length {
            return Err(ParseError::HeaderParseFailed(format!(
                "头部名称越界: 需要 {} 字节，剩余 {} 字节",
                name_len,
                header_length - offset
            )));
        }
        let name_bytes = &data[offset..offset + name_len];
        offset += name_len;

        if offset >= header_length {
            return Err(ParseError::HeaderParseFailed(
                "头部缺少值类型字节".to_string(),
            ));
        }
        let value_type = HeaderValueType::try_from(data[offset])?;
        offset += 1;

        // 零分配快路径：99.9% 的标准头均为 String 类型
        if value_type == HeaderValueType::String {
            if offset + 2 > header_length {
                return Err(ParseError::HeaderParseFailed(
                    "字符串头部缺少长度字段".to_string(),
                ));
            }
            let val_len = u16::from_be_bytes([data[offset], data[offset + 1]]) as usize;
            offset += 2;
            if offset + val_len > header_length {
                return Err(ParseError::HeaderParseFailed(format!(
                    "字符串头部值越界: 需要 {} 字节，剩余 {} 字节",
                    val_len,
                    header_length - offset
                )));
            }
            let val_bytes = &data[offset..offset + val_len];
            offset += val_len;

            match name_bytes {
                b":message-type" => {
                    headers.message_type = Some(intern_known_header_str(val_bytes));
                    continue;
                }
                b":event-type" => {
                    headers.event_type = Some(intern_known_header_str(val_bytes));
                    continue;
                }
                b":exception-type" => {
                    headers.exception_type = Some(intern_known_header_str(val_bytes));
                    continue;
                }
                b":error-code" => {
                    headers.error_code = Some(intern_known_header_str(val_bytes));
                    continue;
                }
                b":content-type" => {
                    headers.content_type = Some(intern_known_header_str(val_bytes));
                    continue;
                }
                _ => {
                    let name = String::from_utf8_lossy(name_bytes).into_owned();
                    let val = String::from_utf8_lossy(val_bytes).into_owned();
                    headers.insert(name, HeaderValue::String(val));
                    continue;
                }
            }
        }

        let name = String::from_utf8_lossy(name_bytes).into_owned();
        let value = parse_header_value(&data[offset..], value_type, &mut offset)?;
        headers.insert(name, value);
    }

    Ok(headers)
}

/// 解析非 String 头部值（边界已被上层截断至 `header_length`）
fn parse_header_value(
    data: &[u8],
    value_type: HeaderValueType,
    global_offset: &mut usize,
) -> ParseResult<HeaderValue> {
    let mut local_offset = 0;

    let result = match value_type {
        HeaderValueType::BoolTrue => Ok(HeaderValue::Bool(true)),
        HeaderValueType::BoolFalse => Ok(HeaderValue::Bool(false)),
        HeaderValueType::Byte => {
            ensure_bytes(data, 1)?;
            let v = data[0] as i8;
            local_offset = 1;
            Ok(HeaderValue::Byte(v))
        }
        HeaderValueType::Short => {
            ensure_bytes(data, 2)?;
            let v = i16::from_be_bytes([data[0], data[1]]);
            local_offset = 2;
            Ok(HeaderValue::Short(v))
        }
        HeaderValueType::Integer => {
            ensure_bytes(data, 4)?;
            let v = i32::from_be_bytes([data[0], data[1], data[2], data[3]]);
            local_offset = 4;
            Ok(HeaderValue::Integer(v))
        }
        HeaderValueType::Long => {
            ensure_bytes(data, 8)?;
            let v = i64::from_be_bytes([
                data[0], data[1], data[2], data[3], data[4], data[5], data[6], data[7],
            ]);
            local_offset = 8;
            Ok(HeaderValue::Long(v))
        }
        HeaderValueType::Timestamp => {
            ensure_bytes(data, 8)?;
            let v = i64::from_be_bytes([
                data[0], data[1], data[2], data[3], data[4], data[5], data[6], data[7],
            ]);
            local_offset = 8;
            Ok(HeaderValue::Timestamp(v))
        }
        HeaderValueType::ByteArray => {
            ensure_bytes(data, 2)?;
            let len = u16::from_be_bytes([data[0], data[1]]) as usize;
            ensure_bytes(data, 2 + len)?;
            let v = data[2..2 + len].to_vec();
            local_offset = 2 + len;
            Ok(HeaderValue::ByteArray(v))
        }
        HeaderValueType::String => {
            ensure_bytes(data, 2)?;
            let len = u16::from_be_bytes([data[0], data[1]]) as usize;
            ensure_bytes(data, 2 + len)?;
            let v = String::from_utf8_lossy(&data[2..2 + len]).into_owned();
            local_offset = 2 + len;
            Ok(HeaderValue::String(v))
        }
        HeaderValueType::Uuid => {
            ensure_bytes(data, 16)?;
            let mut uuid = [0u8; 16];
            uuid.copy_from_slice(&data[..16]);
            local_offset = 16;
            Ok(HeaderValue::Uuid(uuid))
        }
    };

    *global_offset += local_offset;
    result
}

fn ensure_bytes(data: &[u8], needed: usize) -> ParseResult<()> {
    if data.len() < needed {
        Err(ParseError::HeaderParseFailed(format!(
            "头部值越界: 需要 {} 字节，剩余 {} 字节",
            needed,
            data.len()
        )))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_header_value_type_conversion() {
        assert_eq!(
            HeaderValueType::try_from(0).unwrap(),
            HeaderValueType::BoolTrue
        );
        assert_eq!(
            HeaderValueType::try_from(7).unwrap(),
            HeaderValueType::String
        );
        assert!(HeaderValueType::try_from(10).is_err());
    }

    #[test]
    fn test_header_value_as_str() {
        let value = HeaderValue::String("test".to_string());
        assert_eq!(value.as_str(), Some("test"));

        let value = HeaderValue::Bool(true);
        assert_eq!(value.as_str(), None);
    }

    #[test]
    fn test_headers_get_string() {
        let mut headers = Headers::new();
        headers.insert(
            ":message-type".to_string(),
            HeaderValue::String("event".to_string()),
        );
        assert_eq!(headers.message_type(), Some("event"));
    }

    #[test]
    fn many_custom_headers_keep_last_value() {
        let mut headers = Headers::new();
        for i in 0..128 {
            headers.insert(format!("custom-{i}"), HeaderValue::Integer(i));
        }
        headers.insert("custom-17".into(), HeaderValue::String("latest".into()));
        assert_eq!(headers.get_string("custom-17"), Some("latest"));
        assert!(matches!(
            headers.get("custom-127"),
            Some(HeaderValue::Integer(127))
        ));
    }

    #[test]
    fn test_parse_headers_string() {
        let data = [1u8, b'x', 7, 0, 2, b'a', b'b'];
        let headers = parse_headers(&data, data.len()).unwrap();
        assert_eq!(headers.get_string("x"), Some("ab"));
        assert!(headers.get("x").is_some());
    }
}
