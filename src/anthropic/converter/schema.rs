// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! JSON Schema 规范化：$ref 展开、Kiro 严格模式清洗

use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};

/// Kiro 只支持一部分 JSON Schema。先展开可达的本地引用，再规范化。
pub(super) fn normalize_json_schema(mut schema: Value) -> Value {
    let mut defs = Map::new();
    if let Some(root) = schema.as_object_mut() {
        for key in ["$defs", "definitions"] {
            if let Some(Value::Object(values)) = root.remove(key) {
                defs.extend(values);
            }
        }
    }
    let mut resolver = RefResolver {
        defs: &defs,
        costs: HashMap::new(),
        visiting: HashSet::new(),
        remaining: 4096,
    };
    resolver.resolve(&mut schema, 0);
    normalize_json_schema_inner(schema, true)
}

struct RefResolver<'a> {
    defs: &'a Map<String, Value>,
    costs: HashMap<String, (usize, usize)>,
    visiting: HashSet<String>,
    remaining: usize,
}

// Charge before cloning a referenced definition. Count both tree nodes and large
// strings/keys so a shared, large definition cannot amplify memory unchecked.
fn copy_cost(value: &Value, depth: usize, max_depth: &mut usize) -> usize {
    *max_depth = (*max_depth).max(depth);
    1usize
        + match value {
            Value::Object(map) => map
                .iter()
                .map(|(k, v)| k.len() / 256 + copy_cost(v, depth + 1, max_depth))
                .sum::<usize>(),
            Value::Array(array) => array
                .iter()
                .map(|v| copy_cost(v, depth + 1, max_depth))
                .sum::<usize>(),
            Value::String(s) => s.len() / 256,
            _ => 0,
        }
}

impl RefResolver<'_> {
    fn resolve(&mut self, schema: &mut Value, depth: usize) {
        let Some(obj) = schema.as_object_mut() else {
            return;
        };
        // Descend only into schema positions retained by normalization. Map keys
        // are property names, even when the caller names a property "$ref".
        if let Some(Value::Object(properties)) = obj.get_mut("properties") {
            for child in properties.values_mut() {
                self.resolve(child, depth + 2);
            }
        }
        if let Some(items) = obj.get_mut("items") {
            match items {
                Value::Array(array) => {
                    if let Some(child) = array.iter_mut().find(|v| v.is_object()) {
                        self.resolve(child, depth + 2);
                    }
                }
                child => self.resolve(child, depth + 1),
            }
        }
        if let Some(child) = obj.get_mut("additionalProperties") {
            self.resolve(child, depth + 1);
        }

        let Some(reference) = obj.get("$ref").and_then(Value::as_str).map(str::to_owned) else {
            return;
        };
        let target = reference
            .strip_prefix("#/$defs/")
            .or_else(|| reference.strip_prefix("#/definitions/"))
            .and_then(|name| self.defs.get(name).map(|target| (name.to_owned(), target)));
        obj.remove("$ref");
        if let Some((name, target)) = target {
            let (cost, height) = *self.costs.entry(name.clone()).or_insert_with(|| {
                let mut height = 0;
                let cost = copy_cost(target, 0, &mut height);
                (cost, height)
            });
            if cost <= self.remaining
                && depth + height < 128
                && self.visiting.len() < 16
                && self.visiting.insert(name.clone())
            {
                self.remaining -= cost;
                let mut expanded = target.clone();
                self.resolve(&mut expanded, depth);
                self.visiting.remove(&name);
                if let Value::Object(fields) = expanded {
                    for (key, value) in fields {
                        obj.entry(key).or_insert(value);
                    }
                    return;
                }
            }
        }
        // 目标缺失、成本预算耗尽、循环或深度超限时落到这里，约束会被宽松 object 取代，留日志便于排查
        // 外部 URI 可能携带签名等查询参数，只记录本地引用原文
        let logged_reference = if reference.starts_with("#/") {
            reference.as_str()
        } else {
            "<external>"
        };
        tracing::debug!(
            reference = %logged_reference,
            remaining_budget = self.remaining,
            "$ref 无法展开（目标缺失/预算耗尽/循环/过深），降级为宽松 object"
        );
        obj.entry("type").or_insert_with(|| json!("object"));
        obj.entry("additionalProperties")
            .or_insert(Value::Bool(true));
    }
}

fn normalize_json_schema_inner(schema: serde_json::Value, root: bool) -> serde_json::Value {
    let serde_json::Value::Object(mut obj) = schema else {
        return serde_json::json!({
            "type": "object",
            "properties": {},
            "required": [],
            "additionalProperties": true
        });
    };

    // 去掉 null 字段；Kiro 侧对 null 容忍度很低。
    obj.retain(|_, v| !v.is_null());

    // type（必须是字符串；数组类型取第一个非 null 的基础类型）
    let normalized_type = match obj.remove("type") {
        Some(serde_json::Value::String(s)) => normalize_schema_type(&s),
        Some(serde_json::Value::Array(arr)) => arr
            .into_iter()
            .filter_map(|v| v.as_str().and_then(normalize_schema_type))
            .next(),
        _ => None,
    };
    let is_object_schema = root
        || normalized_type.as_deref() == Some("object")
        || (normalized_type.is_none() && obj.contains_key("properties"));

    if is_object_schema {
        obj.insert(
            "type".to_string(),
            serde_json::Value::String("object".to_string()),
        );
    } else if let Some(t) = normalized_type {
        obj.insert("type".to_string(), serde_json::Value::String(t));
    }

    if is_object_schema {
        // properties（object schema 下必须是 object）
        match obj.remove("properties") {
            Some(serde_json::Value::Object(props)) => {
                let mut normalized = serde_json::Map::new();
                for (name, prop_schema) in props {
                    normalized.insert(name, normalize_json_schema_inner(prop_schema, false));
                }
                obj.insert(
                    "properties".to_string(),
                    serde_json::Value::Object(normalized),
                );
            }
            _ => {
                obj.insert(
                    "properties".to_string(),
                    serde_json::Value::Object(serde_json::Map::new()),
                );
            }
        }

        // required（object schema 下必须是 string 数组）
        let required = match obj.remove("required") {
            Some(serde_json::Value::Array(arr)) => serde_json::Value::Array(
                arr.into_iter()
                    .filter_map(|v| v.as_str().map(|s| serde_json::Value::String(s.to_string())))
                    .collect(),
            ),
            _ => serde_json::Value::Array(Vec::new()),
        };
        obj.insert("required".to_string(), required);
    } else {
        obj.remove("properties");
        obj.remove("required");
    }

    // items（如果存在，必须是 schema；数组形式取第一个 schema）
    if let Some(items) = obj.remove("items") {
        let normalized_items = match items {
            serde_json::Value::Array(arr) => arr
                .into_iter()
                .find(|v| v.is_object())
                .map(|v| normalize_json_schema_inner(v, false)),
            serde_json::Value::Object(_) => Some(normalize_json_schema_inner(items, false)),
            _ => None,
        };
        if let Some(items) = normalized_items {
            obj.insert("items".to_string(), items);
        }
    }

    // Kiro 对组合 schema 的兼容性较差。前面已经处理了常见的 type: ["x", "null"]，
    // 其余 anyOf/oneOf/allOf 直接丢弃，避免上游把整个工具列表判为 malformed。
    obj.remove("anyOf");
    obj.remove("oneOf");
    obj.remove("allOf");

    // additionalProperties（允许 bool 或 object，其他按 true 处理）
    match obj.remove("additionalProperties") {
        Some(serde_json::Value::Object(schema)) => {
            obj.insert(
                "additionalProperties".to_string(),
                normalize_json_schema_inner(serde_json::Value::Object(schema), false),
            );
        }
        Some(serde_json::Value::Bool(value)) => {
            obj.insert(
                "additionalProperties".to_string(),
                serde_json::Value::Bool(value),
            );
        }
        Some(_) => {
            obj.insert(
                "additionalProperties".to_string(),
                serde_json::Value::Bool(true),
            );
        }
        None => {}
    }

    if let Some(description) = obj.remove("description")
        && let Some(description) = description.as_str()
    {
        let description = match description.char_indices().nth(2000) {
            Some((idx, _)) => description[..idx].to_string(),
            None => description.to_string(),
        };
        obj.insert(
            "description".to_string(),
            serde_json::Value::String(description),
        );
    }

    if let Some(enum_value) = obj.remove("enum")
        && let serde_json::Value::Array(values) = enum_value
    {
        let values: Vec<_> = values
            .into_iter()
            .filter(|v| v.is_string() || v.is_number() || v.is_boolean())
            .collect();
        if !values.is_empty() {
            obj.insert("enum".to_string(), serde_json::Value::Array(values));
        }
    }

    obj.retain(|key, _| {
        matches!(
            key.as_str(),
            "type"
                | "properties"
                | "required"
                | "items"
                | "additionalProperties"
                | "description"
                | "enum"
        )
    });

    serde_json::Value::Object(obj)
}

fn normalize_schema_type(raw: &str) -> Option<String> {
    match raw.trim() {
        "object" | "array" | "string" | "number" | "integer" | "boolean" => {
            Some(raw.trim().to_string())
        }
        _ => None,
    }
}
