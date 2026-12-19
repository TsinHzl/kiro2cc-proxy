// Copyright (c) 2026 Harllan He. Licensed under MIT.
//! 各协议翻译共用的小工具：JSON Schema 清洗、工具调用 ID 互转、data URI。

use serde_json::{Map, Value, json};

/// 上游不接受的 JSON Schema 校验关键字
const UNSUPPORTED_SCHEMA_KEYS: [&str; 14] = [
    "uniqueItems",
    "minItems",
    "maxItems",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "multipleOf",
    "pattern",
    "minLength",
    "maxLength",
    "format",
    "minProperties",
    "maxProperties",
];

/// 值为「名称 → 子 schema」映射的关键字
const SCHEMA_MAP_KEYS: [&str; 5] = [
    "properties",
    "patternProperties",
    "dependentSchemas",
    "$defs",
    "definitions",
];
/// 值为子 schema 数组的关键字
const SCHEMA_LIST_KEYS: [&str; 4] = ["allOf", "anyOf", "oneOf", "prefixItems"];
/// 值为单个子 schema 的关键字
const SCHEMA_SINGLE_KEYS: [&str; 8] = [
    "additionalProperties",
    "not",
    "if",
    "then",
    "else",
    "propertyNames",
    "contains",
    "items",
];

/// 递归清洗工具参数 schema：删除上游不支持的关键字、`type: null`，并给缺 `items` 的数组补空 schema
fn clean_schema(schema: &mut Map<String, Value>) {
    for key in UNSUPPORTED_SCHEMA_KEYS {
        schema.remove(key);
    }
    if schema.get("type").is_some_and(Value::is_null) {
        schema.remove("type");
    }
    if schema.get("type").and_then(Value::as_str) == Some("array") && !schema.contains_key("items")
    {
        schema.insert("items".into(), json!({}));
    }
    for key in SCHEMA_MAP_KEYS {
        if let Some(Value::Object(entries)) = schema.get_mut(key) {
            for sub in entries.values_mut().filter_map(Value::as_object_mut) {
                clean_schema(sub);
            }
        }
    }
    for key in SCHEMA_LIST_KEYS {
        if let Some(Value::Array(entries)) = schema.get_mut(key) {
            for sub in entries.iter_mut().filter_map(Value::as_object_mut) {
                clean_schema(sub);
            }
        }
    }
    for key in SCHEMA_SINGLE_KEYS {
        match schema.get_mut(key) {
            Some(Value::Object(sub)) => clean_schema(sub),
            Some(Value::Array(subs)) => subs
                .iter_mut()
                .filter_map(Value::as_object_mut)
                .for_each(clean_schema),
            _ => {}
        }
    }
}

/// function 工具的 `parameters`：清洗后保证根节点是 object
pub fn function_parameters(schema: Option<&Value>) -> Value {
    let mut params = match schema {
        Some(Value::Object(map)) => map.clone(),
        _ => Map::new(),
    };
    clean_schema(&mut params);
    params.entry("type").or_insert_with(|| json!("object"));
    if params["type"] == "object" {
        params.entry("properties").or_insert_with(|| json!({}));
    }
    Value::Object(params)
}

/// Anthropic `tool_use.id` → Responses `call_id`
pub fn to_call_id(anthropic_id: &str) -> String {
    if anthropic_id.starts_with("fc_") {
        anthropic_id.to_string()
    } else {
        format!("fc_{anthropic_id}")
    }
}

/// Responses `call_id` → Anthropic `tool_use.id`
pub fn from_call_id(call_id: &str) -> String {
    match call_id.strip_prefix("fc_") {
        Some(rest) if rest.starts_with("toolu_") || rest.starts_with("call_") => rest.to_string(),
        _ => call_id.to_string(),
    }
}

/// 把 base64 图片拼成 data URI
pub fn data_uri(media_type: &str, data: &str) -> String {
    format!("data:{media_type};base64,{data}")
}

/// 去掉 system 开头的 Claude Code 计费头行（每次请求都会变，会让上游前缀缓存全部失效）
pub fn strip_billing_header(text: &str) -> &str {
    let mut rest = text;
    while let Some((line, tail)) = rest.split_once('\n') {
        if !line.trim_start().starts_with("x-anthropic-billing-header:") {
            break;
        }
        rest = tail;
    }
    if rest.trim_start().starts_with("x-anthropic-billing-header:") && !rest.contains('\n') {
        ""
    } else {
        rest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_cleaning_is_recursive_and_keeps_object_root() {
        let schema = json!({
            "type": "object",
            "properties": {
                "name": {"type": "string", "minLength": 1, "format": "uri"},
                "tags": {"type": "array"},
                "nested": {"anyOf": [{"type": "integer", "minimum": 0}, {"type": null}]}
            }
        });
        let cleaned = function_parameters(Some(&schema));
        assert_eq!(cleaned["properties"]["name"], json!({"type": "string"}));
        assert_eq!(cleaned["properties"]["tags"]["items"], json!({}));
        assert_eq!(
            cleaned["properties"]["nested"]["anyOf"],
            json!([{"type": "integer"}, {}])
        );
        assert_eq!(
            function_parameters(None),
            json!({"type": "object", "properties": {}})
        );
    }

    #[test]
    fn call_ids_round_trip_for_anthropic_ids_only() {
        assert_eq!(to_call_id("toolu_1"), "fc_toolu_1");
        assert_eq!(from_call_id("fc_toolu_1"), "toolu_1");
        assert_eq!(from_call_id("call_abc"), "call_abc");
        assert_eq!(from_call_id(&to_call_id("fc_x")), "fc_x");
    }

    #[test]
    fn billing_header_lines_are_stripped_from_the_top_only() {
        let text = "x-anthropic-billing-header: cc_version=1; cch=ab;\nYou are Claude Code";
        assert_eq!(strip_billing_header(text), "You are Claude Code");
        assert_eq!(strip_billing_header("x-anthropic-billing-header: a=b"), "");
        let quoted = "Intro\nx-anthropic-billing-header: keep";
        assert_eq!(strip_billing_header(quoted), quoted);
    }
}
