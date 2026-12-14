//! # daemon-holographic
//!
//! Stripped-down agent memory: built-in local embeddings (fastembed MiniLM,
//! default-on feature `local-embed`) + optional external OpenAI-compatible
//! embedder via `.env`, fused with FTS5 BM25 over SQLite.
//!
//! Ships as a library, the `holo` CLI, and the `holo-mcp` stdio server.
//!
//! # v1 limits (deliberate)
//! - Facts are entity-anchored; no relation triples.
//! - No ANN index: linear scans (fine to ~100k facts).
//! - No async: sync API, one writer, thread-local read connections.

pub mod clock;
pub mod config;
pub mod embed;
pub mod error;
pub mod fence;
pub mod ffi;
pub mod mcp;
pub mod retrieve;
pub mod rpc;
pub mod store;
pub mod tokenize;

pub use clock::{Clock, SystemClock, TestClock};
pub use config::{Config, EmbedConfig, EmbeddingModelKind};
#[cfg(feature = "local-embed")]
pub use embed::LocalEmbedder;
pub use embed::{Embedder, EmbeddingId, ExternalEmbedder, NullEmbedder};
pub use error::{Error, Result};
pub use fence::Fenced;
pub use retrieve::{
    ConsolidateReport, ContradictPair, ContradictResult, DuplicatePair, Hit, SearchOptions,
};

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

#[derive(Clone, Debug, Default)]
pub struct AddOptions {
    pub entities: Vec<String>,
    pub category: Option<String>,
    /// Trust in [0, 1]; default 1.0.
    pub trust: Option<f32>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Stats {
    pub facts: usize,
    pub retrievals: i64,
    pub by_category: HashMap<String, usize>,
    pub embed_model: String,
}

pub struct Memory {
    store: Arc<store::Store>,
    embedder: Option<Arc<dyn Embedder>>,
    clock: Box<dyn Clock>,
    checkpoint_counter: AtomicUsize,
    embed_warned: AtomicBool,
    min_trust: f32,
}

impl Memory {
    pub fn open(cfg: Config) -> Result<Self> {
        Self::with_clock(cfg, Box::new(SystemClock))
    }

    /// Like [`Memory::open`] with an injectable clock (tests).
    pub fn with_clock(cfg: Config, clock: Box<dyn Clock>) -> Result<Self> {
        let embedder: Option<Arc<dyn Embedder>> = match &cfg.embed {
            EmbedConfig::Local { .. } => {
                #[cfg(feature = "local-embed")]
                let built: Option<Arc<dyn Embedder>> = Some(Arc::new(embed::LocalEmbedder::new()?));
                #[cfg(not(feature = "local-embed"))]
                let built: Option<Arc<dyn Embedder>> = None;
                built
            }
            EmbedConfig::External {
                base_url,
                api_key,
                model,
                dim,
            } => Some(Arc::new(embed::ExternalEmbedder::new(
                base_url, api_key, model, *dim,
            ))),
            EmbedConfig::Disabled => None,
        };
        let (embed_model_id, embed_dim) = match &embedder {
            Some(e) => {
                let id = e.id();
                (id.model, id.dim)
            }
            None => ("none".to_string(), 0usize),
        };
        let store = Arc::new(store::Store::open(
            &cfg.db_path,
            &embed_model_id,
            embed_dim,
        )?);
        Ok(Self {
            store,
            embedder,
            clock,
            checkpoint_counter: AtomicUsize::new(0),
            embed_warned: AtomicBool::new(false),
            min_trust: cfg.min_trust,
        })
    }

    /// Best-effort embed: failures log once and yield `None` — writes store
    /// NULL embed vectors and never fail on embedder outage.
    fn try_embed(&self, texts: &[&str]) -> Option<Vec<Vec<f32>>> {
        let embedder = self.embedder.as_ref()?;
        match embedder.embed(texts) {
            Ok(v) if !v.is_empty() => Some(v),
            _ => {
                if !self.embed_warned.swap(true, Ordering::Relaxed) {
                    eprintln!(
                        "daemon-holographic: embedder failed; facts stored without embed vectors"
                    );
                }
                None
            }
        }
    }

    pub fn add(&self, content: &str, opts: AddOptions) -> Result<i64> {
        let trust = opts.trust.unwrap_or(1.0) as f64;
        let category = opts.category.as_deref().unwrap_or("general");
        let now = self.clock.now_iso();
        let embed_vec = self.try_embed(&[content]).map(|mut v| {
            v.remove(0)
                .into_iter()
                .flat_map(|f| f.to_le_bytes())
                .collect::<Vec<u8>>()
        });
        let hash = store::sha256_hex(&tokenize::normalize(content));
        let id = self.store.insert_fact(
            content,
            &hash,
            category,
            trust,
            embed_vec.as_deref(),
            &opts.entities,
            &now,
        )?;
        let n = self.checkpoint_counter.fetch_add(1, Ordering::Relaxed) + 1;
        if n.is_multiple_of(64) {
            let _ = self.store.wal_checkpoint_truncate();
        }
        Ok(id)
    }

    pub fn search(&self, query: &str, mut opts: SearchOptions) -> Result<Vec<Hit>> {
        if opts.min_trust.is_none() {
            opts.min_trust = Some(self.min_trust);
        }
        let hits = retrieve::search(&self.store, self.embedder.as_deref(), query, &opts)?;
        let ids: Vec<i64> = hits.iter().map(|h| h.id).collect();
        let _ = self.store.bump_retrieval(&ids); // best-effort usage signal; failures ignored (see consolidate)
        Ok(hits)
    }

    pub fn probe(&self, entity: &str, mut opts: SearchOptions) -> Result<Vec<Hit>> {
        if opts.min_trust.is_none() {
            opts.min_trust = Some(self.min_trust);
        }
        let hits = retrieve::probe(&self.store, self.embedder.as_deref(), entity, &opts)?;
        let ids: Vec<i64> = hits.iter().map(|h| h.id).collect();
        let _ = self.store.bump_retrieval(&ids); // best-effort usage signal; failures ignored (see consolidate)
        Ok(hits)
    }

    pub fn forget(&self, id: i64) -> Result<()> {
        self.store.forget(id)
    }

    /// `trust + delta` clamped to [0, 1] (atomic SQL expression).
    pub fn update_trust(&self, id: i64, delta: f32) -> Result<()> {
        self.store
            .update_trust(id, delta as f64, &self.clock.now_iso())
    }

    pub fn contradict(&self, entity: &str, budget_ms: u64) -> Result<ContradictResult> {
        retrieve::contradict(&self.store, entity, budget_ms)
    }

    pub fn consolidate_report(
        &self,
        dup_threshold: f32,
        trust_below: f32,
    ) -> Result<ConsolidateReport> {
        retrieve::consolidate(&self.store, dup_threshold, trust_below)
    }

    /// Delete every fact and entity link, keeping schema and meta.
    pub fn clear(&self) -> Result<()> {
        self.store.clear()
    }

    /// Consistent snapshot via `VACUUM INTO`.
    pub fn backup(&self, path: &Path) -> Result<()> {
        self.store.backup(path)
    }

    pub fn stats(&self) -> Result<Stats> {
        let facts = self.store.count_facts()?;
        let retrievals = self.store.total_retrievals()?;
        let mut by_category = HashMap::new();
        for (cat, n) in self.store.category_counts()? {
            by_category.insert(cat, n);
        }
        let embed_model = self
            .embedder
            .as_ref()
            .map(|e| e.id().model)
            .unwrap_or_else(|| "none".to_string());
        Ok(Stats {
            facts,
            retrievals,
            by_category,
            embed_model,
        })
    }
}
