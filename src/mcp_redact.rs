//! High-confidence secret redaction for MCP read outputs and check diagnostics
//! (`C1-RT-12`, `C2-RT-11`).
//!
//! Pure `std`, O(N) linear scan, idempotent, and JSON-safe. Projects input
//! through an invisible-character-stripped view (`velum::unicode::is_invisible`,
//! Unicode 15.1.0) and maps matched spans back to exact original UTF-8 byte
//! offsets so zero-width / bidi split secrets (`AKIA\u200B...`, `ghp_\u200B...`,
//! `sk-proj-\u200B...`, etc.), `\u0040`/`\u003a`-escaped URL credentials, and
//! complete or truncated PEM private keys are redacted cleanly.

use crate::json::Value;
use crate::mcp_redact_pem::scan_pem_spans;
use crate::mcp_redact_url::match_url_credentials;
use crate::velum::unicode::is_invisible;

const MAX_SETTLE_ROUNDS: usize = 4;

const AWS_KEY_PREFIXES: &[&[u8; 4]] = &[
    b"AKIA", b"ASIA", b"ABIA", b"ACCA", b"AGPA", b"AIDA", b"AIPA", b"ANPA", b"ANVA", b"APKA",
    b"AROA", b"ASCA",
];

/// Recursively redact high-confidence secrets in every string within `value`.
pub fn redact_value(value: Value) -> Value {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) => value,
        Value::String(text) => Value::String(redact_secrets(&text)),
        Value::Array(items) => Value::Array(items.into_iter().map(redact_value).collect()),
        Value::Object(pairs) => Value::Object(
            pairs
                .into_iter()
                .map(|(k, v)| (redact_secrets(&k), redact_value(v)))
                .collect(),
        ),
    }
}

/// Invisible-stripped projection of `input` mapping clean byte spans back to
/// exact UTF-8 byte offsets in the original string.
enum CleanView<'a> {
    Borrowed(&'a str),
    Stripped {
        text: String,
        orig_byte_of: Vec<usize>,
    },
}

impl<'a> CleanView<'a> {
    fn build(input: &'a str) -> Self {
        let has_invisible = if input.is_ascii() {
            input
                .bytes()
                .any(|b| (b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r')) || b == 0x7F)
        } else {
            input.chars().any(is_invisible)
        };
        if !has_invisible {
            return CleanView::Borrowed(input);
        }
        let mut text = String::with_capacity(input.len());
        let mut orig_byte_of = Vec::with_capacity(input.len());
        for (byte_idx, ch) in input.char_indices() {
            if !is_invisible(ch) {
                text.push(ch);
                for k in 0..ch.len_utf8() {
                    orig_byte_of.push(byte_idx + k);
                }
            }
        }
        CleanView::Stripped { text, orig_byte_of }
    }

    fn as_str(&self) -> &str {
        match self {
            CleanView::Borrowed(s) => s,
            CleanView::Stripped { text, .. } => text.as_str(),
        }
    }

    fn map_span(&self, start: usize, end: usize) -> (usize, usize) {
        match self {
            CleanView::Borrowed(_) => (start, end),
            CleanView::Stripped { orig_byte_of, .. } => {
                (orig_byte_of[start], orig_byte_of[end - 1] + 1)
            }
        }
    }
}

/// Redact high-confidence secrets in `input` (idempotent, linear time).
///
/// Covered high-confidence patterns (resilient to Unicode 15.1.0 invisible chars):
/// - PEM private keys (`-----BEGIN *PRIVATE KEY*-----` ... `-----END ...-----`,
///   including truncated/unclosed PEM blocks, partial footers, and escaped `\n`)
/// - GitHub tokens (`github_pat_`, `ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`)
/// - OpenAI & Anthropic API keys (`sk-proj-`, `sk-svcacct-`, `sk-admin-`,
///   `sk-None-`, `sk-ant-`, legacy `sk-`)
/// - AWS access keys & IAM unique IDs (`(AKIA|ASIA|ABIA|ACCA|...)[A-Z0-9]{16}`)
/// - HTTP `Bearer <token>` credentials
/// - Embedded URL credentials (`scheme://user:pass@host`, including `\u0040`/`\u003a`)
pub fn redact_secrets(input: &str) -> String {
    if input.len() < 10 {
        return input.to_string();
    }
    let Some(mut current) = redact_once(input) else {
        return input.to_string();
    };
    for _ in 1..MAX_SETTLE_ROUNDS {
        match redact_once(&current) {
            Some(next) if next != current => current = next,
            _ => break,
        }
    }
    current
}

fn redact_once(input: &str) -> Option<String> {
    let view = CleanView::build(input);
    let clean = view.as_str();
    if clean.len() < 10 {
        return None;
    }

    // Pass 1: PEM private keys (complete, escaped, or truncated).
    let pem_spans = scan_pem_spans(clean);
    // Pass 2: whole-secret tokens & URL credentials in gaps outside Pass 1 spans.
    let mut all_spans = pem_spans.clone();
    let bytes = clean.as_bytes();
    let mut gap_start = 0usize;
    for &(ps, pe, _) in &pem_spans {
        if gap_start < ps {
            scan_tokens_range(bytes, gap_start, ps, &mut all_spans);
        }
        gap_start = gap_start.max(pe);
    }
    if gap_start < bytes.len() {
        scan_tokens_range(bytes, gap_start, bytes.len(), &mut all_spans);
    }
    if all_spans.is_empty() {
        return None;
    }

    all_spans.sort_by_key(|&(start, end, _)| (start, end));
    let mut out = String::with_capacity(input.len() + all_spans.len() * 24);
    let mut cursor = 0usize;
    for (c_start, c_end, replacement) in all_spans {
        if c_start >= c_end {
            continue;
        }
        let (orig_start, orig_end) = view.map_span(c_start, c_end);
        if orig_start < cursor || orig_end > input.len() || orig_start >= orig_end {
            continue;
        }
        out.push_str(&input[cursor..orig_start]);
        out.push_str(replacement);
        cursor = orig_end;
    }
    if cursor == 0 {
        return None;
    }
    out.push_str(&input[cursor..]);
    Some(out)
}

fn scan_tokens_range(
    bytes: &[u8],
    start: usize,
    limit: usize,
    out: &mut Vec<(usize, usize, &'static str)>,
) {
    let mut i = start;
    while i < limit {
        let hit =
            match bytes[i] {
                b'g' => match_github_token(bytes, i, limit),
                b's' => match_sk_token(bytes, i, limit)
                    .or_else(|| match_url_credentials(bytes, i, limit)),
                b'A' => match_aws_key(bytes, i, limit)
                    .or_else(|| match_url_credentials(bytes, i, limit)),
                b'B' | b'b' => match_bearer_token(bytes, i, limit),
                b'h' | b'H' | b'p' | b'P' | b'm' | b'M' | b'r' | b'R' | b'a' | b'f' | b'F'
                | b'S' | b'w' | b'W' | b'l' | b'L' => match_url_credentials(bytes, i, limit),
                _ => None,
            };
        if let Some((s, e, repl, next_i)) = hit {
            out.push((s, e, repl));
            i = next_i.max(e);
        } else {
            i += 1;
        }
    }
}

fn is_left_ident_boundary(bytes: &[u8], i: usize) -> bool {
    i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_')
}

fn is_left_dash_boundary(bytes: &[u8], i: usize) -> bool {
    i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || matches!(bytes[i - 1], b'_' | b'-'))
}

fn is_right_ident_boundary(bytes: &[u8], end: usize, limit: usize) -> bool {
    end >= limit || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_')
}

fn scan_while(bytes: &[u8], mut i: usize, limit: usize, pred: fn(u8) -> bool) -> usize {
    while i < limit && pred(bytes[i]) {
        i += 1;
    }
    i
}

fn is_repeated_char(slice: &[u8]) -> bool {
    slice
        .first()
        .is_some_and(|&first| slice.iter().all(|&b| b == first))
}

fn is_alnum(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

fn is_alnum_under(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_b64url(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
}

fn is_bearer_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-')
}

fn match_aws_key(
    bytes: &[u8],
    i: usize,
    limit: usize,
) -> Option<(usize, usize, &'static str, usize)> {
    if !is_left_ident_boundary(bytes, i) || i + 20 > limit {
        return None;
    }
    let pfx = &bytes[i..i + 4];
    if !AWS_KEY_PREFIXES.iter().any(|p| p.as_slice() == pfx) {
        return None;
    }
    if !bytes[i + 4..i + 20]
        .iter()
        .all(|&b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        return None;
    }
    let end = i + 20;
    if !is_right_ident_boundary(bytes, end, limit) {
        return None;
    }
    Some((i, end, "[REDACTED:aws_access_key]", end))
}

fn match_github_token(
    bytes: &[u8],
    i: usize,
    limit: usize,
) -> Option<(usize, usize, &'static str, usize)> {
    if !is_left_ident_boundary(bytes, i) {
        return None;
    }
    let rest = &bytes[i..limit];
    let pfx_len = if rest.starts_with(b"github_pat_") {
        11
    } else if rest.starts_with(b"ghp_")
        || rest.starts_with(b"gho_")
        || rest.starts_with(b"ghu_")
        || rest.starts_with(b"ghs_")
        || rest.starts_with(b"ghr_")
    {
        4
    } else {
        return None;
    };
    let end = scan_while(bytes, i + pfx_len, limit, is_alnum_under);
    let body = &bytes[i + pfx_len..end];
    if body.len() < 16 || is_repeated_char(body) {
        return None;
    }
    Some((i, end, "[REDACTED:github_token]", end))
}

fn match_sk_token(
    bytes: &[u8],
    i: usize,
    limit: usize,
) -> Option<(usize, usize, &'static str, usize)> {
    if !is_left_dash_boundary(bytes, i) {
        return None;
    }
    let rest = &bytes[i..limit];
    if rest.starts_with(b"sk-ant-") {
        let end = scan_while(bytes, i + 7, limit, is_b64url);
        let body = &bytes[i + 7..end];
        if body.len() >= 16 && !is_repeated_char(body) {
            return Some((i, end, "[REDACTED:anthropic_key]", end));
        }
        return None;
    }
    for pfx in [
        &b"sk-proj-"[..],
        &b"sk-svcacct-"[..],
        &b"sk-admin-"[..],
        &b"sk-None-"[..],
    ] {
        if rest.starts_with(pfx) {
            let end = scan_while(bytes, i + pfx.len(), limit, is_b64url);
            let body = &bytes[i + pfx.len()..end];
            if body.len() >= 16 && !is_repeated_char(body) {
                return Some((i, end, "[REDACTED:openai_key]", end));
            }
            return None;
        }
    }
    if rest.starts_with(b"sk-") {
        let alnum_end = scan_while(bytes, i + 3, limit, is_alnum);
        let alnum_body = &bytes[i + 3..alnum_end];
        if alnum_body.len() >= 16
            && !is_repeated_char(alnum_body)
            && is_right_ident_boundary(bytes, alnum_end, limit)
            && bytes.get(alnum_end) != Some(&b'-')
        {
            return Some((i, alnum_end, "[REDACTED:openai_key]", alnum_end));
        }
        let wide_end = scan_while(bytes, i + 3, limit, is_b64url);
        let wide_body = &bytes[i + 3..wide_end];
        if wide_body.len() >= 20
            && !is_repeated_char(wide_body)
            && wide_body.iter().any(u8::is_ascii_digit)
        {
            return Some((i, wide_end, "[REDACTED:openai_key]", wide_end));
        }
    }
    None
}

fn match_bearer_token(
    bytes: &[u8],
    i: usize,
    limit: usize,
) -> Option<(usize, usize, &'static str, usize)> {
    if !is_left_ident_boundary(bytes, i) || i + 7 > limit {
        return None;
    }
    if !bytes[i..i + 6].eq_ignore_ascii_case(b"Bearer") {
        return None;
    }
    let mut k = i + 6;
    if !matches!(bytes.get(k), Some(b' ' | b'\t')) {
        return None;
    }
    while k < limit && matches!(bytes[k], b' ' | b'\t') {
        k += 1;
    }
    let tok_start = k;
    let tok_end = scan_while(bytes, tok_start, limit, is_bearer_char);
    let token = &bytes[tok_start..tok_end];
    if token.len() < 16 || is_repeated_char(token) {
        return None;
    }
    Some((tok_start, tok_end, "[REDACTED:bearer_token]", tok_end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_secrets_invisible_splits_url_escapes_and_truncated_pems() {
        let secret_note = concat!(
            "Tokens:\n",
            "- ghp_\u{200B}A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6\n",
            "- github_pat_11AAAAAA00000000000000_BBBBBBBBBBBBBBBBBBBB\n",
            "- sk-proj-\u{200B}AbCdEf1234567890_GhIjKlMnOpQrSt\n",
            "- sk-1234567890abcdef1234567890abcdef\n",
            "- AKIA\u{200B}9X8W7V6U5T4S3R2Z\n",
            "- ASIA\u{FEFF}0123456789ABCDEF\n",
            "- https://admin:SuperSecretPass99@internal.example.com/api\n",
            "- https://admin:UrlEscPass77\\u0040internal.example.com/api\n",
            "- https://admin\\u003aColonEsc88\\u0040internal.example.com/api\n",
            "-----BEGIN OPENSSH PRIVATE KEY-----\n",
            "TRUNCKEYBODY1234567890ABCDEF\n",
            "Normal prose preserved.\n",
        );
        let out = redact_secrets(secret_note);
        assert_eq!(redact_secrets(&out), out);
        for leak in [
            "A1b2C3d4",
            "github_pat_11",
            "AbCdEf1234567890",
            "sk-12345678",
            "9X8W7V6U5T4S3R2Z",
            "0123456789ABCDEF",
            "SuperSecretPass99",
            "UrlEscPass77",
            "ColonEsc88",
            "TRUNCKEYBODY1234567890ABCDEF",
        ] {
            assert!(!out.contains(leak), "leaked {leak}: {out}");
        }
        assert!(out.contains("[REDACTED:github_token]"));
        assert!(out.contains("[REDACTED:openai_key]"));
        assert!(out.contains("[REDACTED:aws_access_key]"));
        assert!(out.contains("https://[REDACTED:url_credentials]@internal.example.com/api"));
        assert!(out.contains("https://[REDACTED:url_credentials]\\u0040internal.example.com/api"));
        assert!(out.contains("[REDACTED:pem_private_key]"));
        assert!(out.contains("Normal prose preserved."));

        let normal = "Decision: keep sha256-c1:0123456789abcdef and https://docs.example.com/guide";
        assert_eq!(redact_secrets(normal), normal);
    }
}
