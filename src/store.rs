//! SQLite storage: one writer connection behind a mutex (WAL, one writer),
//! plus thread-local `query_only` read connections so concurrent reads never
//! serialize behind the writer.
//!
//! Schema notes:
//! - Embed vectors live in the side table `fact_vectors` (inline 4 KiB f32
//!   blobs would drag rows through the page cache on FTS hits).
//! - `facts.embed_vector` exists per the reference schema but is reserved
//!   (always NULL); embeddings live in `fact_vectors`.
//!
//! Writes wrap fact upsert + entity links + FTS trigger cascade in one
//! `IMMEDIATE` transaction. Dedupe: sha256 of normalized content (UNIQUE
//! index); re-add refreshes, never duplicates.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use rusqlite::{params, Connection, TransactionBehavior};

use crate::error::{Error, Result};

const SCHEMA_VERSION: &str = "1";

static NEXT_STORE_ID: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static READ_CONNS: std::cell::RefCell<HashMap<usize, Connection>> =
        std::cell::RefCell::new(HashMap::new());
}

pub struct Store {
    writer: Arc<Mutex<Connection>>,
    path: PathBuf,
    id: usize,
}

impl Store {
    /// Open (creating schema on first use). `embed_model_id`/`embed_dim`
    /// describe the configured embedder; a mismatch with the persisted values
    /// is [`Error::Config`].
    pub fn open(path: &Path, embed_model_id: &str, embed_dim: usize) -> Result<Store> {
        let mut conn = Connection::open(path)?;
        // page_size must be set before table creation (creation-time only).
        conn.execute_batch(
            "PRAGMA page_size=4096;
             PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA busy_timeout=5000;
             PRAGMA foreign_keys=ON;",
        )?;
        let has_meta: bool = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='meta'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n > 0)?;

        if !has_meta {
            conn.execute_batch("PRAGMA auto_vacuum=INCREMENTAL;")?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch(SCHEMA_SQL)?;
            tx.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)",
                [SCHEMA_VERSION],
            )?;
            tx.execute(
                "INSERT INTO meta (key, value) VALUES ('embed_model_id', ?1)",
                [embed_model_id],
            )?;
            tx.execute(
                "INSERT INTO meta (key, value) VALUES ('embed_dim', ?1)",
                [embed_dim.to_string()],
            )?;
            tx.commit()?;
        } else {
            let persisted = read_meta(&conn, "embed_dim")?;
            let persisted_dim: usize = persisted
                .parse()
                .map_err(|_| Error::Config(format!("meta embed_dim not a number: {persisted}")))?;
            if persisted_dim != embed_dim {
                return Err(Error::Config(format!(
                    "embed dim mismatch: configured {embed_dim}, persisted {persisted_dim}"
                )));
            }
        }

        // v0.1 -> v0.2 migration: facts.hrr_vector is gone; drop it from
        // pre-existing databases (no-op on fresh ones).
        let has_hrr_col: bool = conn
            .query_row(
                "SELECT count(*) > 0 FROM pragma_table_info('facts') WHERE name='hrr_vector'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if has_hrr_col {
            conn.execute_batch("ALTER TABLE facts DROP COLUMN hrr_vector")?;
        }

        // v0.2 -> v0.3 migration: retrieval_count usage counter (no-op on
        // fresh databases).
        let has_rc: bool = conn
            .query_row(
                "SELECT count(*) > 0 FROM pragma_table_info('facts') WHERE name='retrieval_count'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if !has_rc {
            conn.execute_batch(
                "ALTER TABLE facts ADD COLUMN retrieval_count INTEGER NOT NULL DEFAULT 0",
            )?;
        }

        let id = NEXT_STORE_ID.fetch_add(1, Ordering::Relaxed) + 1;
        Ok(Store {
            writer: Arc::new(Mutex::new(conn)),
            path: path.to_path_buf(),
            id,
        })
    }

    /// Lock the writer, recovering from a poisoned lock via `quick_check`.
    fn write_lock(&self) -> Result<MutexGuard<'_, Connection>> {
        let guard = self.writer.lock().unwrap_or_else(|p| p.into_inner());
        if self.writer.is_poisoned() {
            let check: String = guard
                .query_row("PRAGMA quick_check", [], |r| r.get(0))
                .map_err(|e| Error::Corrupt(format!("quick_check failed: {e}")))?;
            if check != "ok" {
                return Err(Error::Corrupt(format!(
                    "quick_check after poison recovery: {check}"
                )));
            }
        }
        Ok(guard)
    }

    /// Insert or refresh a fact. Dedupes on `content_hash` (sha256 of
    /// normalized content): re-adds refresh content/vector/timestamps, never
    /// duplicate rows. Entity links are replaced. One IMMEDIATE transaction.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_fact(
        &self,
        content: &str,
        content_hash: &str,
        category: &str,
        trust: f64,
        embed: Option<&[u8]>,
        entities: &[String],
        now: &str,
    ) -> Result<i64> {
        let mut conn = self.write_lock()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id: i64 = tx.query_row(
            "INSERT INTO facts (content, content_hash, category, trust, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT(content_hash) DO UPDATE SET
               content = excluded.content,
               updated_at = excluded.updated_at
             RETURNING id",
            params![content, content_hash, category, trust, now],
            |r| r.get(0),
        )?;
        if let Some(blob) = embed {
            tx.execute(
                "INSERT INTO fact_vectors (fact_id, vec) VALUES (?1, ?2)
                 ON CONFLICT(fact_id) DO UPDATE SET vec = excluded.vec",
                params![id, blob],
            )?;
        }
        tx.execute("DELETE FROM fact_entities WHERE fact_id = ?1", [id])?;
        for e in entities {
            tx.execute(
                "INSERT INTO entities (name) VALUES (?1) ON CONFLICT(name) DO NOTHING",
                [e],
            )?;
            let eid: i64 =
                tx.query_row("SELECT id FROM entities WHERE name = ?1", [e], |r| r.get(0))?;
            tx.execute(
                "INSERT INTO fact_entities (fact_id, entity_id) VALUES (?1, ?2)",
                params![id, eid],
            )?;
        }
        tx.commit()?;
        Ok(id)
    }

    /// Run `f` on a thread-local `query_only` read connection (opened lazily
    /// per thread; WAL lets readers run concurrent with the writer).
    pub fn with_read<R>(&self, f: impl FnOnce(&Connection) -> Result<R>) -> Result<R> {
        let id = self.id;
        let path = self.path.clone();
        READ_CONNS.with(|m| {
            let mut map = m.borrow_mut();
            if let std::collections::hash_map::Entry::Vacant(slot) = map.entry(id) {
                let conn = Connection::open(&path)?;
                conn.execute_batch(
                    "PRAGMA query_only=1; PRAGMA busy_timeout=5000; PRAGMA foreign_keys=ON;",
                )?;
                slot.insert(conn);
            }
            let conn = map.get(&id).expect("just inserted");
            f(conn)
        })
    }

    /// FTS5 BM25 candidates, best-first. `min_trust` gates in SQL WHERE
    /// (indexed); trust is never a score multiplier.
    pub fn fts_candidates(
        &self,
        query: &str,
        min_trust: f64,
        category: Option<&str>,
        limit: usize,
    ) -> Result<Vec<i64>> {
        let q = crate::tokenize::fts_query(query);
        if q.is_empty() {
            return Ok(Vec::new());
        }
        self.with_read(|conn| {
            let mut ids = Vec::new();
            let mut stmt = conn.prepare(
                "SELECT f.id FROM facts_fts t JOIN facts f ON f.id = t.rowid
                 WHERE facts_fts MATCH ?1 AND f.trust >= ?2
                   AND (?3 IS NULL OR f.category = ?3)
                 ORDER BY t.rank LIMIT ?4",
            )?;
            let rows =
                stmt.query_map(params![q, min_trust, category, limit as i64], |r| r.get(0))?;
            for row in rows {
                ids.push(row?);
            }
            Ok(ids)
        })
    }

    /// Embed vectors (id, blob) for the semantic source. Linear scan, v1.
    pub fn scan_embeds(
        &self,
        min_trust: f64,
        category: Option<&str>,
    ) -> Result<Vec<(i64, Vec<u8>)>> {
        self.with_read(|conn| {
            let mut out = Vec::new();
            let mut stmt = conn.prepare(
                "SELECT v.fact_id, v.vec FROM fact_vectors v JOIN facts f ON f.id = v.fact_id
                 WHERE f.trust >= ?1 AND (?2 IS NULL OR f.category = ?2)",
            )?;
            let rows =
                stmt.query_map(params![min_trust, category], |r| Ok((r.get(0)?, r.get(1)?)))?;
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    /// (content, trust) for one fact, if present.
    pub fn fact_content(&self, id: i64) -> Result<Option<(String, f64)>> {
        self.with_read(|conn| {
            let row = conn.query_row(
                "SELECT content, trust FROM facts WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            );
            match row {
                Ok(v) => Ok(Some(v)),
                Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                Err(e) => Err(e.into()),
            }
        })
    }

    /// Facts sharing `entity` (id, embed blob), for contradiction scans.
    pub fn facts_for_entity(&self, entity: &str) -> Result<Vec<(i64, Vec<u8>)>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT f.id, v.vec FROM facts f
                 JOIN fact_vectors v ON v.fact_id = f.id
                 JOIN fact_entities fe ON fe.fact_id = f.id
                 JOIN entities e ON e.id = fe.entity_id
                 WHERE e.name = ?1",
            )?;
            let rows = stmt.query_map([entity], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    /// Clamp `trust + delta` into [0, 1] atomically in SQL.
    pub fn update_trust(&self, id: i64, delta: f64, now: &str) -> Result<()> {
        let conn = self.write_lock()?;
        let n = conn.execute(
            "UPDATE facts SET trust = MIN(1.0, MAX(0.0, trust + ?1)), updated_at = ?2 WHERE id = ?3",
            params![delta, now, id],
        )?;
        if n == 0 {
            return Err(Error::NotFound(format!("fact {id}")));
        }
        Ok(())
    }

    /// Delete a fact; `fact_vectors` cascades, the FTS trigger removes the
    /// index entry.
    pub fn forget(&self, id: i64) -> Result<()> {
        let conn = self.write_lock()?;
        let n = conn.execute("DELETE FROM facts WHERE id = ?1", [id])?;
        if n == 0 {
            return Err(Error::NotFound(format!("fact {id}")));
        }
        Ok(())
    }

    /// `wal_checkpoint(TRUNCATE)`; called every 64 writes (best-effort).
    pub fn wal_checkpoint_truncate(&self) -> Result<()> {
        let conn = self.write_lock()?;
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
        Ok(())
    }

    pub fn count_facts(&self) -> Result<usize> {
        self.with_read(|conn| {
            Ok(conn.query_row("SELECT count(*) FROM facts", [], |r| r.get::<_, i64>(0))? as usize)
        })
    }

    /// Delete every fact, link, vector, and entity. Schema and `meta` stay.
    pub fn clear(&self) -> Result<()> {
        let mut conn = self.write_lock()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM fact_entities", [])?;
        tx.execute("DELETE FROM fact_vectors", [])?;
        tx.execute("DELETE FROM facts", [])?;
        tx.execute("DELETE FROM entities", [])?;
        tx.commit()?;
        Ok(())
    }

    pub fn category_counts(&self) -> Result<Vec<(String, usize)>> {
        self.with_read(|conn| {
            let mut stmt =
                conn.prepare("SELECT category, count(*) FROM facts GROUP BY category")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)?)))?;
            let mut out = Vec::new();
            for row in rows {
                let (c, n) = row?;
                out.push((c, n as usize));
            }
            Ok(out)
        })
    }

    /// Consistent snapshot via `VACUUM INTO` (a raw file copy under hot WAL
    /// corrupts).
    pub fn backup(&self, path: &Path) -> Result<()> {
        let conn = self.write_lock()?;
        let target = path
            .to_str()
            .ok_or_else(|| Error::Config("backup path is not valid UTF-8".into()))?;
        conn.execute("VACUUM INTO ?1", [target])?;
        Ok(())
    }

    /// Best-effort retrieval counter bump; called after search/probe returns.
    pub fn bump_retrieval(&self, ids: &[i64]) -> Result<()> {
        let mut conn = self.write_lock()?;
        let tx = conn.transaction()?;
        for id in ids {
            tx.execute(
                "UPDATE facts SET retrieval_count = retrieval_count + 1 WHERE id = ?1",
                [id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn total_retrievals(&self) -> Result<i64> {
        self.with_read(|conn| {
            Ok(conn.query_row(
                "SELECT COALESCE(SUM(retrieval_count), 0) FROM facts",
                [],
                |r| r.get::<_, i64>(0),
            )?)
        })
    }

    /// All embed vectors (id, blob) — consolidation duplicate scan. Linear, v1.
    pub fn scan_all_embeds(&self) -> Result<Vec<(i64, Vec<u8>)>> {
        self.with_read(|conn| {
            let mut stmt = conn.prepare("SELECT fact_id, vec FROM fact_vectors")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    /// Facts with trust < `below`: (id, trust, content), worst first.
    pub fn facts_below_trust(&self, below: f64) -> Result<Vec<(i64, f64, String)>> {
        self.with_read(|conn| {
            let mut stmt = conn
                .prepare("SELECT id, trust, content FROM facts WHERE trust < ?1 ORDER BY trust")?;
            let rows = stmt.query_map([below], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    /// Facts never retrieved: (id, content).
    pub fn zero_recall_facts(&self) -> Result<Vec<(i64, String)>> {
        self.with_read(|conn| {
            let mut stmt =
                conn.prepare("SELECT id, content FROM facts WHERE retrieval_count = 0")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }
}

fn read_meta(conn: &Connection, key: &str) -> Result<String> {
    conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => {
                Error::Config(format!("meta key {key} missing"))
            }
            other => other.into(),
        })
}

/// sha256 hex of normalized content — the dedupe key.
pub fn sha256_hex(content: &str) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;
    let digest = Sha256::digest(content.as_bytes());
    let mut s = String::with_capacity(64);
    for b in digest.iter() {
        let _ = write!(s, "{b:02x}");
    }
    s
}

const SCHEMA_SQL: &str = "
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE facts (
  id INTEGER PRIMARY KEY,
  content TEXT NOT NULL,
  content_hash TEXT NOT NULL UNIQUE,
  category TEXT NOT NULL DEFAULT 'general',
  trust REAL NOT NULL DEFAULT 1.0,
  retrieval_count INTEGER NOT NULL DEFAULT 0,
  embed_vector BLOB,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX idx_facts_trust ON facts(trust);
CREATE TABLE fact_vectors (
  fact_id INTEGER PRIMARY KEY REFERENCES facts(id) ON DELETE CASCADE,
  vec BLOB NOT NULL
);
CREATE TABLE entities (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, type TEXT);
CREATE TABLE fact_entities (
  fact_id INTEGER NOT NULL REFERENCES facts(id) ON DELETE CASCADE,
  entity_id INTEGER NOT NULL REFERENCES entities(id)
);
CREATE VIRTUAL TABLE facts_fts USING fts5(content, content='facts', content_rowid='id');
CREATE TRIGGER facts_ai AFTER INSERT ON facts BEGIN
  INSERT INTO facts_fts(rowid, content) VALUES (new.id, new.content);
END;
CREATE TRIGGER facts_au AFTER UPDATE OF content ON facts BEGIN
  UPDATE facts_fts SET content = new.content WHERE rowid = old.id;
END;
CREATE TRIGGER facts_ad AFTER DELETE ON facts BEGIN
  INSERT INTO facts_fts(facts_fts, rowid, content) VALUES ('delete', old.id, old.content);
END;
";
