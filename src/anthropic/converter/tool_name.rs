// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 超长工具名的缩短与还原
//!
//! Kiro 上游要求工具名不超过 64 个字符，超出即返回
//! `400 ValidationException: Invalid tool use format.`（issue #84 实测：64 个字符通过，65 个
//! 字符起失败，与模型、工具数量、工具内容无关）。MCP 插件的工具名形如
//! `mcp__plugin_<插件>_<服务>__<工具>`，很容易超限，而一个超限工具会让整个请求被拒。
//!
//! 处理方式：请求侧把超长名缩短为「前缀 + `-` + 原名 SHA-256 前 8 位十六进制」，
//! 响应侧（模型发起的 tool_use）再还原成客户端原名，否则客户端找不到对应工具。
//!
//! 缩短结果只取决于原名，不依赖请求顺序或其他工具，因此跨请求逐字节稳定，
//! 不会破坏 history[0] / tools 的 prompt cache 前缀。

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use sha2::{Digest, Sha256};

/// Kiro 上游接受的工具名最大长度（字符数）
pub(crate) const MAX_TOOL_NAME_LEN: usize = 64;

/// 哈希后缀长度（十六进制字符数）
const HASH_LEN: usize = 8;

/// 缩短名与哈希之间的分隔符。
///
/// 必须不是 `_`：OpenAI Responses 层的 `flatten_tool_name` 对超长的 `namespace__leaf`
/// 采用同样的「前 55 字符 + `_` + SHA-256 前 8 位十六进制」，与 Messages 路径对同一个
/// 长名会得到逐字节相同的结果。还原表是进程级共享的，一旦 Messages 请求先登记了
/// 该名字，Responses 请求里的同名扁平工具就会被误还原成未展开的长名，
/// 响应层再也查不到 namespace。用 `-` 区分两套产物，二者不会相等。
const HASH_SEP: char = '-';

/// 还原表容量上限。不同的超长工具名数量通常只有个位数到几十个，
/// 超限时整体清空：每次请求转换都会重新登记本次用到的缩短名，清空只影响
/// 恰好在此刻处于响应阶段的请求，且需要先出现数千个互不相同的超长工具名。
const REGISTRY_CAPACITY: usize = 4096;

/// 允许登记到还原表的原名最大字节数。
///
/// 工具名来自客户端请求，请求体上限 200MB，而还原表常驻进程内存、只按条数限制。
/// 合法工具名远小于该值；超过的名字本来就过不了上游校验，不登记只会让这次调用
/// 的名字无法还原，不会放大内存占用。
const MAX_REGISTERED_NAME_BYTES: usize = 1024;

/// 缩短名 → 原名。只在 `shorten_tool_name` 真正缩短时写入。
static REGISTRY: LazyLock<Mutex<HashMap<String, String>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// 超过上游长度限制时返回缩短后的名称，否则原样返回。
///
/// 缩短名为 `前 55 个字符 + "-" + 8 位哈希`，共 64 个字符，并登记到还原表。
pub(crate) fn shorten_tool_name(name: &str) -> String {
    if name.chars().count() <= MAX_TOOL_NAME_LEN {
        return name.to_string();
    }

    let digest = Sha256::digest(name.as_bytes());
    let suffix = &hex::encode(digest)[..HASH_LEN];
    // 前缀长度 = 总长 - 分隔符 - 哈希位数
    let prefix: String = name
        .chars()
        .take(MAX_TOOL_NAME_LEN - 1 - HASH_LEN)
        .collect();
    let short = format!("{prefix}{HASH_SEP}{suffix}");

    if name.len() > MAX_REGISTERED_NAME_BYTES {
        tracing::warn!(
            name_len = name.len(),
            "工具名异常超长，不登记还原表（响应中该工具名将不会还原）"
        );
        return short;
    }

    let mut registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    if !registry.contains_key(&short) && registry.len() >= REGISTRY_CAPACITY {
        tracing::warn!(
            entries = registry.len(),
            "工具名还原表达到上限，已整体清空；在途请求的缩短名可能无法还原"
        );
        registry.clear();
    }
    registry.insert(short.clone(), name.to_string());
    tracing::debug!(
        original = name,
        shortened = %short,
        "工具名超过 {} 个字符，已缩短后发往上游",
        MAX_TOOL_NAME_LEN
    );
    short
}

/// 把上游返回的工具名还原为客户端原名；不是缩短名时原样返回。
pub(crate) fn restore_tool_name(name: &str) -> String {
    // 缩短名恰好 64 个字符；更短的名字不可能在表里，跳过加锁
    if name.chars().count() != MAX_TOOL_NAME_LEN {
        return name.to_string();
    }
    REGISTRY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(name)
        .cloned()
        .unwrap_or_else(|| name.to_string())
}
