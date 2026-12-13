//! Store/retrieval tests on temp DBs (`EmbedConfig::Disabled`; no network,
//! no model download).

use std::path::PathBuf;

use daemon_holographic::{AddOptions, Config, EmbedConfig, Memory, SearchOptions};

fn temp_db(tag: &str) -> PathBuf {
    let mut p = std::env::temp_dir();
    p.push(format!("holo-test-{tag}-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&p);
    p
}

fn disabled(db: PathBuf) -> Config {
    Config {
        db_path: db,
        bank_scan_budget_ms: 50,
        min_trust: 0.0,
        embed: EmbedConfig::Disabled,
    }
}

fn opts(limit: usize) -> SearchOptions {
    SearchOptions {
        limit,
        min_trust: None,
        category: None,
    }
}

#[test]
fn add_then_search_returns_fenced_hit() {
    let db = temp_db("search");
    let mem = Memory::open(disabled(db.clone())).unwrap();
    let id = mem
        .add(
            "Alice rides a blue Vespa to the beach",
            AddOptions {
                entities: vec!["Alice".into()],
                ..Default::default()
            },
        )
        .unwrap();

    let hits = mem.search("vespa", opts(5)).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, id);
    assert_eq!(hits[0].trust, 1.0);
    let content = hits[0].content.as_str();
    assert!(
        content.contains("## holographic-memory"),
        "missing fence header"
    );
    assert!(content.contains("Alice rides a blue Vespa to the beach"));

    // probe by entity finds the same fact
    let probed = mem.probe("Alice", opts(5)).unwrap();
    assert_eq!(probed.len(), 1);
    assert_eq!(probed[0].id, id);

    // forget removes it
    mem.forget(id).unwrap();
    assert!(mem.search("vespa", opts(5)).unwrap().is_empty());
    let _ = std::fs::remove_file(&db);
}

#[test]
fn dedupe_same_content_one_row() {
    let db = temp_db("dedupe");
    let clock = daemon_holographic::TestClock::new("2026-01-01T00:00:00Z");
    let mem = Memory::with_clock(disabled(db.clone()), Box::new(clock.clone())).unwrap();
    let content = "Alice rides a blue Vespa to the beach";
    let id1 = mem.add(content, AddOptions::default()).unwrap();
    clock.set("2026-06-01T00:00:00Z");
    let id2 = mem.add(content, AddOptions::default()).unwrap();
    assert_eq!(id1, id2);
    assert_eq!(mem.stats().unwrap().facts, 1);

    // updated_at actually moved
    let conn = rusqlite::Connection::open(&db).unwrap();
    let updated: String = conn
        .query_row("SELECT updated_at FROM facts WHERE id = ?1", [id1], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(updated, "2026-06-01T00:00:00Z");
    let _ = std::fs::remove_file(&db);
}

#[test]
fn trust_gate_in_sql() {
    let db = temp_db("trust");
    let mem = Memory::open(disabled(db.clone())).unwrap();
    let id = mem
        .add(
            "secret thing",
            AddOptions {
                trust: Some(0.2),
                ..Default::default()
            },
        )
        .unwrap();

    let strict = mem
        .search(
            "secret",
            SearchOptions {
                limit: 5,
                min_trust: Some(0.5),
                category: None,
            },
        )
        .unwrap();
    assert!(
        strict.is_empty(),
        "trust 0.2 fact must be invisible at min_trust 0.5"
    );

    let loose = mem
        .search(
            "secret",
            SearchOptions {
                limit: 5,
                min_trust: Some(0.1),
                category: None,
            },
        )
        .unwrap();
    assert_eq!(loose.len(), 1);
    assert_eq!(loose[0].id, id);
    let _ = std::fs::remove_file(&db);
}

#[test]
fn update_trust_clamps() {
    let db = temp_db("clamp");
    let mem = Memory::open(disabled(db.clone())).unwrap();
    let id = mem.add("clamped fact", AddOptions::default()).unwrap();
    mem.update_trust(id, -5.0).unwrap(); // below 0 -> 0.0
    let conn = rusqlite::Connection::open(&db).unwrap();
    let trust: f64 = conn
        .query_row("SELECT trust FROM facts WHERE id = ?1", [id], |r| r.get(0))
        .unwrap();
    assert_eq!(trust, 0.0);
    mem.update_trust(id, 10.0).unwrap(); // above 1 -> 1.0
    let trust: f64 = conn
        .query_row("SELECT trust FROM facts WHERE id = ?1", [id], |r| r.get(0))
        .unwrap();
    assert_eq!(trust, 1.0);
    let _ = std::fs::remove_file(&db);
}

#[test]
fn backup_copy_opens_and_searches() {
    let db = temp_db("backup-src");
    let backup = temp_db("backup-dst");
    let mem = Memory::open(disabled(db.clone())).unwrap();
    let id = mem
        .add(
            "Alice rides a blue Vespa to the beach",
            AddOptions::default(),
        )
        .unwrap();
    mem.backup(&backup).unwrap();

    let restored = Memory::open(disabled(backup.clone())).unwrap();
    let hits = restored.search("vespa", opts(5)).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, id);
    let _ = std::fs::remove_file(&db);
    let _ = std::fs::remove_file(&backup);
}

#[test]
fn dim_mismatch_on_reopen_is_config_error() {
    let db = temp_db("dim");
    let mem = Memory::open(disabled(db.clone())).unwrap();
    mem.add("dimension probe fact", AddOptions::default())
        .unwrap();
    drop(mem);

    // Embed dim change refuses to open (persisted 0 from Disabled).
    let embed_mismatch = Config {
        embed: EmbedConfig::External {
            base_url: "http://127.0.0.1:1".into(),
            api_key: "k".into(),
            model: "m".into(),
            dim: 7,
        },
        ..disabled(db.clone())
    };
    assert!(matches!(
        Memory::open(embed_mismatch),
        Err(daemon_holographic::Error::Config(_))
    ));
    let _ = std::fs::remove_file(&db);
}

#[test]
fn offline_mode_writes_succeed_without_embedder() {
    // EmbedConfig::Disabled: zero network, zero embedder; HRR ingestion +
    // retrieval still work end to end.
    let db = temp_db("offline");
    let mem = Memory::open(disabled(db.clone())).unwrap();
    for i in 0..5 {
        mem.add(
            &format!("fact number {i} about offline storage"),
            AddOptions::default(),
        )
        .unwrap();
    }
    assert_eq!(mem.stats().unwrap().facts, 5);
    assert!(!mem.search("offline storage", opts(5)).unwrap().is_empty());
    let _ = std::fs::remove_file(&db);
}

#[test]
fn retrieval_counting_and_consolidate_report() {
    let db = temp_db("recall");
    let mem = Memory::open(disabled(db.clone())).unwrap();
    let a = mem
        .add(
            "Alice rides a blue Vespa to the beach",
            AddOptions::default(),
        )
        .unwrap();
    let b = mem
        .add(
            "Bob prefers trains over planes for long trips",
            AddOptions {
                trust: Some(0.2),
                ..Default::default()
            },
        )
        .unwrap();

    let hits = mem.search("vespa", opts(5)).unwrap();
    assert!(!hits.is_empty(), "FTS search must find fact A");

    assert!(mem.stats().unwrap().retrievals >= 1);

    let report = mem.consolidate_report(0.85, 0.3).unwrap();
    assert!(
        report.zero_recall.iter().any(|(id, _)| *id == b),
        "B was never retrieved; must appear in zero_recall"
    );
    assert!(
        !report.zero_recall.iter().any(|(id, _)| *id == a),
        "A was retrieved; must not appear in zero_recall"
    );
    assert!(
        report.low_trust.iter().any(|(id, _, _)| *id == b),
        "B (trust 0.2) must appear in low_trust"
    );
    assert!(
        !report.low_trust.iter().any(|(id, _, _)| *id == a),
        "A (trust 1.0) must not appear in low_trust"
    );
    let _ = std::fs::remove_file(&db);
}
