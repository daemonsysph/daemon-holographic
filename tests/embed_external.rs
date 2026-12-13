//! External embedder tests: mock TCP server (canned OpenAI-shaped response)
//! plus dead-port degradation (writes still succeed with NULL embed).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use daemon_holographic::{AddOptions, Config, EmbedConfig, Embedder, ExternalEmbedder, Memory};

/// Mock OpenAI-compatible server; returns `dim`-dim `value` embeddings.
fn spawn_mock(dim: usize, value: f32) -> (u16, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 16384];
            let _ = stream.read(&mut buf);
            let embedding = vec![value; dim];
            let body = format!(
                "{{\"data\":[{{\"embedding\":[{}]}}]}}",
                embedding
                    .iter()
                    .map(|v| v.to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            );
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });
    (port, handle)
}

#[test]
fn external_embedder_returns_mock_embedding() {
    let (port, handle) = spawn_mock(384, 0.5);
    let embedder =
        ExternalEmbedder::new(&format!("http://127.0.0.1:{port}"), "k", "test-model", 384);
    let vecs = embedder.embed(&["hello"]).unwrap();
    assert_eq!(vecs.len(), 1);
    assert_eq!(vecs[0].len(), 384);
    assert!((vecs[0][0] - 0.5).abs() < 1e-6);
    handle.join().unwrap();
}

#[test]
fn dead_port_degrades_to_null_embed() {
    // Bind then drop to get a definitely-dead port.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let db = std::env::temp_dir().join(format!("holo-test-deadport-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&db);
    let mem = Memory::open(Config {
        db_path: db.clone(),
        hrr_dim: 512,
        bank_scan_budget_ms: 50,
        min_trust: 0.0,
        embed: EmbedConfig::External {
            base_url: format!("http://127.0.0.1:{port}"),
            api_key: "k".into(),
            model: "m".into(),
            dim: 384,
        },
    })
    .unwrap();
    let id = mem
        .add("fact stored despite embedder outage", AddOptions::default())
        .unwrap();
    assert!(id > 0);
    assert_eq!(mem.stats().unwrap().facts, 1);
    // HRR retrieval still works with a NULL embed vector.
    let hits = mem
        .search(
            "embedder outage",
            daemon_holographic::SearchOptions {
                limit: 5,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(hits.len(), 1);
    let _ = std::fs::remove_file(&db);
}
