//! HRR algebra tests (pure; no DB, no network).

use daemon_holographic::hrr::{self, PhaseVector};

// The algebra is dim-agnostic; 512 matches the production default
// (and keeps encode_text under the sqrt(dim) superposition ceiling).
const DIM: usize = 512;

#[test]
fn unbind_inverts_bind() {
    let x = PhaseVector::encode_atom("alice", DIM);
    let k = PhaseVector::encode_atom("key", DIM);
    let bound = hrr::bind(&x, &k);
    let recovered = hrr::unbind(&bound, &k);
    let sim = hrr::similarity(&recovered, &x);
    assert!(sim > 0.99, "expected ~1.0, got {sim}");
}

#[test]
fn bind_unbind_roundtrip_via_stored_fact() {
    // A stored fact bound with a probe key recovers via unbind exactly
    // (modular group arithmetic).
    let text_vec = hrr::encode_text("the blue vespa parked outside", DIM).unwrap();
    let probe_key = PhaseVector::encode_atom("probe-key", DIM);
    let stored = hrr::bind(&text_vec, &probe_key);
    let recovered = hrr::unbind(&stored, &probe_key);
    let sim = hrr::similarity(&recovered, &text_vec);
    assert!(sim > 0.99, "expected ~1.0, got {sim}");
}

#[test]
fn bundle_determinism() {
    // Bundling the same atoms twice yields identical vectors.
    let a = PhaseVector::encode_atom("alpha", DIM);
    let b = PhaseVector::encode_atom("beta", DIM);
    let m1 = hrr::bundle(&[a.clone(), b.clone()]).unwrap();
    let m2 = hrr::bundle(&[a.clone(), b.clone()]).unwrap();
    assert_eq!(m1.as_slice(), m2.as_slice());
    // Single-component bundle ≈ the component.
    let single = hrr::bundle(std::slice::from_ref(&a)).unwrap();
    assert!(hrr::similarity(&single, &a) > 0.99);
}

#[test]
fn truncated_blob_is_corrupt() {
    let v = PhaseVector::encode_atom("alice", DIM);
    let bytes = v.to_bytes();
    let truncated = &bytes[..bytes.len() - 4];
    assert!(matches!(
        PhaseVector::from_bytes(truncated),
        Err(daemon_holographic::Error::Corrupt(_))
    ));
    // Bad magic.
    let mut bad = bytes.clone();
    bad[0] = b'X';
    assert!(matches!(
        PhaseVector::from_bytes(&bad),
        Err(daemon_holographic::Error::Corrupt(_))
    ));
}

#[test]
fn over_bundle_limit_is_capacity() {
    let dim = 64;
    let limit = hrr::bundle_limit(dim); // 8 at dim 64
    let atoms: Vec<PhaseVector> = (0..=limit)
        .map(|i| PhaseVector::encode_atom(&format!("word{i}"), dim))
        .collect();
    assert!(matches!(
        hrr::bundle(&atoms),
        Err(daemon_holographic::Error::Capacity(_))
    ));
    // Exactly at the ceiling is fine.
    let ok = &atoms[..limit];
    assert!(hrr::bundle(ok).is_ok());
}
