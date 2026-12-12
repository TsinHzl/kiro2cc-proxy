//! converter 测试（自 tests.rs 拆分，纯代码搬移）
#![cfg(test)]

use super::super::schema::normalize_json_schema;

#[test]
fn test_normalize_json_schema_repairs_nested_invalid_values() {
    let schema = serde_json::json!({
        "type": ["object", "null"],
        "properties": {
            "path": {
                "type": ["string", "null"],
                "required": null,
                "properties": null,
                "format": "uri"
            },
            "opts": {
                "type": "object",
                "properties": {
                    "limit": {
                        "type": "integer",
                        "additionalProperties": null,
                        "default": 10
                    }
                },
                "required": [123, "limit"],
                "anyOf": [{"type": "object"}]
            },
            "mode": {
                "type": "string",
                "enum": ["fast", null, "safe", {"bad": true}]
            }
        },
        "required": null,
        "items": null,
        "additionalProperties": "sometimes",
        "$schema": "https://json-schema.org/draft/2020-12/schema"
    });

    let normalized = normalize_json_schema(schema);

    assert_eq!(normalized["type"], "object");
    assert_eq!(normalized["required"], serde_json::json!([]));
    assert_eq!(normalized["additionalProperties"], true);
    assert_eq!(normalized["properties"]["path"]["type"], "string");
    assert!(normalized["properties"]["path"].get("properties").is_none());
    assert!(normalized["properties"]["path"].get("required").is_none());
    assert!(normalized["properties"]["path"].get("format").is_none());
    assert_eq!(
        normalized["properties"]["opts"]["required"],
        serde_json::json!(["limit"])
    );
    assert!(normalized["properties"]["opts"].get("anyOf").is_none());
    assert!(
        normalized["properties"]["opts"]["properties"]["limit"]
            .get("additionalProperties")
            .is_none()
    );
    assert!(
        normalized["properties"]["opts"]["properties"]["limit"]
            .get("default")
            .is_none()
    );
    assert_eq!(
        normalized["properties"]["mode"]["enum"],
        serde_json::json!(["fast", "safe"])
    );
    assert!(normalized.get("$schema").is_none());
}

#[test]
fn test_normalize_resolves_ref_from_defs() {
    // MCP/pydantic 风格：属性用 $ref 指向 $defs 中的子 schema。
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "filter": { "$ref": "#/$defs/Filter" }
        },
        "required": ["filter"],
        "$defs": {
            "Filter": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "limit": { "type": "integer" }
                },
                "required": ["name"]
            }
        }
    });

    let normalized = normalize_json_schema(schema);

    // $ref 应被展开为实际子 schema，而非退化为空对象
    let filter = &normalized["properties"]["filter"];
    assert_eq!(filter["type"], "object");
    assert_eq!(filter["properties"]["name"]["type"], "string");
    assert_eq!(filter["properties"]["limit"]["type"], "integer");
    assert_eq!(filter["required"], serde_json::json!(["name"]));
    // $defs 与 $ref 不应残留（Kiro 不认）
    assert!(normalized.get("$defs").is_none());
    assert!(filter.get("$ref").is_none());
}

#[test]
fn test_normalize_ref_cycle_does_not_panic() {
    // 自引用循环：展开应在深度上限处兜底，不栈溢出。
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "node": { "$ref": "#/$defs/Node" }
        },
        "$defs": {
            "Node": {
                "type": "object",
                "properties": {
                    "child": { "$ref": "#/$defs/Node" }
                }
            }
        }
    });

    let normalized = normalize_json_schema(schema);
    assert_eq!(normalized["properties"]["node"]["type"], "object");
    assert!(normalized.get("$defs").is_none());
}

#[test]
fn test_normalize_unresolvable_ref_degrades_to_object() {
    // OpenAPI 风格 / 外部 / 不存在的 $ref：无法展开，应降级为宽松 object，
    // 不留下悬空 $ref。
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "a": { "$ref": "#/components/schemas/Foo" },
            "b": { "$ref": "#/$defs/Missing" }
        }
    });

    let normalized = normalize_json_schema(schema);
    assert_eq!(normalized["properties"]["a"]["type"], "object");
    assert_eq!(normalized["properties"]["b"]["type"], "object");
    assert!(normalized["properties"]["a"].get("$ref").is_none());
    assert!(normalized["properties"]["b"].get("$ref").is_none());
}

#[test]
fn preserves_large_inline_enum_and_required_ref_named_parameter() {
    use serde_json::json;
    let values: Vec<_> = (0..4100).map(|i| format!("value-{i}")).collect();
    let schema =
        json!({"properties": {"$ref": {"type": "string", "enum": values}}, "required": ["$ref"]});
    let normalized = normalize_json_schema(schema);
    assert_eq!(normalized["required"], json!(["$ref"]));
    assert_eq!(
        normalized["properties"]["$ref"],
        json!({"type": "string", "enum": values})
    );
}

#[test]
fn branching_refs_are_bounded_without_truncating_inline_siblings() {
    use serde_json::json;
    let mut defs = serde_json::Map::new();
    defs.insert("0".into(), json!({"type":"string"}));
    for i in 1..=15 {
        let child = json!({"$ref": format!("#/$defs/{}", i - 1)});
        defs.insert(
            i.to_string(),
            json!({"properties": {"a":child, "b":child, "c":child}}),
        );
    }
    let out = normalize_json_schema(json!({"$defs": defs, "properties": {
        "a":{"$ref":"#/$defs/15"}, "z":{"type":"integer"}
    }}));
    assert_eq!(out["properties"]["z"], json!({"type":"integer"}));
    let tree = out["properties"]["a"].to_string();
    assert!(tree.contains("\"type\":\"string\""));
    assert!(tree.contains("\"additionalProperties\":true"));
    assert!(tree.len() < 1_000_000);
}

#[test]
fn nested_array_refs_cannot_exceed_json_recursion_limit() {
    use serde_json::json;
    let mut defs = serde_json::Map::new();
    let mut leaf = json!({"type": "integer"});
    for i in 0..5 {
        for _ in 0..40 {
            leaf = json!({"type": "array", "items": leaf});
        }
        defs.insert(i.to_string(), leaf);
        leaf = json!({"$ref": format!("#/$defs/{i}")});
    }
    let schema = normalize_json_schema(json!({"properties":{"value":leaf}, "$defs":defs}));
    let mut node = &schema["properties"]["value"];
    while let Some(items) = node.get("items") {
        node = items;
    }
    assert_eq!(node["additionalProperties"], true);
    serde_json::from_str::<serde_json::Value>(&schema.to_string()).unwrap();
}
