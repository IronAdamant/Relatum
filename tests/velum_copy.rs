//! The embedded Velum core subset (`src/velum/{compact,crypto,fence,health,json,json_parse,root,stamp,unicode*}.rs`)
//! is an unedited copy pinned by SHA-256 hash (`0.3.4`) and tested against the canonical
//! stamp conformance vectors in `tests/sigillum/vectors.json`.

use relatum::json::{self, Value};
use relatum::velum::crypto::sha256_hex;
use relatum::velum::stamp::{canonicalise, hash, verify, CanonError, Scheme, Stamp};
use std::fs;
use std::path::Path;

const EXPECTED_FILES: &[(&str, &str)] = &[
    (
        "compact.rs",
        "f921bdfe8708f3e95f95b5a8bdba7826728ecf39a0a60de7ac1661aedf40e82e",
    ),
    (
        "crypto.rs",
        "2a776531d786a0f01cc657cc6020f3a1a9c5aa1c97a8e419c0086e1bf50cebfd",
    ),
    (
        "fence.rs",
        "5f716962f4a8f111ddd35b6e10eb8d26076fd4e54d65d8a9e33ad3ff20b26be0",
    ),
    (
        "health.rs",
        "77e2f54b859266d7f2dec6a0576b89588ba65de3236a8052f1c736e8336158cf",
    ),
    (
        "json.rs",
        "4e130db194726393f9d8ff383b94ba596b7052b6535a1e75c4088bc22fd7c0be",
    ),
    (
        "json_parse.rs",
        "c514d82dc0007cb31761d68683a041f3c139bb2e2612b581a46e8d6a56d3e989",
    ),
    (
        "root.rs",
        "68f079699ed93cf8ae4d88c301e2e746e990a2aaf5822d8ab472df74dfcb7005",
    ),
    (
        "stamp.rs",
        "2b7ff88d44fb8e6e6cfd7fd8478450de62f144c77416a38579dc011e459f29f6",
    ),
    (
        "unicode.rs",
        "d1898f8403b8d3fa9f1ea9cc049f61f86ee99dd29e8d52d1f62d1c5c5049e815",
    ),
    (
        "unicode_nfkc.rs",
        "bbbab19ecbabc908fa1a14d63a732968b9b41740872dec8015cdf70bf0330060",
    ),
    (
        "unicode_tables.rs",
        "77d6c0e0b3ec48f219a4e5c9398e09ee5c5d21e24052bc5adeafb2e722f3738e",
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
