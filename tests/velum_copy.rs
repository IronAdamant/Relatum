//! The embedded Velum core subset (`src/velum/crypto.rs`, `src/velum/stamp.rs`)
//! is an unedited copy pinned by SHA-256 hash and tested against the canonical
//! stamp conformance vectors in `tests/sigillum/vectors.json`.

use relatum::json::{self, Value};
use relatum::velum::crypto::sha256_hex;
use relatum::velum::stamp::{canonicalise, hash, verify, CanonError, Scheme, Stamp};
use std::fs;
use std::path::Path;

const EXPECTED_FILES: &[(&str, &str)] = &[
    (
        "crypto.rs",
        "2a776531d786a0f01cc657cc6020f3a1a9c5aa1c97a8e419c0086e1bf50cebfd",
    ),
    (
        "stamp.rs",
        "ba9ebcf492419381b73f6507bf029915f8c47984eaaf0e8bc5d28bfcd9b5ec65",
    ),
];

fn normalize_crlf(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

#[test]
fn velum_subset_matches_pinned_hashes() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/velum");
    for &(name, expected) in EXPECTED_FILES {
        let raw = fs::read(dir.join(name)).unwrap_or_else(|e| panic!("read {name}: {e}"));
        let actual = sha256_hex(&normalize_crlf(&raw));
        assert_eq!(
            actual, expected,
            "src/velum/{name} drifted from pinned Velum release"
        );
    }
}

fn unhex(h: &str) -> Vec<u8> {
    (0..h.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn every_conformance_vector_passes() {
    let doc = json::parse(include_str!("sigillum/vectors.json")).unwrap();
    let cases = doc.get("cases").and_then(Value::as_array).unwrap();
    assert!(cases.len() >= 30, "{} cases", cases.len());
    let field = |c: &Value, k: &str| c.get(k).and_then(Value::as_str).map(str::to_string);
    let mut checked = 0;
    for c in cases {
        let name = field(c, "name").unwrap();
        let scheme = Scheme::from_name(&field(c, "scheme").unwrap()).unwrap();
        let input = match (field(c, "input"), field(c, "input_hex")) {
            (Some(text), None) => text.into_bytes(),
            (None, Some(hex)) => unhex(&hex),
            _ => panic!("{name}: needs input or input_hex"),
        };
        if let Some(err) = field(c, "error") {
            assert_eq!(err, "not-utf8", "{name}");
            assert!(
                matches!(
                    canonicalise(&input, scheme),
                    Err(CanonError::NotUtf8 { .. })
                ),
                "{name}"
            );
            checked += 1;
            continue;
        }
        if let Some(canonical) = field(c, "canonical") {
            assert_eq!(
                canonicalise(&input, scheme).unwrap(),
                canonical.as_bytes(),
                "{name}"
            );
        }
        let want = field(c, "stamp").unwrap();
        let stamp = Stamp::parse(&want).unwrap();
        assert_eq!(hash(&input, scheme).unwrap(), stamp, "{name}");
        assert_eq!(hash(&input, scheme).unwrap().to_string(), want, "{name}");
        assert!(verify(&input, &stamp).unwrap().matches, "{name}");
        checked += 1;
    }
    assert_eq!(checked, cases.len());
}
