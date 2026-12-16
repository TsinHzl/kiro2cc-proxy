//! JSON 遍历：请求侧脱敏与非流式响应还原。

use std::borrow::Cow;

use serde_json::{Map, Value};

use super::{Engine, Scope, engine};
use crate::anthropic::types::MessagesRequest;

/// 带签名的内容不可改动，否则客户端回传后签名校验失败
const SKIP_KEYS: [&str; 2] = ["signature", "encrypted_content"];

/// 脱敏开启但引擎不可用（密钥/规则初始化失败）；调用方应返回 503，不得转发
#[derive(Debug)]
pub(crate) struct Unavailable;

type Transform<'f> = dyn for<'a> Fn(&'a str) -> Cow<'a, str> + 'f;

/// 请求侧跳过图片/文档 base64 载荷；响应侧 `type:"base64"` 形态可能是模型回填的
/// tool_use.input（含占位符），必须正常还原
#[derive(Clone, Copy)]
enum Mode {
    Mask,
    Restore,
}

/// `Cow` 临时值在 let 语句结束即释放，再写回 `s`，避开借用冲突
fn replace_with(s: &mut String, f: impl FnOnce(&str) -> Cow<'_, str>) {
    let new = match f(s) {
        Cow::Owned(new) => Some(new),
        Cow::Borrowed(_) => None,
    };
    if let Some(new) = new {
        *s = new;
    }
}

fn walk(v: &mut Value, f: &Transform, mode: Mode) {
    match v {
        Value::String(s) => replace_with(s, f),
        Value::Array(items) => items.iter_mut().for_each(|x| walk(x, f, mode)),
        Value::Object(map) => {
            if matches!(mode, Mode::Mask) && is_base64_source(map) {
                return;
            }
            for (k, x) in map.iter_mut() {
                if !SKIP_KEYS.contains(&k.as_str()) {
                    walk(x, f, mode);
                }
            }
        }
        _ => {}
    }
}

fn is_base64_source(map: &Map<String, Value>) -> bool {
    map.get("type").and_then(Value::as_str) == Some("base64")
}

impl Engine {
    pub fn mask_value(&self, v: &mut Value, scope: Scope) {
        walk(v, &|s| self.mask_text(s, scope), Mode::Mask);
    }

    pub fn restore_value(&self, v: &mut Value) {
        walk(v, &|s| self.restore_text(s), Mode::Restore);
    }

    /// 脱敏范围：system 文本与 messages 内容（含 tool_use.input、tool_result）。
    /// 不处理 tools 定义、metadata 与图片 base64。
    pub(super) fn mask_messages_request(&self, req: &mut MessagesRequest, scope: Scope) {
        for sys in req.system.iter_mut().flatten() {
            replace_with(&mut sys.text, |s| self.mask_text(s, scope));
        }
        for msg in &mut req.messages {
            self.mask_value(&mut msg.content, scope);
        }
    }
}

/// 非流式响应：还原 content 块里的占位符（text / thinking / tool_use.input 等）。
/// 只以请求入口脱敏时的 Scope 快照为前提（不读响应时刻的开关），
/// 避免请求发出后热关闭开关导致在途响应的占位符漏给客户端
pub(crate) fn restore_content(content: &mut [Value], scope: crate::redact::Scope) {
    if !scope.any() {
        return;
    }
    if let Some(e) = engine() {
        content.iter_mut().for_each(|b| e.restore_value(b));
    }
}

/// 返回本次请求实际生效的脱敏范围快照（调用方透传给响应还原路径）
pub(crate) fn mask_request(req: &mut MessagesRequest) -> Result<Scope, Unavailable> {
    let scope = Scope::current();
    if !scope.any() {
        return Ok(scope);
    }
    engine()
        .ok_or(Unavailable)?
        .mask_messages_request(req, scope);
    Ok(scope)
}
