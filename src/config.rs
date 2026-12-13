//! Configuration. [`Config::from_env`] is the only place `.env` is read;
//! library callers use [`Config::defaults`].

use std::path::PathBuf;

/// Built-in local model selection (feature `local-embed`).
#[derive(Clone, Copy, Debug)]
pub enum EmbeddingModelKind {
    /// fastembed `all-MiniLM-L6-v2`, 384-dim.
    AllMiniLML6V2,
}

#[derive(Clone)]
pub enum EmbedConfig {
    /// Built-in fastembed MiniLM (default when feature `local-embed` is on;
    /// degrades to [`EmbedConfig::Disabled`] when the feature is off).
    Local { model: EmbeddingModelKind },
    /// OpenAI-compatible HTTP embedder (`.env`: all four `HOLO_EMBED_*`
    /// keys set).
    External {
        base_url: String,
        api_key: String,
        model: String,
        dim: usize,
    },
    /// No embedder: HRR-only ingestion and retrieval.
    Disabled,
}

pub struct Config {
    pub db_path: PathBuf,
    /// HRR phase-vector dimension (default 512).
    pub hrr_dim: usize,
    /// Default wall-clock budget (ms) for contradiction scans.
    pub bank_scan_budget_ms: u64,
    /// Default trust floor applied in SQL WHERE (default 0.0).
    pub min_trust: f32,
    pub embed: EmbedConfig,
}

impl Config {
    pub fn defaults(db_path: impl Into<PathBuf>) -> Self {
        Self {
            db_path: db_path.into(),
            hrr_dim: 512,
            bank_scan_budget_ms: 50,
            min_trust: 0.0,
            embed: default_embed(),
        }
    }

    /// Reads `.env` (if present) then `HOLO_EMBED_*` env vars. All four keys
    /// set (non-empty) activates [`EmbedConfig::External`]; otherwise the
    /// default embedder applies.
    pub fn from_env(db_path: impl Into<PathBuf>) -> Self {
        let _ = dotenvy::from_filename(".env");
        let get = |key: &str| std::env::var(key).ok().filter(|v| !v.trim().is_empty());
        let embed = match (
            get("HOLO_EMBED_BASE_URL"),
            get("HOLO_EMBED_API_KEY"),
            get("HOLO_EMBED_MODEL"),
            get("HOLO_EMBED_DIM"),
        ) {
            (Some(base_url), Some(api_key), Some(model), Some(dim)) => match dim.parse::<usize>() {
                Ok(dim) => EmbedConfig::External {
                    base_url,
                    api_key,
                    model,
                    dim,
                },
                Err(_) => default_embed(),
            },
            _ => default_embed(),
        };
        Self {
            db_path: db_path.into(),
            hrr_dim: 512,
            bank_scan_budget_ms: 50,
            min_trust: 0.0,
            embed,
        }
    }
}

fn default_embed() -> EmbedConfig {
    #[cfg(feature = "local-embed")]
    {
        EmbedConfig::Local {
            model: EmbeddingModelKind::AllMiniLML6V2,
        }
    }
    #[cfg(not(feature = "local-embed"))]
    {
        EmbedConfig::Disabled
    }
}
