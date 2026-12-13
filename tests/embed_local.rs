//! Local embedder test: gated on `HOLO_TEST_EMBED=1` because first use
//! downloads the model weights (~22 MB) to `./.fastembed_cache`.
//! Run with: `HOLO_TEST_EMBED=1 cargo test --test embed_local`.

#![cfg(feature = "local-embed")]

use daemon_holographic::{Embedder, LocalEmbedder};

#[test]
fn local_embedder_returns_384_dim_vectors() {
    if std::env::var("HOLO_TEST_EMBED").is_err() {
        eprintln!("skipping: set HOLO_TEST_EMBED=1 to run (downloads model on first use)");
        return;
    }
    let embedder = LocalEmbedder::new().expect("init (downloads model on first run)");
    assert_eq!(embedder.id().dim, 384);
    let vecs = embedder.embed(&["hello world", "goodbye moon"]).unwrap();
    assert_eq!(vecs.len(), 2);
    for v in &vecs {
        assert_eq!(v.len(), 384);
        assert!(v.iter().any(|x| *x != 0.0));
    }
}
