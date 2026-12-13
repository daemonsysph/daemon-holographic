//! holo — CLI for daemon-holographic. Hand-rolled arg dispatch (no clap).

use std::path::PathBuf;

use daemon_holographic::{AddOptions, Config, Memory, SearchOptions};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut db = PathBuf::from("daemon-holographic.db");
    let mut entities: Vec<String> = Vec::new();
    let mut category: Option<String> = None;
    let mut trust: Option<f32> = None;
    let mut limit: Option<usize> = None;
    let mut min_trust: Option<f32> = None;
    let mut budget: Option<u64> = None;
    let mut dup_threshold: Option<f32> = None;
    let mut trust_below: Option<f32> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut cmd = String::new();

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--db" => {
                i += 1;
                if i < args.len() {
                    db = PathBuf::from(&args[i]);
                }
            }
            "--entities" => {
                i += 1;
                if i < args.len() {
                    entities = args[i].split(',').map(|s| s.to_string()).collect();
                }
            }
            "--category" => {
                i += 1;
                if i < args.len() {
                    category = Some(args[i].clone());
                }
            }
            "--trust" => {
                i += 1;
                if i < args.len() {
                    trust = args[i].parse().ok();
                }
            }
            "--limit" => {
                i += 1;
                if i < args.len() {
                    limit = args[i].parse().ok();
                }
            }
            "--min-trust" => {
                i += 1;
                if i < args.len() {
                    min_trust = args[i].parse().ok();
                }
            }
            "--budget" => {
                i += 1;
                if i < args.len() {
                    budget = args[i].parse().ok();
                }
            }
            "--dup-threshold" => {
                i += 1;
                if i < args.len() {
                    dup_threshold = args[i].parse().ok();
                }
            }
            "--trust-below" => {
                i += 1;
                if i < args.len() {
                    trust_below = args[i].parse().ok();
                }
            }
            other => {
                if cmd.is_empty() {
                    cmd = other.to_string();
                } else {
                    positional.push(other.to_string());
                }
            }
        }
        i += 1;
    }

    if cmd.is_empty() {
        eprintln!(
            "usage: holo [--db <path>] <add|search|probe|forget|trust|stats|backup|contradict|consolidate|mcp> ..."
        );
        std::process::exit(2);
    }

    let memory = match Memory::open(Config::from_env(db.clone())) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    };

    let code = match cmd.as_str() {
        "add" => {
            let text = positional.first().cloned().unwrap_or_default();
            match memory.add(
                &text,
                AddOptions {
                    entities,
                    category,
                    trust,
                },
            ) {
                Ok(id) => {
                    println!("{id}");
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        "search" => {
            let query = positional.first().cloned().unwrap_or_default();
            let opts = SearchOptions {
                limit: limit.unwrap_or(5),
                min_trust,
                category: None,
            };
            match memory.search(&query, opts) {
                Ok(hits) => {
                    for h in &hits {
                        println!("#{} [{:.2}] {}", h.id, h.trust, h.content);
                    }
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        "probe" => {
            let entity = positional.first().cloned().unwrap_or_default();
            let opts = SearchOptions {
                limit: limit.unwrap_or(5),
                ..Default::default()
            };
            match memory.probe(&entity, opts) {
                Ok(hits) => {
                    for h in &hits {
                        println!("#{} [{:.2}] {}", h.id, h.trust, h.content);
                    }
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        "forget" => match positional.first().and_then(|s| s.parse::<i64>().ok()) {
            Some(id) => match memory.forget(id) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            },
            None => {
                eprintln!("usage: holo forget <id>");
                2
            }
        },
        "trust" => {
            let id = positional.first().and_then(|s| s.parse::<i64>().ok());
            let delta = positional.get(1).and_then(|s| s.parse::<f32>().ok());
            match (id, delta) {
                (Some(id), Some(delta)) => match memory.update_trust(id, delta) {
                    Ok(()) => 0,
                    Err(e) => {
                        eprintln!("error: {e}");
                        1
                    }
                },
                _ => {
                    eprintln!("usage: holo trust <id> <delta>");
                    2
                }
            }
        }
        "stats" => match memory.stats() {
            Ok(stats) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&stats).unwrap_or_else(|_| "{}".into())
                );
                0
            }
            Err(e) => {
                eprintln!("error: {e}");
                1
            }
        },
        "backup" => {
            let path = positional.first().map(PathBuf::from);
            match path {
                Some(p) => match memory.backup(&p) {
                    Ok(()) => 0,
                    Err(e) => {
                        eprintln!("error: {e}");
                        1
                    }
                },
                None => {
                    eprintln!("usage: holo backup <path>");
                    2
                }
            }
        }
        "contradict" => match positional.first() {
            Some(entity) => match memory.contradict(entity, budget.unwrap_or(50)) {
                Ok(result) => {
                    for p in &result.pairs {
                        println!("#{} <-> {}  sim={:.2}", p.a, p.b, p.similarity);
                    }
                    if result.truncated {
                        println!("(scan truncated at budget)");
                    }
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            },
            None => {
                eprintln!("usage: holo contradict <entity>");
                2
            }
        },
        "consolidate" => {
            let dup_t = dup_threshold.unwrap_or(0.85);
            let trust_b = trust_below.unwrap_or(0.3);
            match memory.consolidate_report(dup_t, trust_b) {
                Ok(report) => {
                    println!("consolidation report");
                    println!("near-duplicate candidates (cosine >= {dup_t:.2}):");
                    for d in &report.duplicates {
                        println!("  #{} <-> #{}  sim={:.2}", d.a, d.b, d.similarity);
                    }
                    println!("low trust (< {trust_b:.2}):");
                    for (id, trust, content) in &report.low_trust {
                        println!("  #{}  [{trust:.2}]  {}", id, clip80(content));
                    }
                    println!("never retrieved:");
                    for (id, content) in &report.zero_recall {
                        println!("  #{}  {}", id, clip80(content));
                    }
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            }
        }
        "mcp" => {
            use std::io::{BufRead, Write};
            let stdin = std::io::stdin();
            for line in stdin.lock().lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                if let Some(resp) = daemon_holographic::mcp::handle_line(&line, &memory) {
                    println!("{resp}");
                    let _ = std::io::stdout().flush();
                }
            }
            0
        }
        other => {
            eprintln!("unknown subcommand: {other}");
            2
        }
    };
    std::process::exit(code);
}

fn clip80(s: &str) -> String {
    if s.chars().count() > 80 {
        let t: String = s.chars().take(80).collect();
        format!("{t}…")
    } else {
        s.to_string()
    }
}
