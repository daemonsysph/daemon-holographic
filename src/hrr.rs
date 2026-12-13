//! Holographic Reduced Representations: phase-vector algebra over u16-quantized
//! phases (0..=65535 mapping to [0, 2π)).
//!
//! Quantization keeps a 512-dim vector at ~1 KiB instead of 4 KiB f32, with a
//! `HRR1` magic + dim header validated on decode ([`PhaseVector::from_bytes`]).
//!
//! # Algebra
//! - [`bind`] — modular phase addition (superposition binding)
//! - [`unbind`] — modular phase subtraction (probe extraction)
//! - [`bundle`] — circular mean (superposition of several vectors)
//! - [`similarity`] — mean cosine of phase differences, [-1, 1]
//!
//! # Aliasing control
//! Bigram terms bind to a dedicated role atom ([`role_bigram`]) so they don't
//! alias unigrams inside one bundle. Entity terms bind to [`role_entity`];
//! entity probes are `bind(entity_atom, role_entity)` computed at query time.
//!
//! # v1 limits
//! Superposition ceiling: [`bundle`] refuses more than `sqrt(dim)` vectors
//! (22 at dim 512). Query-time bundling only; nothing bank-like is persisted.

use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

pub const MAGIC: [u8; 4] = *b"HRR1";
const TWO_PI: f64 = std::f64::consts::PI * 2.0;
/// u16 phases -> radians.
const SCALE: f64 = 65536.0 / TWO_PI;

/// Superposition ceiling: bundling more than `sqrt(dim)` vectors degrades
/// retrieval badly. Enforced in [`bundle`].
pub fn bundle_limit(dim: usize) -> usize {
    (dim as f64).sqrt() as usize
}

#[derive(Clone)]
pub struct PhaseVector(Box<[u16]>);

impl PhaseVector {
    pub fn dim(&self) -> usize {
        self.0.len()
    }

    pub fn as_slice(&self) -> &[u16] {
        &self.0
    }

    /// Serialize: `HRR1` magic + dim (u32 LE) + phases (u16 LE each).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + self.0.len() * 2);
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&(self.0.len() as u32).to_le_bytes());
        for v in self.0.iter() {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    }

    /// Deserialize with header validation: bad magic or wrong length is
    /// [`Error::Corrupt`], never a panic or a garbage vector.
    pub fn from_bytes(bytes: &[u8]) -> Result<PhaseVector> {
        if bytes.len() < 8 || bytes[..4] != MAGIC {
            return Err(Error::Corrupt("bad magic (expected HRR1)".into()));
        }
        let dim = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
        if dim == 0 || bytes.len() != 8 + dim * 2 {
            return Err(Error::Corrupt(format!(
                "length mismatch (header dim {dim})"
            )));
        }
        let mut phases = Vec::with_capacity(dim);
        for chunk in bytes[8..].as_chunks::<2>().0 {
            phases.push(u16::from_le_bytes([chunk[0], chunk[1]]));
        }
        Ok(PhaseVector(phases.into_boxed_slice()))
    }

    /// Deterministic per-word phase vector from sha256 counter blocks:
    /// each 32-byte digest yields 16 u16 LE phases. No embedder needed.
    pub fn encode_atom(word: &str, dim: usize) -> PhaseVector {
        let mut out = Vec::with_capacity(dim);
        let mut counter: u32 = 0;
        while out.len() < dim {
            let mut h = Sha256::new();
            h.update(word.as_bytes());
            h.update(b":");
            h.update(counter.to_le_bytes());
            let digest = h.finalize();
            for chunk in digest.as_chunks::<2>().0 {
                if out.len() == dim {
                    break;
                }
                out.push(u16::from_le_bytes([chunk[0], chunk[1]]));
            }
            counter += 1;
        }
        PhaseVector(out.into_boxed_slice())
    }
}

/// Element-wise `(a + b) mod 65536`. Panics on dimension mismatch.
pub fn bind(a: &PhaseVector, b: &PhaseVector) -> PhaseVector {
    assert_eq!(a.dim(), b.dim(), "hrr::bind: dimension mismatch");
    PhaseVector(
        a.as_slice()
            .iter()
            .zip(b.as_slice())
            .map(|(x, y)| x.wrapping_add(*y))
            .collect::<Vec<_>>()
            .into_boxed_slice(),
    )
}

/// Element-wise `(a - b) mod 65536`. Panics on dimension mismatch.
pub fn unbind(a: &PhaseVector, b: &PhaseVector) -> PhaseVector {
    assert_eq!(a.dim(), b.dim(), "hrr::unbind: dimension mismatch");
    PhaseVector(
        a.as_slice()
            .iter()
            .zip(b.as_slice())
            .map(|(x, y)| x.wrapping_sub(*y))
            .collect::<Vec<_>>()
            .into_boxed_slice(),
    )
}

/// Circular mean of phases (superposition). Errors [`Error::Capacity`] when
/// `vectors.len() > bundle_limit(dim)` — the documented v1 superposition
/// ceiling (22 components at dim 512).
pub fn bundle(vectors: &[PhaseVector]) -> Result<PhaseVector> {
    let first = vectors
        .first()
        .ok_or_else(|| Error::Capacity("cannot bundle zero vectors".into()))?;
    let dim = first.dim();
    if vectors.len() > bundle_limit(dim) {
        return Err(Error::Capacity(format!(
            "{} vectors exceeds superposition ceiling {} for dim {}",
            vectors.len(),
            bundle_limit(dim),
            dim
        )));
    }
    let mut cos = vec![0f64; dim];
    let mut sin = vec![0f64; dim];
    for v in vectors {
        assert_eq!(v.dim(), dim, "hrr::bundle: dimension mismatch");
        for (i, p) in v.as_slice().iter().enumerate() {
            let theta = *p as f64 / SCALE;
            cos[i] += theta.cos();
            sin[i] += theta.sin();
        }
    }
    let mut out = vec![0u16; dim];
    for (i, o) in out.iter_mut().enumerate() {
        let angle = sin[i].atan2(cos[i]);
        let mut phase = (angle * SCALE).round() as i64;
        phase = phase.rem_euclid(65536);
        *o = phase as u16;
    }
    Ok(PhaseVector(out.into_boxed_slice()))
}

/// Mean cosine of phase differences, [-1, 1]. Dimension mismatch yields 0.0
/// (documented; callers scanning heterogeneous stores skip such rows).
pub fn similarity(a: &PhaseVector, b: &PhaseVector) -> f32 {
    if a.dim() != b.dim() {
        return 0.0;
    }
    let dim = a.dim();
    if dim == 0 {
        return 0.0;
    }
    let mut sum = 0f64;
    for (x, y) in a.as_slice().iter().zip(b.as_slice()) {
        let theta = (*x as f64 - *y as f64) / SCALE;
        sum += theta.cos();
    }
    (sum / dim as f64) as f32
}

/// Role atom for entity terms: fact vectors carry `bind(entity_atom,
/// role_entity(dim))`; probes are built the same way at query time.
pub fn role_entity(dim: usize) -> PhaseVector {
    PhaseVector::encode_atom("__hrr_role_entity__", dim)
}

/// Role atom for bigram terms: bigram atoms bind to it so they don't alias
/// unigrams inside one bundle.
pub fn role_bigram(dim: usize) -> PhaseVector {
    PhaseVector::encode_atom("__hrr_role_bigram__", dim)
}

/// Bundle of unigram atoms + bigram atoms each bound to the bigram role atom.
/// Requires at least one token; errors [`Error::Capacity`] past the ceiling.
pub fn encode_text(text: &str, dim: usize) -> Result<PhaseVector> {
    let tokens = crate::tokenize::tokenize(text);
    if tokens.is_empty() {
        return Err(Error::Capacity("text has no tokens to bundle".into()));
    }
    let role = role_bigram(dim);
    let mut parts: Vec<PhaseVector> = tokens
        .iter()
        .map(|t| PhaseVector::encode_atom(t, dim))
        .collect();
    for bg in crate::tokenize::bigrams(&tokens) {
        parts.push(bind(&PhaseVector::encode_atom(&bg, dim), &role));
    }
    bundle(&parts)
}

/// Fact vector: one flat bundle of unigram atoms, bigram atoms bound to the
/// bigram role atom, and entity terms bound to the entity role atom.
pub fn encode_fact(content: &str, entities: &[String], dim: usize) -> Result<PhaseVector> {
    let tokens = crate::tokenize::tokenize(content);
    if tokens.is_empty() {
        return Err(Error::Capacity("text has no tokens to bundle".into()));
    }
    let role_bigram = role_bigram(dim);
    let role_entity = role_entity(dim);
    let mut parts: Vec<PhaseVector> = tokens
        .iter()
        .map(|t| PhaseVector::encode_atom(t, dim))
        .collect();
    for bg in crate::tokenize::bigrams(&tokens) {
        parts.push(bind(&PhaseVector::encode_atom(&bg, dim), &role_bigram));
    }
    for e in entities {
        parts.push(bind(&PhaseVector::encode_atom(e, dim), &role_entity));
    }
    bundle(&parts)
}
