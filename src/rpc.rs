//! In-process request dispatcher. Unlike [`crate::mcp`], this is not a
//! JSON-RPC server: each call is one request object in, one response object
//! out. The FFI worker in [`crate::ffi`] feeds it strings; the tests call it
//! directly.

use std::path::Path;

use serde_json::{json, Value};

use crate::{AddOptions, Hit, Memory, SearchOptions};

/// Dispatch one JSON request line.
///
/// Response shape: `{"id":<echo>,"ok":true,"result":<value>}` or
/// `{"id":<echo>,"ok":false,"error":"<message>"}`.
pub fn handle_line(line: &str, memory: &Memory, db_path: &Path) -> String {
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => {
            return json!({ "id": null, "ok": false, "error": "invalid json" }).to_string();
        }
    };
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let op = req.get("op").and_then(Value::as_str).unwrap_or("");
    match dispatch(op, &req, memory, db_path) {
        Ok(value) => json!({ "id": id, "ok": true, "result": value }).to_string(),
        Err(message) => error(&id, &message),
    }
}

fn dispatch(op: &str, req: &Value, memory: &Memory, db_path: &Path) -> Result<Value, String> {
    match op {
        "ping" => {
            let stats = memory.stats().map_err(|e| e.to_string())?;
            Ok(json!({
                "version": env!("CARGO_PKG_VERSION"),
                "db": db_path.display().to_string(),
                "embed": stats.embed_model,
                "facts": stats.facts,
            }))
        }
        "add" => {
            let content = req.get("content").and_then(Value::as_str).unwrap_or("");
            if content.trim().is_empty() {
                return Err("content is empty".into());
            }
            let entities = req
                .get("entities")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default();
            let category = req
                .get("category")
                .and_then(Value::as_str)
                .map(String::from);
            let trust = req
                .get("trust")
                .and_then(Value::as_f64)
                .map(|t| t.clamp(0.0, 1.0) as f32);
            let id = memory
                .add(
                    content,
                    AddOptions {
                        entities,
                        category,
                        trust,
                    },
                )
                .map_err(|e| e.to_string())?;
            Ok(json!({ "id": id }))
        }
        "search" => {
            let query = req.get("query").and_then(Value::as_str).unwrap_or("");
            let limit = req.get("limit").and_then(Value::as_u64).map(|l| l as usize);
            let min_trust = req
                .get("min_trust")
                .and_then(Value::as_f64)
                .map(|t| t.clamp(0.0, 1.0) as f32);
            let category = req
                .get("category")
                .and_then(Value::as_str)
                .map(String::from);
            let hits = memory
                .search(
                    query,
                    SearchOptions {
                        limit: limit.unwrap_or(5),
                        min_trust,
                        category,
                    },
                )
                .map_err(|e| e.to_string())?;
            Ok(json!({ "hits": hits_json(&hits) }))
        }
        "probe" => {
            let entity = req.get("entity").and_then(Value::as_str).unwrap_or("");
            let limit = req.get("limit").and_then(Value::as_u64).map(|l| l as usize);
            let hits = memory
                .probe(
                    entity,
                    SearchOptions {
                        limit: limit.unwrap_or(5),
                        ..Default::default()
                    },
                )
                .map_err(|e| e.to_string())?;
            Ok(json!({ "hits": hits_json(&hits) }))
        }
        "forget" => {
            let id = req
                .get("id")
                .and_then(Value::as_i64)
                .ok_or_else(|| "missing id".to_string())?;
            memory.forget(id).map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true }))
        }
        "clear" => {
            memory.clear().map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true }))
        }
        "trust" => {
            let id = req
                .get("id")
                .and_then(Value::as_i64)
                .ok_or_else(|| "missing id".to_string())?;
            let delta = req
                .get("delta")
                .and_then(Value::as_f64)
                .ok_or_else(|| "missing delta".to_string())?;
            memory
                .update_trust(id, delta as f32)
                .map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true }))
        }
        "stats" => serde_json::to_value(memory.stats().map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string()),
        "contradict" => {
            let entity = req.get("entity").and_then(Value::as_str).unwrap_or("");
            let budget = req.get("budget_ms").and_then(Value::as_u64);
            let result = memory
                .contradict(entity, budget.unwrap_or(50))
                .map_err(|e| e.to_string())?;
            serde_json::to_value(result).map_err(|e| e.to_string())
        }
        "consolidate" => {
            let dup = req
                .get("dup_threshold")
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .unwrap_or(0.85);
            let trust_below = req
                .get("trust_below")
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .unwrap_or(0.3);
            let report = memory
                .consolidate_report(dup, trust_below)
                .map_err(|e| e.to_string())?;
            Ok(json!({
                "duplicates": report
                    .duplicates
                    .iter()
                    .map(|d| json!({ "a": d.a, "b": d.b, "similarity": d.similarity }))
                    .collect::<Vec<_>>(),
                "low_trust": report
                    .low_trust
                    .iter()
                    .map(|(id, trust, content)| json!([id, trust, content]))
                    .collect::<Vec<_>>(),
                "zero_recall": report
                    .zero_recall
                    .iter()
                    .map(|(id, content)| json!([id, content]))
                    .collect::<Vec<_>>(),
            }))
        }
        "backup" => {
            let path = req
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing path".to_string())?;
            if let Some(parent) = Path::new(path).parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
            }
            memory.backup(Path::new(path)).map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true }))
        }
        "shutdown" => Ok(json!({ "ok": true })),
        other => Err(format!("unknown op: {other}")),
    }
}

fn error(id: &Value, message: &str) -> String {
    json!({ "id": id, "ok": false, "error": message }).to_string()
}

fn hits_json(hits: &[Hit]) -> Vec<Value> {
    hits.iter()
        .map(|h| {
            json!({
                "id": h.id,
                "score": h.score,
                "trust": h.trust,
                "content": h.content.as_str(),
            })
        })
        .collect()
}
