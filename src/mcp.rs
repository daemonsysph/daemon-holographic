//! Hand-rolled MCP stdio server: JSON-RPC 2.0 over `&Memory`, no runtime.
//! Pure function over the memory handle — testable without spawning a process.

use serde_json::{json, Value};

use crate::{AddOptions, Memory, SearchOptions};

pub fn handle_line(line: &str, memory: &Memory) -> Option<String> {
    let req: Value = serde_json::from_str(line).ok()?;
    let method = req
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let id = req.get("id").cloned();
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    let result = match method.as_str() {
        "initialize" => json!({
            "protocolVersion": "2024-11-05",
            "capabilities": { "tools": {} },
            "serverInfo": {
                "name": "daemon-holographic",
                "version": env!("CARGO_PKG_VERSION")
            }
        }),
        "notifications/initialized" | "notifications/cancelled" | "notifications/message" => {
            return None;
        }
        "tools/list" => tools_manifest(),
        "tools/call" => dispatch(&params, memory),
        _ => {
            return Some(
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": format!("method not found: {method}") }
                })
                .to_string(),
            );
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string())
}

fn tools_manifest() -> Value {
    json!({ "tools": [
        {
            "name": "memory_add",
            "description": "Store a fact. Returns its id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "content": { "type": "string", "description": "Fact text." },
                    "entities": { "type": "array", "items": { "type": "string" }, "description": "Entity names the fact is about." },
                    "category": { "type": "string" },
                    "trust": { "type": "number", "description": "Trust in [0, 1]; default 1.0." }
                },
                "required": ["content"]
            }
        },
        {
            "name": "memory_search",
            "description": "Hybrid search (FTS5 BM25 + embed cosine, RRF-fused). Returns fenced hits.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "limit": { "type": "integer" },
                    "min_trust": { "type": "number" },
                    "category": { "type": "string" }
                },
                "required": ["query"]
            }
        },
        {
            "name": "memory_probe",
            "description": "Facts about an entity, ranked by embed cosine similarity; FTS fallback when no embedder.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "entity": { "type": "string" },
                    "limit": { "type": "integer" }
                },
                "required": ["entity"]
            }
        },
        {
            "name": "memory_forget",
            "description": "Delete a fact by id.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "integer" } },
                "required": ["id"]
            }
        },
        {
            "name": "memory_contradict",
            "description": "Pairwise embed-cosine similarity among facts sharing an entity; flags contradiction candidates (highest similarity first). Read-only.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "entity": { "type": "string" },
                    "budget_ms": { "type": "integer", "description": "Wall-clock budget; default 50." }
                },
                "required": ["entity"]
            }
        }
    ] })
}

fn dispatch(params: &Value, memory: &Memory) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let result = match name {
        "memory_add" => {
            let content = args.get("content").and_then(Value::as_str).unwrap_or("");
            let entities = args
                .get("entities")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default();
            let category = args
                .get("category")
                .and_then(Value::as_str)
                .map(String::from);
            let trust = args.get("trust").and_then(Value::as_f64).map(|t| t as f32);
            memory
                .add(
                    content,
                    AddOptions {
                        entities,
                        category,
                        trust,
                    },
                )
                .map(|id| json!({ "id": id }).to_string())
                .map_err(|e| e.to_string())
        }
        "memory_search" => {
            let query = args.get("query").and_then(Value::as_str).unwrap_or("");
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .map(|l| l as usize);
            let min_trust = args
                .get("min_trust")
                .and_then(Value::as_f64)
                .map(|t| t as f32);
            let category = args
                .get("category")
                .and_then(Value::as_str)
                .map(String::from);
            memory
                .search(
                    query,
                    SearchOptions {
                        limit: limit.unwrap_or(5),
                        min_trust,
                        category,
                    },
                )
                .map(|hits| hits_to_json(&hits))
                .map_err(|e| e.to_string())
        }
        "memory_probe" => {
            let entity = args.get("entity").and_then(Value::as_str).unwrap_or("");
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .map(|l| l as usize);
            memory
                .probe(
                    entity,
                    SearchOptions {
                        limit: limit.unwrap_or(5),
                        ..Default::default()
                    },
                )
                .map(|hits| hits_to_json(&hits))
                .map_err(|e| e.to_string())
        }
        "memory_forget" => match args.get("id").and_then(Value::as_i64) {
            Some(id) => memory
                .forget(id)
                .map(|_| json!({ "ok": true }).to_string())
                .map_err(|e| e.to_string()),
            None => Err("missing id".to_string()),
        },
        "memory_contradict" => {
            let entity = args.get("entity").and_then(Value::as_str).unwrap_or("");
            let budget = args.get("budget_ms").and_then(Value::as_u64);
            memory
                .contradict(entity, budget.unwrap_or(50))
                .map(|r| serde_json::to_string(&r).unwrap_or_else(|_| "{}".into()))
                .map_err(|e| e.to_string())
        }
        other => Err(format!("unknown tool: {other}")),
    };
    match result {
        Ok(text) => tool_result(text),
        Err(msg) => json!({ "content": [ { "type": "text", "text": msg } ], "isError": true }),
    }
}

fn tool_result(text: String) -> Value {
    json!({ "content": [ { "type": "text", "text": text } ] })
}

fn hits_to_json(hits: &[crate::Hit]) -> String {
    let arr: Vec<Value> = hits
        .iter()
        .map(|h| {
            json!({
                "id": h.id,
                "score": h.score,
                "trust": h.trust,
                "content": h.content.as_str(),
            })
        })
        .collect();
    serde_json::to_string(&arr).unwrap_or_else(|_| "[]".to_string())
}
