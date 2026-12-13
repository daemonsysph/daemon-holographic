//! Retrieval: FTS5 BM25 + embed cosine + HRR similarity, fused with
//! Reciprocal Rank Fusion (k = 60). Trust gates in SQL WHERE (indexed),
//! never as a score multiplier.
//!
//! HRR (complex phase vectors) and MiniLM (real f32) live in different
//! vector spaces — they are never cosine-compared across each other; each
//! source produces its own rank list and fusion happens on ranks.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::time::Instant;

use crate::embed::Embedder;
use crate::error::{Error, Result};
use crate::fence::Fenced;
use crate::hrr::{self, PhaseVector};
use crate::store::Store;

/// RRF constant.
pub const RRF_K: f32 = 60.0;

#[derive(Clone, Debug)]
pub struct SearchOptions {
    /// Max hits returned (default 5).
    pub limit: usize,
    /// Trust floor applied in SQL WHERE; `None` falls back to the
    /// [`Config`](crate::Config) default.
    pub min_trust: Option<f32>,
    pub category: Option<String>,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            limit: 5,
            min_trust: None,
            category: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub id: i64,
    pub content: Fenced,
    pub score: f32,
    pub trust: f32,
}

#[derive(Clone, Debug)]
pub struct ContradictPair {
    pub a: i64,
    pub b: i64,
    pub similarity: f32,
}

#[derive(Clone, Debug)]
pub struct ContradictResult {
    pub pairs: Vec<ContradictPair>,
    pub truncated: bool,
}

fn decode_f32(blob: &[u8]) -> Vec<f32> {
    blob.as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0f64;
    let mut na = 0f64;
    let mut nb = 0f64;
    for (x, y) in a.iter().zip(b) {
        dot += *x as f64 * *y as f64;
        na += *x as f64 * *x as f64;
        nb += *y as f64 * *y as f64;
    }
    if na == 0.0 || nb == 0.0 {
        return 0.0;
    }
    (dot / (na.sqrt() * nb.sqrt())) as f32
}

fn sort_desc(ranked: &mut [(f32, i64)]) {
    ranked.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal));
}

/// Hybrid search: per-source rank lists (FTS5 BM25, embed cosine, HRR) fused
/// with RRF. Embed source is a linear scan (documented v1 limit); embed
/// failures degrade to the other two sources rather than failing the query.
pub fn search(
    store: &Store,
    embedder: Option<&dyn Embedder>,
    hrr_dim: usize,
    query: &str,
    opts: &SearchOptions,
) -> Result<Vec<Hit>> {
    let min_trust = opts.min_trust.unwrap_or(0.0) as f64;
    let category = opts.category.as_deref();
    let depth = (opts.limit * 3).max(10);

    let mut scores: HashMap<i64, f32> = HashMap::new();
    let mut bump = |id: i64, rank: usize| {
        *scores.entry(id).or_default() += 1.0 / (RRF_K + rank as f32);
    };

    // Source 1: FTS5 BM25.
    for (rank, id) in store
        .fts_candidates(query, min_trust, category, depth)?
        .iter()
        .enumerate()
    {
        bump(*id, rank + 1);
    }

    // Source 2: embed cosine (linear scan; skipped when no embedder or the
    // query embed fails).
    if let Some(embedder) = embedder {
        if let Ok(vecs) = embedder.embed(&[query]) {
            if let Some(qvec) = vecs.first() {
                let mut ranked: Vec<(f32, i64)> = Vec::new();
                for (id, blob) in store.scan_embeds(min_trust, category)? {
                    let v = decode_f32(&blob);
                    ranked.push((cosine(qvec, &v), id));
                }
                sort_desc(&mut ranked);
                for (rank, item) in ranked.iter().take(depth).enumerate() {
                    bump(item.1, rank + 1);
                }
            }
        }
    }

    // Source 3: HRR similarity. Very long queries can exceed the
    // superposition ceiling; then this source is skipped.
    if let Ok(q) = hrr::encode_text(query, hrr_dim) {
        let mut ranked: Vec<(f32, i64)> = Vec::new();
        for (id, _content, _trust, blob) in store.scan_hrr(min_trust, category)? {
            if let Ok(v) = PhaseVector::from_bytes(&blob) {
                let sim = hrr::similarity(&v, &q);
                ranked.push((sim, id));
            }
        }
        sort_desc(&mut ranked);
        for (rank, item) in ranked.iter().take(depth).enumerate() {
            bump(item.1, rank + 1);
        }
    }

    // Fuse: sort by summed RRF score, take limit.
    let mut ranked: Vec<(f32, i64)> = scores.into_iter().map(|(id, s)| (s, id)).collect();
    sort_desc(&mut ranked);
    ranked.truncate(opts.limit);

    let mut hits = Vec::with_capacity(ranked.len());
    for (score, id) in ranked {
        let (content, trust) = store
            .fact_content(id)?
            .ok_or_else(|| Error::NotFound(format!("fact {id} vanished mid-search")))?;
        hits.push(Hit {
            id,
            content: Fenced::wrap(&content),
            score,
            trust: trust as f32,
        });
    }
    Ok(hits)
}

/// Entity-anchored probe: rank facts by similarity to the entity's
/// role-bound vector (`bind(entity_atom, role_entity)`).
pub fn probe(
    store: &Store,
    entity: &str,
    hrr_dim: usize,
    opts: &SearchOptions,
) -> Result<Vec<Hit>> {
    let min_trust = opts.min_trust.unwrap_or(0.0) as f64;
    let category = opts.category.as_deref();
    let probe_vec = hrr::bind(
        &PhaseVector::encode_atom(entity, hrr_dim),
        &hrr::role_entity(hrr_dim),
    );

    let mut ranked: Vec<(f32, i64, String, f64)> = Vec::new();
    for (id, content, trust, blob) in store.scan_hrr(min_trust, category)? {
        if let Ok(v) = PhaseVector::from_bytes(&blob) {
            let sim = hrr::similarity(&v, &probe_vec);
            ranked.push((sim, id, content, trust));
        }
    }
    ranked.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal));
    ranked.truncate(opts.limit);

    let mut hits = Vec::with_capacity(ranked.len());
    for (score, id, content, trust) in ranked {
        hits.push(Hit {
            id,
            content: Fenced::wrap(&content),
            score,
            trust: trust as f32,
        });
    }
    Ok(hits)
}

/// Pairwise HRR similarity among facts sharing `entity`, bounded by
/// `budget_ms` (wall clock; `truncated` when the budget expired mid-scan).
/// Pairs are ordered strongest-first so truncation drops the weakest
/// candidates.
pub fn contradict(store: &Store, entity: &str, budget_ms: u64) -> Result<ContradictResult> {
    let facts = store.facts_for_entity(entity)?;
    let mut pairs = Vec::new();
    for i in 0..facts.len() {
        for j in i + 1..facts.len() {
            let (a_id, a_blob) = &facts[i];
            let (b_id, b_blob) = &facts[j];
            let sim = match (
                PhaseVector::from_bytes(a_blob),
                PhaseVector::from_bytes(b_blob),
            ) {
                (Ok(a), Ok(b)) => hrr::similarity(&a, &b),
                _ => 0.0,
            };
            pairs.push(ContradictPair {
                a: *a_id,
                b: *b_id,
                similarity: sim,
            });
        }
    }
    pairs.sort_by(|a, b| {
        b.similarity
            .partial_cmp(&a.similarity)
            .unwrap_or(Ordering::Equal)
    });

    let start = Instant::now();
    let mut out = Vec::new();
    let mut truncated = false;
    for (idx, pair) in pairs.iter().enumerate() {
        if idx > 0 && start.elapsed().as_millis() as u64 >= budget_ms {
            truncated = true;
            break;
        }
        out.push(pair.clone());
    }
    Ok(ContradictResult {
        pairs: out,
        truncated,
    })
}
