//! 隐私脱敏：请求离开代理前把机密/个人信息替换为确定性占位符，响应中再还原。
//! 原值只存内存 vault；占位符由持久化密钥 HMAC 派生，同一值跨请求、跨重启一致，
//! 因而 history 字节稳定、prompt cache 不受影响。

mod json;
mod restore;
mod rules;
#[cfg(test)]
mod tests;
mod vault;

pub(crate) use json::{mask_request, restore_content};
pub(crate) use restore::StreamRestorer;

use std::borrow::Cow;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use rules::{Hit, Rule};
use vault::Vault;

/// `{{KIND_xxxxxxxx}}` 的长度上界，用于限制还原时的扫描窗口与流式尾部缓冲
pub(crate) const MAX_PLACEHOLDER_LEN: usize = 40;

static ENGINE: OnceLock<Engine> = OnceLock::new();
static REDACT_SECRETS: AtomicBool = AtomicBool::new(false);
static REDACT_PERSONAL: AtomicBool = AtomicBool::new(false);

pub fn set_redact_secrets(enabled: bool) {
    REDACT_SECRETS.store(enabled, Ordering::Relaxed);
}

pub fn set_redact_personal(enabled: bool) {
    REDACT_PERSONAL.store(enabled, Ordering::Relaxed);
}

#[derive(Debug, Clone, Copy)]
pub struct Scope {
    pub secrets: bool,
    pub personal: bool,
}

impl Scope {
    pub fn current() -> Self {
        Self {
            secrets: REDACT_SECRETS.load(Ordering::Relaxed),
            personal: REDACT_PERSONAL.load(Ordering::Relaxed),
        }
    }

    pub fn any(self) -> bool {
        self.secrets || self.personal
    }
}

/// 启动时调用：加载/生成密钥并编译规则。失败时开关开启的请求会被 503 拦下。
pub fn init(key_path: &Path) -> Result<(), String> {
    let key =
        vault::load_or_create_key(key_path).map_err(|e| format!("读取或创建脱敏密钥失败: {e}"))?;
    let engine = Engine::new(key).map_err(|e| format!("编译脱敏规则失败: {e}"))?;
    ENGINE
        .set(engine)
        .map_err(|_| "脱敏引擎已初始化".to_string())
}

pub fn engine() -> Option<&'static Engine> {
    ENGINE.get()
}

pub struct Engine {
    rules: Vec<Rule>,
    vault: Vault,
}

impl Engine {
    fn new(key: [u8; 32]) -> Result<Self, regex::Error> {
        Ok(Self {
            rules: rules::builtin()?,
            vault: Vault::new(key),
        })
    }

    pub fn mask_text<'a>(&self, text: &'a str, scope: Scope) -> Cow<'a, str> {
        let hits = resolve(rules::find(&self.rules, text, scope));
        if hits.is_empty() {
            return Cow::Borrowed(text);
        }
        let mut out = String::with_capacity(text.len());
        let mut cursor = 0;
        for h in hits {
            out.push_str(&text[cursor..h.start]);
            out.push_str(&self.vault.placeholder(h.kind, &text[h.start..h.end]));
            cursor = h.end;
        }
        out.push_str(&text[cursor..]);
        Cow::Owned(out)
    }

    pub fn restore_text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        self.restore_with(text, false)
    }

    /// 还原落在 JSON 字符串内部的片段（tool_use 的 partial_json）：原值先做 JSON 转义
    pub fn restore_json_fragment<'a>(&self, text: &'a str) -> Cow<'a, str> {
        self.restore_with(text, true)
    }

    fn restore_with<'a>(&self, text: &'a str, json: bool) -> Cow<'a, str> {
        if !text.contains("{{") {
            return Cow::Borrowed(text);
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(i) = rest.find("{{") {
            out.push_str(&rest[..i]);
            let tail = &rest[i..];
            let found = placeholder_end(tail)
                .and_then(|end| self.vault.lookup(&tail[..end]).map(|v| (end, v)));
            match found {
                Some((end, v)) => {
                    if json {
                        out.push_str(&json_escape(&v));
                    } else {
                        out.push_str(&v);
                    }
                    rest = &tail[end..];
                }
                None => {
                    out.push_str("{{");
                    rest = &tail[2..];
                }
            }
        }
        out.push_str(rest);
        Cow::Owned(out)
    }
}

/// `tail` 以 `{{` 开头；返回窗口内第一个 `}}` 之后的字节下标
fn placeholder_end(tail: &str) -> Option<usize> {
    let b = tail.as_bytes();
    let limit = b.len().min(MAX_PLACEHOLDER_LEN);
    (2..limit.saturating_sub(1))
        .find(|&k| b[k] == b'}' && b[k + 1] == b'}')
        .map(|k| k + 2)
}

fn json_escape(v: &str) -> String {
    let quoted = serde_json::to_string(v).unwrap_or_default();
    quoted
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or_default()
        .to_string()
}

/// 同起点取最长，其余重叠丢弃
fn resolve(mut hits: Vec<Hit>) -> Vec<Hit> {
    hits.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    let mut out: Vec<Hit> = Vec::with_capacity(hits.len());
    let mut last_end = 0;
    for h in hits {
        if h.start >= last_end {
            last_end = h.end;
            out.push(h);
        }
    }
    out
}
