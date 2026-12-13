//! MCP protocol tests over a temp DB (HRR-only).

use daemon_holographic::{Config, EmbedConfig, Memory};
use serde_json::Value;

fn test_memory(tag: &str) -> Memory {
    let mut p = std::env::temp_dir();
    p.push(format!("holo-test-{tag}-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&p);
    Memory::open(Config {
        db_path: p,
        bank_scan_budget_ms: 50,
        min_trust: 0.0,
        embed: EmbedConfig::Disabled,
    })
    .unwrap()
}

#[test]
fn initialize_returns_protocol_version() {
    let mem = test_memory("mcp-init");
    let resp = daemon_holographic::mcp::handle_line(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        &mem,
    )
    .unwrap();
    let v: Value = serde_json::from_str(&resp).unwrap();
    assert_eq!(v["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(v["result"]["serverInfo"]["name"], "daemon-holographic");
    assert!(v["result"]["capabilities"]["tools"].is_object());
}

#[test]
fn tools_list_has_five_tools() {
    let mem = test_memory("mcp-list");
    let resp = daemon_holographic::mcp::handle_line(
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
        &mem,
    )
    .unwrap();
    let v: Value = serde_json::from_str(&resp).unwrap();
    let tools = v["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 5);
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        vec![
            "memory_add",
            "memory_search",
            "memory_probe",
            "memory_forget",
            "memory_contradict"
        ]
    );
}

#[test]
fn call_add_then_search_returns_fenced_hit() {
    let mem = test_memory("mcp-call");
    let add = daemon_holographic::mcp::handle_line(
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"memory_add","arguments":{"content":"Alice rides a blue Vespa to the beach","entities":["Alice"]}}}"#,
            &mem,
        )
        .unwrap();
    let add_v: Value = serde_json::from_str(&add).unwrap();
    let text = add_v["result"]["content"][0]["text"].as_str().unwrap();
    let id = serde_json::from_str::<Value>(text).unwrap()["id"]
        .as_i64()
        .unwrap();
    assert!(id > 0);

    let search = daemon_holographic::mcp::handle_line(
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"memory_search","arguments":{"query":"vespa"}}}"#,
            &mem,
        )
        .unwrap();
    let search_v: Value = serde_json::from_str(&search).unwrap();
    let hits_text = search_v["result"]["content"][0]["text"].as_str().unwrap();
    let hits: Vec<Value> = serde_json::from_str(hits_text).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["id"].as_i64().unwrap(), id);
    assert!(hits[0]["content"]
        .as_str()
        .unwrap()
        .contains("## holographic-memory"));
}

#[test]
fn unknown_method_returns_error_code() {
    let mem = test_memory("mcp-err");
    let resp = daemon_holographic::mcp::handle_line(
        r#"{"jsonrpc":"2.0","id":5,"method":"bogus/method","params":{}}"#,
        &mem,
    )
    .unwrap();
    let v: Value = serde_json::from_str(&resp).unwrap();
    assert_eq!(v["error"]["code"], -32601);
}
