//! # daemon-holographic
//!
//! Stripped-down holographic memory for AI agents: HRR (holographic reduced
//! representation) phase-vector algebra + built-in local embeddings (fastembed
//! MiniLM, default-on feature `local-embed`) + optional external
//! OpenAI-compatible embedder via `.env`.
//!
//! Ships as a library, the `holo` CLI, and the `holo-mcp` stdio server.
//!
//! # v1 limits (deliberate)
//! - No relation triples: phase add is commutative; facts are
//!   entity-anchored.
//! - No materialized banks: query-time bundling only.
//! - No ANN index: linear scans (fine to ~100k facts).
//! - No async: sync API, one writer, thread-local read connections.
//! - Superposition ceiling: `sqrt(dim)` components per bundle (22 at dim
//!   512); [`hrr::bundle`] enforces it.

pub mod clock;
pub mod config;
pub mod embed;
pub mod error;
pub mod fence;
pub mod hrr;
pub mod mcp;
pub mod retrieve;
pub mod store;
pub mod tokenize;

pub use clock::{Clock, SystemClock, TestClock};
pub use config::{Config, EmbedConfig, EmbeddingModelKind};
#[cfg(feature = "local-embed")]
pub use embed::LocalEmbedder;
pub use embed::{Embedder, EmbeddingId, ExternalEmbedder, NullEmbedder};
pub use error::{Error, Result};
pub use fence::Fenced;
pub use retrieve::{ContradictPair, ContradictResult, Hit, SearchOptions};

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
    hrr_dim: usize,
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
            cfg.hrr_dim,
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
            hrr_dim: cfg.hrr_dim,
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
        let hrr = hrr::encode_fact(content, &opts.entities, self.hrr_dim)?;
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
            &hrr,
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
        retrieve::search(
            &self.store,
            self.embedder.as_deref(),
            self.hrr_dim,
            query,
            &opts,
        )
    }

    pub fn probe(&self, entity: &str, mut opts: SearchOptions) -> Result<Vec<Hit>> {
        if opts.min_trust.is_none() {
            opts.min_trust = Some(self.min_trust);
        }
        retrieve::probe(&self.store, entity, self.hrr_dim, &opts)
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

    /// Consistent snapshot via `VACUUM INTO`.
    pub fn backup(&self, path: &Path) -> Result<()> {
        self.store.backup(path)
    }

    pub fn stats(&self) -> Result<Stats> {
        let facts = self.store.count_facts()?;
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
            by_category,
            embed_model,
        })
    }
}
