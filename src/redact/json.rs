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

fn walk(v: &mut Value, f: &Transform) {
    match v {
        Value::String(s) => {
            let replaced = match f(s) {
                Cow::Owned(new) => Some(new),
                Cow::Borrowed(_) => None,
            };
            if let Some(new) = replaced {
                *s = new;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|x| walk(x, f)),
        Value::Object(map) => {
            if is_base64_source(map) {
                return;
            }
            for (k, x) in map.iter_mut() {
                if !SKIP_KEYS.contains(&k.as_str()) {
                    walk(x, f);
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
        walk(v, &|s| self.mask_text(s, scope));
    }

    pub fn restore_value(&self, v: &mut Value) {
        walk(v, &|s| self.restore_text(s));
    }

    /// 脱敏范围：system 文本与 messages 内容（含 tool_use.input、tool_result）。
    /// 不处理 tools 定义、metadata 与图片 base64。
    pub(super) fn mask_messages_request(&self, req: &mut MessagesRequest, scope: Scope) {
        for sys in req.system.iter_mut().flatten() {
            let replaced = match self.mask_text(&sys.text, scope) {
                Cow::Owned(new) => Some(new),
                Cow::Borrowed(_) => None,
            };
            if let Some(new) = replaced {
                sys.text = new;
            }
        }
        for msg in &mut req.messages {
            self.mask_value(&mut msg.content, scope);
        }
    }
}

/// 非流式响应：还原 content 块里的占位符（text / thinking / tool_use.input 等）
pub(crate) fn restore_content(content: &mut [Value]) {
    if !Scope::current().any() {
        return;
    }
    if let Some(e) = engine() {
        content.iter_mut().for_each(|b| e.restore_value(b));
    }
}

pub(crate) fn mask_request(req: &mut MessagesRequest) -> Result<(), Unavailable> {
    let scope = Scope::current();
    if !scope.any() {
        return Ok(());
    }
    engine()
        .ok_or(Unavailable)?
        .mask_messages_request(req, scope);
    Ok(())
}
