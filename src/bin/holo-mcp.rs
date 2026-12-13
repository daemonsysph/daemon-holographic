//! holo-mcp — MCP stdio server (thin main; sync, no tokio/rmcp).
//!
//! Reads JSON-RPC 2.0 lines on stdin, writes responses on stdout. DB path:
//! `HOLO_DB` env (default `./daemon-holographic.db`).

use std::io::{BufRead, Write};
use std::path::PathBuf;

use daemon_holographic::{Config, Memory};

fn main() {
    let db = std::env::var("HOLO_DB").unwrap_or_else(|_| "daemon-holographic.db".to_string());
    let memory = match Memory::open(Config::from_env(PathBuf::from(db))) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("holo-mcp: {e}");
            std::process::exit(1);
        }
    };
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
}
