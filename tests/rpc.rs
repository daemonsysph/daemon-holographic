//! In-process RPC protocol tests over a temp DB (FTS-only).

use std::path::{Path, PathBuf};

use daemon_holographic::{rpc, Config, EmbedConfig, Memory};
use serde_json::Value;

fn test_memory(tag: &str) -> (Memory, PathBuf) {
    let mut path = std::env::temp_dir();
    path.push(format!("holo-rpc-{tag}-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let memory = Memory::open(Config {
        db_path: path.clone(),
        bank_scan_budget_ms: 50,
        min_trust: 0.0,
        embed: EmbedConfig::Disabled,
    })
    .unwrap();
    (memory, path)
}

fn call(memory: &Memory, path: &Path, line: &str) -> Value {
    serde_json::from_str(&rpc::handle_line(line, memory, path)).unwrap()
}

#[test]
fn ping_reports_facts_and_embed() {
    let (memory, path) = test_memory("ping");
    call(
        &memory,
        &path,
        r#"{"id":1,"op":"add","content":"Alice rides a blue Vespa"}"#,
    );
    let response = call(&memory, &path, r#"{"id":2,"op":"ping"}"#);
    assert_eq!(response["ok"], true);
    assert_eq!(response["result"]["facts"], 1);
    assert_eq!(response["result"]["embed"], "none");
    assert!(response["result"]["db"].as_str().unwrap().ends_with(".db"));
}

#[test]
fn add_then_search_returns_fenced_hit() {
    let (memory, path) = test_memory("search");
    let add = call(
        &memory,
        &path,
        r#"{"id":1,"op":"add","content":"Alice rides a blue Vespa to the beach","entities":["Alice"]}"#,
    );
    let id = add["result"]["id"].as_i64().unwrap();
    assert!(id > 0);

    let search = call(&memory, &path, r#"{"id":2,"op":"search","query":"vespa"}"#);
    let hits = search["result"]["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["id"].as_i64().unwrap(), id);
    assert!(hits[0]["content"]
        .as_str()
        .unwrap()
        .contains("## holographic-memory"));
}

#[test]
fn trust_floor_hides_low_trust_facts() {
    let (memory, path) = test_memory("trust");
    call(
        &memory,
        &path,
        r#"{"id":1,"op":"add","content":"The deploy window is Tuesday","trust":0.5}"#,
    );
    let hidden = call(
        &memory,
        &path,
        r#"{"id":2,"op":"search","query":"deploy","min_trust":0.7}"#,
    );
    assert_eq!(hidden["result"]["hits"].as_array().unwrap().len(), 0);
    let visible = call(
        &memory,
        &path,
        r#"{"id":3,"op":"search","query":"deploy","min_trust":0.0}"#,
    );
    assert_eq!(visible["result"]["hits"].as_array().unwrap().len(), 1);
}

#[test]
fn forget_and_clear_remove_facts() {
    let (memory, path) = test_memory("clear");
    let first = call(
        &memory,
        &path,
        r#"{"id":1,"op":"add","content":"First fact about penguins"}"#,
    );
    call(
        &memory,
        &path,
        r#"{"id":2,"op":"add","content":"Second fact about otters"}"#,
    );
    let id = first["result"]["id"].as_i64().unwrap();
    let forgotten = call(
        &memory,
        &path,
        &format!(r#"{{"id":3,"op":"forget","id":{id}}}"#),
    );
    assert_eq!(forgotten["ok"], true);
    let ping = call(&memory, &path, r#"{"id":4,"op":"ping"}"#);
    assert_eq!(ping["result"]["facts"], 1);

    let cleared = call(&memory, &path, r#"{"id":5,"op":"clear"}"#);
    assert_eq!(cleared["ok"], true);
    let after = call(&memory, &path, r#"{"id":6,"op":"search","query":"fact"}"#);
    assert_eq!(after["result"]["hits"].as_array().unwrap().len(), 0);
}

#[test]
fn invalid_and_unknown_requests_return_errors() {
    let (memory, path) = test_memory("errors");
    let malformed = call(&memory, &path, "{");
    assert_eq!(malformed["ok"], false);
    assert_eq!(malformed["error"], "invalid json");
    assert!(malformed["id"].is_null());

    let unknown = call(&memory, &path, r#"{"id":1,"op":"bogus"}"#);
    assert_eq!(unknown["ok"], false);
    assert!(unknown["error"].as_str().unwrap().contains("unknown op"));

    let empty = call(&memory, &path, r#"{"id":2,"op":"add","content":"  "}"#);
    assert_eq!(empty["ok"], false);
    assert_eq!(empty["error"], "content is empty");
}

#[test]
fn consolidate_returns_all_three_arrays() {
    let (memory, path) = test_memory("consolidate");
    call(
        &memory,
        &path,
        r#"{"id":1,"op":"add","content":"Alpha fact about a river"}"#,
    );
    call(
        &memory,
        &path,
        r#"{"id":2,"op":"add","content":"Beta fact about a mountain"}"#,
    );
    let report = call(
        &memory,
        &path,
        r#"{"id":3,"op":"consolidate","dup_threshold":0.5,"trust_below":2.0}"#,
    );
    assert!(report["result"]["duplicates"].is_array());
    assert!(report["result"]["low_trust"].is_array());
    assert!(report["result"]["zero_recall"].is_array());
}
