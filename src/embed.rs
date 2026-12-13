//! Embedder backends: built-in fastembed MiniLM (feature `local-embed`),
//! external OpenAI-compatible HTTP, or disabled.
//!
//! HRR (complex phase vectors) and MiniLM (real f32) are different vector
//! spaces — they are never cosine-compared across each other; retrieval
//! fuses per-source rank lists instead (see [`crate::retrieve`]).

use serde::Deserialize;

use crate::error::{Error, Result};

#[derive(Clone, Debug)]
pub struct EmbeddingId {
    pub model: String,
    pub dim: usize,
}

pub trait Embedder: Send + Sync {
    fn id(&self) -> EmbeddingId;
    fn embed(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>>;
}

/// Built-in embedder (feature `local-embed`): fastembed's pure-Rust candle
/// backend running `all-MiniLM-L6-v2` (384-dim). The ONNX/ort path needs
/// prebuilt binaries per platform; the candle backend is plain Rust and
/// compiles anywhere. Model weights download to `./.fastembed_cache` on
/// first use (override: `FASTEMBED_CACHE_DIR`).
#[cfg(feature = "local-embed")]
pub struct LocalEmbedder {
    model: fastembed::BertTextEmbedding,
}

#[cfg(feature = "local-embed")]
impl LocalEmbedder {
    /// Load the MiniLM checkpoint. First use downloads the weights (network
    /// required once; cached in `./.fastembed_cache`).
    pub fn new() -> Result<Self> {
        use candle_core::{DType, Device};
        let model = fastembed::BertTextEmbedding::from_hf(
            "sentence-transformers/all-MiniLM-L6-v2",
            &Device::Cpu,
            DType::F32,
            512,
        )
        .map_err(|e| {
            Error::Embed(format!(
                "fastembed init failed: {e} (model downloads to ./.fastembed_cache on first use; set FASTEMBED_CACHE_DIR to relocate)"
            ))
        })?;
        Ok(Self { model })
    }
}

#[cfg(feature = "local-embed")]
impl Embedder for LocalEmbedder {
    fn id(&self) -> EmbeddingId {
        EmbeddingId {
            model: "fastembed:all-MiniLM-L6-v2".to_string(),
            dim: 384,
        }
    }

    fn embed(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>> {
        self.model
            .embed(texts)
            .map_err(|e| Error::Embed(format!("fastembed embed: {e}")))
    }
}

/// OpenAI-compatible `/embeddings` HTTP embedder. Batch size 64; failures
/// become [`Error::Embed`] (never panics).
pub struct ExternalEmbedder {
    base_url: String,
    api_key: String,
    model: String,
    dim: usize,
    agent: ureq::Agent,
}

impl ExternalEmbedder {
    pub fn new(base_url: &str, api_key: &str, model: &str, dim: usize) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key: api_key.to_string(),
            model: model.to_string(),
            dim,
            agent: ureq::agent(),
        }
    }
}

#[derive(Deserialize)]
struct EmbedResponse {
    data: Vec<EmbeddingItem>,
}

#[derive(Deserialize)]
struct EmbeddingItem {
    embedding: Vec<f32>,
}

impl Embedder for ExternalEmbedder {
    fn id(&self) -> EmbeddingId {
        EmbeddingId {
            model: format!("external:{}", self.model),
            dim: self.dim,
        }
    }

    fn embed(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>> {
        let mut out = Vec::with_capacity(texts.len());
        for batch in texts.chunks(64) {
            let body = serde_json::json!({ "model": self.model, "input": batch });
            let resp = self
                .agent
                .post(&format!("{}/embeddings", self.base_url))
                .set("Content-Type", "application/json")
                .set("Authorization", &format!("Bearer {}", self.api_key))
                .send_bytes(body.to_string().as_bytes())
                .map_err(|e| Error::Embed(format!("embed request failed: {e}")))?;
            let text = resp
                .into_string()
                .map_err(|e| Error::Embed(format!("embed response read: {e}")))?;
            let parsed: EmbedResponse = serde_json::from_str(&text)
                .map_err(|e| Error::Embed(format!("embed response parse: {e}")))?;
            out.extend(parsed.data.into_iter().map(|item| item.embedding));
        }
        Ok(out)
    }
}

/// Stand-in for [`EmbedConfig::Disabled`](crate::EmbedConfig::Disabled);
/// `id()` is `{"none", 0}` and `embed` yields no vectors.
pub struct NullEmbedder;

impl Embedder for NullEmbedder {
    fn id(&self) -> EmbeddingId {
        EmbeddingId {
            model: "none".to_string(),
            dim: 0,
        }
    }

    fn embed(&self, _texts: &[&str]) -> Result<Vec<Vec<f32>>> {
        Ok(Vec::new())
    }
}
