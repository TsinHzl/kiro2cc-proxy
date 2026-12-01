//! Responses 请求转换：工具声明、namespace 展平与命名规则（自 tests.rs 拆分，纯代码搬移）。

use super::*;

#[test]
fn flat_function_tool_and_custom_tool_are_converted() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "input": "hi",
        "tools": [
            {
                "type": "function",
                "name": "read_file",
                "description": "读文件",
                "parameters": {"type": "object", "properties": {"path": {"type": "string"}}},
                "strict": true,
            },
            {"type": "custom", "name": "shell", "description": "跑命令"},
            {"type": "web_search"},
        ],
    }));
    assert_eq!(
        r.anthropic_body["tools"],
        json!([
            {
                "name": "read_file",
                "description": "读文件",
                "input_schema": {"type": "object", "properties": {"path": {"type": "string"}}},
            },
            {
                "name": "shell",
                // custom 工具的描述末尾追加适配说明，原文保持在前
                "description": format!("跑命令{FREEFORM_ADAPTATION_NOTE}"),
                "input_schema": custom_tool_schema(),
            },
        ])
    );
}

#[test]
fn additional_tools_item_expands_namespaces_into_flat_tools() {
    // Codex CLI 0.148 的真实形态：顶层 tools 为 null，工具挂在 developer item 上，
    // 且按 namespace 分组
    let r = convert_ok(json!({
        "model": "gpt-5.6-terra",
        "input": [
            {"type": "message", "role": "user", "content": "读一下 demo.txt"},
            {
                "type": "additional_tools",
                "role": "developer",
                "tools": [
                    {
                        "type": "namespace",
                        "name": "functions",
                        "description": "",
                        "tools": [
                            {"type": "custom", "name": "exec", "description": "跑 JS",
                             "format": {"type": "grammar", "syntax": "lark", "definition": "x"}},
                            {"type": "function", "name": "wait", "description": "等",
                             "parameters": {"type": "object", "properties": {}}, "strict": true},
                        ],
                    },
                    {
                        "type": "namespace",
                        "name": "collaboration",
                        "tools": [
                            {"type": "function", "name": "list_agents", "description": "列出",
                             "parameters": {"type": "object", "properties": {}}},
                        ],
                    },
                ],
            },
        ],
        "tools": null,
    }));

    let names: Vec<&str> = r.anthropic_body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    // functions 命名空间的子工具保持裸名；其余 namespace 的子工具展开成 `ns__叶子名`，
    // 并登记映射供响应侧还原 namespace 字段
    assert_eq!(names, vec!["exec", "wait", "collaboration__list_agents"]);
    assert_eq!(
        r.namespaced_tools,
        [(
            "collaboration__list_agents".to_string(),
            ("collaboration".to_string(), "list_agents".to_string())
        )]
        .into_iter()
        .collect()
    );
    assert_eq!(
        r.anthropic_body["tools"][0]["input_schema"],
        custom_tool_schema()
    );
    // exec 是 custom，响应侧要还原成 custom_tool_call
    assert_eq!(r.custom_tools, ["exec".to_string()].into_iter().collect());
    // additional_tools item 本身不产生任何消息
    assert_eq!(r.anthropic_body["messages"].as_array().unwrap().len(), 1);
}

#[test]
fn mcp_namespace_tools_are_flattened_and_recorded() {
    // Codex 0.163：顶层 tools 里每个 MCP server 是一个 namespace 容器，叶子名是裸名
    let r = convert_ok(json!({
        "model": "gpt-5.6-terra",
        "input": "hi",
        "tools": [
            {"type": "function", "name": "list_mcp_resources",
             "parameters": {"type": "object", "properties": {}}},
            {"type": "namespace", "name": "mcp__dbhub", "tools": [
                {"type": "function", "name": "execute_sql", "description": "跑 SQL",
                 "parameters": {"type": "object", "properties": {"sql": {"type": "string"}}}},
                {"type": "function", "name": "search_objects",
                 "parameters": {"type": "object", "properties": {}}},
            ]},
            {"type": "namespace", "name": "mcp__yunxiao", "tools": [
                {"type": "function", "name": "execute_sql",
                 "parameters": {"type": "object", "properties": {}}},
            ]},
        ],
    }));
    let names: Vec<&str> = r.anthropic_body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    // 不同 server 的同名叶子工具靠前缀区分，不会被去重吞掉
    assert_eq!(
        names,
        vec![
            "list_mcp_resources",
            "mcp__dbhub__execute_sql",
            "mcp__dbhub__search_objects",
            "mcp__yunxiao__execute_sql",
        ]
    );
    assert_eq!(
        r.namespaced_tools["mcp__yunxiao__execute_sql"],
        ("mcp__yunxiao".to_string(), "execute_sql".to_string())
    );
    // 顶层裸函数不在映射里
    assert!(!r.namespaced_tools.contains_key("list_mcp_resources"));
    // 描述与 schema 原样保留
    assert_eq!(r.anthropic_body["tools"][1]["description"], "跑 SQL");
}

#[test]
fn flatten_tool_name_is_valid_deterministic_and_collision_free() {
    // 正常情况只是拼接
    assert_eq!(flatten_tool_name("mcp__a", "b"), "mcp__a__b");

    // 超长：截断到 64 字符并带哈希后缀；同输入同输出，不同输入不同输出
    let long_leaf = "x".repeat(80);
    let a = flatten_tool_name("mcp__codex_apps__github", &long_leaf);
    let b = flatten_tool_name("mcp__codex_apps__github", &format!("{long_leaf}y"));
    assert_eq!(a.len(), 64);
    assert_eq!(a, flatten_tool_name("mcp__codex_apps__github", &long_leaf));
    assert_ne!(a, b);

    // 非法字符被替换，且不会因替换后相同而撞名
    let dot = flatten_tool_name("mcp__a", "get.file");
    let slash = flatten_tool_name("mcp__a", "get/file");
    assert!(
        dot.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    );
    assert_ne!(dot, slash);

    // 非 ASCII 不会让按字节截断 panic
    let cjk = flatten_tool_name("mcp__a", &"查".repeat(40));
    assert!(cjk.len() <= 64);
    assert!(cjk.is_ascii());
}

#[test]
fn history_function_call_with_namespace_uses_the_same_flat_name_as_declaration() {
    let r = convert_ok(json!({
        "model": "gpt-5.6-terra",
        "input": [
            {"type": "message", "role": "user", "content": "查一下"},
            {"type": "function_call", "call_id": "call_1", "name": "execute_sql",
             "namespace": "mcp__dbhub", "arguments": "{\"sql\":\"select 1\"}"},
            {"type": "function_call_output", "call_id": "call_1", "output": "ok"},
            {"type": "function_call", "call_id": "call_2", "name": "wait",
             "namespace": "functions", "arguments": "{}"},
            {"type": "function_call_output", "call_id": "call_2", "output": "done"},
        ],
        "tools": [{"type": "namespace", "name": "mcp__dbhub", "tools": [
            {"type": "function", "name": "execute_sql",
             "parameters": {"type": "object", "properties": {}}},
        ]}],
    }));
    let declared = r.anthropic_body["tools"][0]["name"].as_str().unwrap();
    let used: Vec<&str> = r.anthropic_body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["content"].as_array())
        .flatten()
        .filter(|b| b["type"] == "tool_use")
        .map(|b| b["name"].as_str().unwrap())
        .collect();
    // 回放的调用与声明同名，默认命名空间的调用保持裸名
    assert_eq!(declared, "mcp__dbhub__execute_sql");
    assert_eq!(used, vec!["mcp__dbhub__execute_sql", "wait"]);
}

#[test]
fn non_function_tool_inside_named_namespace_is_skipped() {
    let r = convert_ok(json!({
        "model": "gpt-5.6-terra",
        "input": "hi",
        "tools": [{"type": "namespace", "name": "mcp__x", "tools": [
            {"type": "custom", "name": "freeform", "description": "d"},
        ]}],
    }));
    assert!(r.anthropic_body.get("tools").is_none());
    assert!(r.namespaced_tools.is_empty());
}

#[test]
fn top_level_tool_wins_over_same_name_in_additional_tools() {
    let r = convert_ok(json!({
        "model": "gpt-5.6-terra",
        "input": [
            {"type": "message", "role": "user", "content": "go"},
            {
                "type": "additional_tools",
                "tools": [{"type": "custom", "name": "exec", "description": "来自 item"}],
            },
        ],
        "tools": [{
            "type": "function",
            "name": "exec",
            "description": "来自顶层",
            "parameters": {"type": "object", "properties": {}},
        }],
    }));
    let tools = r.anthropic_body["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["description"], "来自顶层");
    // 胜出的是 function 形态，不该被登记为 custom
    assert!(r.custom_tools.is_empty());
}

#[test]
fn namespace_beyond_depth_limit_is_skipped() {
    // 逐层包裹出超过 MAX_NAMESPACE_DEPTH 的嵌套。每层都必须是默认命名空间，
    // 否则会被白名单在最外层直接跳过，深度守卫根本走不到
    let mut tool = json!({
        "type": "function",
        "name": "deep",
        "parameters": {"type": "object", "properties": {}},
    });
    for _ in 0..=MAX_NAMESPACE_DEPTH {
        tool = json!({"type": "namespace", "name": DEFAULT_TOOL_NAMESPACE, "tools": [tool]});
    }
    let r = convert_ok(json!({
        "model": "gpt-5.6-terra",
        "input": "hi",
        "tools": [tool],
    }));
    assert!(r.anthropic_body.get("tools").is_none());
}

#[test]
fn unsupported_tools_only_yields_no_tools_field() {
    let r = convert_ok(json!({
        "model": "gpt-5-codex",
        "input": "hi",
        "tools": [{"type": "web_search"}],
    }));
    assert!(r.anthropic_body.get("tools").is_none());
}
