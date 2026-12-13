//! Heading-anchored section paging (`<id>#<heading-slug>`) and cross-link
//! scanning.
//!
//! H2 headings (`## `) outside fenced code blocks (` ``` ` / `~~~` at column 0)
//! are addressed by GitHub-style kebab-case slugs so agents can read a single
//! section of a playbook or rule note instead of loading the entire file.

use crate::error::{NoteError, NoteResult};
use crate::grammar;
use crate::log::section_starts;
use std::collections::{HashMap, HashSet};

/// One H2 (`## `) section parsed from a note body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section<'a> {
    pub slug: String,
    pub heading: String,
    pub slice: &'a str,
    /// 1-based line number of the `## ` line inside `body`.
    pub start_line: usize,
    /// Number of lines in `slice` (from `## ` through the last non-trailing-LF line).
    pub line_count: usize,
}

/// A `<id>#<slug>` cross-link discovered in a note body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrossLink {
    /// 1-based line number inside `body`.
    pub line: usize,
    pub note_id: String,
    pub slug: String,
    /// True when written with an explicit `relatum:` prefix (`relatum:<id>#<slug>`).
    pub explicit_relatum: bool,
}

/// Split `<id>#<slug>` on the first `#`. Call `stamp::split_pinned` first so
/// `<id>#<slug>@<stamp>` splits cleanly into `("<id>#<slug>", Some("<stamp>"))`
/// and then `("<id>", Some("<slug>"))`.
pub fn split_anchor(text: &str) -> (&str, Option<&str>) {
    match text.split_once('#') {
        Some((id, slug)) => (id, Some(slug)),
        None => (text, None),
    }
}

/// Deterministic GitHub-style kebab-case slug from an H2 heading's text.
///
/// Strips optional trailing ATX `#` markers, lowercases, preserves Unicode
/// alphanumerics, maps whitespace / `-` / `_` to single collapsed `-`, drops
/// all other punctuation, and trims leading/trailing `-`.
pub fn slugify(heading: &str) -> String {
    let clean = heading.trim().trim_end_matches('#').trim();
    let mut out = String::with_capacity(clean.len());
    let mut prev_dash = false;
    for ch in clean.to_lowercase().chars() {
        if ch.is_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if (ch.is_whitespace() || ch == '-' || ch == '_') && !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// Parse every H2 (`## `) section in `body` (outside fenced code blocks),
/// disambiguating duplicate slugs in document order as `<slug>`, `<slug>-1`,
/// `<slug>-2`, etc.
pub fn parse_sections(body: &str) -> Vec<Section<'_>> {
    let starts = section_starts(body);
    let mut out = Vec::with_capacity(starts.len());
    let mut used: HashSet<String> = HashSet::new();
    let mut counts: HashMap<String, usize> = HashMap::new();

    for (idx, &start) in starts.iter().enumerate() {
        let end = starts.get(idx + 1).copied().unwrap_or(body.len());
        let raw_slice = &body[start..end];
        let heading_line = raw_slice
            .lines()
            .next()
            .unwrap_or("")
            .trim_end_matches('\r');
        let heading = heading_line
            .strip_prefix("## ")
            .unwrap_or(heading_line)
            .trim()
            .trim_end_matches('#')
            .trim()
            .to_string();
        let base = slugify(&heading);
        let slug = unique_slug(&base, &mut used, &mut counts);
        let slice = raw_slice.trim_end_matches('\n');
        let start_line = body[..start].bytes().filter(|&b| b == b'\n').count() + 1;
        let line_count = slice.lines().count();
        out.push(Section {
            slug,
            heading,
            slice,
            start_line,
            line_count,
        });
    }
    out
}

fn unique_slug(
    base: &str,
    used: &mut HashSet<String>,
    counts: &mut HashMap<String, usize>,
) -> String {
    let entry = counts.entry(base.to_string()).or_insert(0);
    if *entry == 0 && !used.contains(base) {
        *entry = 1;
        used.insert(base.to_string());
        return base.to_string();
    }
    let mut suffix = (*entry).max(1);
    loop {
        let candidate = if base.is_empty() {
            format!("{suffix}")
        } else {
            format!("{base}-{suffix}")
        };
        suffix += 1;
        if used.insert(candidate.clone()) {
            *entry = suffix;
            return candidate;
        }
    }
}

/// Extract the exact H2 section matching `slug` from `body`, returning the
/// matched section and every available slug in document order. Fails closed on
/// miss with every available slug listed.
pub fn extract<'a>(
    body: &'a str,
    note_id: &str,
    slug: &str,
) -> NoteResult<(Section<'a>, Vec<String>)> {
    let sections = parse_sections(body);
    let available: Vec<String> = sections.iter().map(|s| s.slug.clone()).collect();
    if let Some(found) = sections.into_iter().find(|s| s.slug == slug) {
        return Ok((found, available));
    }
    Err(NoteError::new(format!(
        "unknown section #{slug} in {note_id}; available: [{}]",
        available.join(", ")
    )))
}

/// Find the slug of the H2 section enclosing 1-based `line` in `body`, if any.
pub fn slug_at_line(body: &str, line: usize) -> Option<String> {
    let sections = parse_sections(body);
    sections
        .into_iter()
        .rev()
        .find(|section| section.start_line <= line)
        .map(|section| section.slug)
}

/// Scan `body` (outside fenced code blocks at column 0) for `<id>#<slug>`
/// cross-links. Rejects URLs (`http://...#frag`), file extensions (`a.rs#L1`),
/// and punctuation noise while capturing inline backticks, Markdown links,
/// parentheticals, and `relatum:<id>#<slug>` pointers.
pub fn cross_links(body: &str) -> Vec<CrossLink> {
    let mut links = Vec::new();
    let mut fence: Option<&str> = None;

    for (idx, raw_line) in body.lines().enumerate() {
        let line = raw_line.trim_end_matches('\r');
        let fence_mark = ["```", "~~~"]
            .into_iter()
            .find(|mark| line.starts_with(mark));
        match (fence, fence_mark) {
            (None, Some(mark)) => {
                fence = Some(mark);
                continue;
            }
            (Some(open), Some(mark)) if open == mark => {
                fence = None;
                continue;
            }
            (Some(_), _) => continue,
            (None, None) => {}
        }

        let bytes = line.as_bytes();
        let mut pos = 0;
        while pos < bytes.len() {
            if bytes[pos] != b'#' {
                pos += 1;
                continue;
            }
            // Walk left over valid note-id bytes: [a-z0-9_/-].
            let mut id_start = pos;
            while id_start > 0 && is_id_byte(bytes[id_start - 1]) {
                id_start -= 1;
            }
            // Walk right over valid slug bytes: [a-z0-9_-].
            let mut slug_end = pos + 1;
            while slug_end < bytes.len() && is_slug_byte(bytes[slug_end]) {
                slug_end += 1;
            }

            let id = &line[id_start..pos];
            let slug = &line[pos + 1..slug_end];
            if !id.is_empty() && !slug.is_empty() && grammar::valid_id(id) {
                if let Some(explicit_relatum) = valid_left_boundary(line, id_start) {
                    // Reject trailing '.' right after slug only if it looks like a file extension
                    // inside a path? No, '.' ends sentences; check right boundary is clean.
                    if valid_right_boundary(bytes, slug_end) {
                        links.push(CrossLink {
                            line: idx + 1,
                            note_id: id.to_string(),
                            slug: slug.to_string(),
                            explicit_relatum,
                        });
                    }
                }
            }
            pos = slug_end.max(pos + 1);
        }
    }
    links
}

fn is_id_byte(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-' || b == b'/'
}

fn is_slug_byte(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'
}

/// Returns `Some(explicit_relatum)` if the prefix before `id_start` is a clean
/// boundary (not part of a URL, domain/extension, uppercase token, or another
/// tool prefix).
fn valid_left_boundary(line: &str, id_start: usize) -> Option<bool> {
    if id_start == 0 {
        return Some(false);
    }
    let prefix = &line[..id_start];
    let prev = prefix.chars().next_back()?;
    if prev == ':' {
        let before_colon = &prefix[..prefix.len() - 1];
        if let Some(before_tool) = before_colon.strip_suffix("relatum") {
            let clean = before_tool
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '-');
            if clean {
                return Some(true);
            }
        }
        return None;
    }
    if prev.is_whitespace() || matches!(prev, '`' | '(' | '[' | '<' | '"' | '\'' | ',' | ';') {
        return Some(false);
    }
    None
}

fn valid_right_boundary(bytes: &[u8], slug_end: usize) -> bool {
    if slug_end >= bytes.len() {
        return true;
    }
    let next = bytes[slug_end];
    next.is_ascii_whitespace()
        || matches!(
            next,
            b'`' | b')'
                | b']'
                | b'>'
                | b'"'
                | b'\''
                | b','
                | b';'
                | b'.'
                | b':'
                | b'?'
                | b'!'
                | b'@'
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_matches_contract_6_rules() {
        assert_eq!(
            slugify("Error Handling & Retries"),
            "error-handling-retries"
        );
        assert_eq!(slugify("  C++ API (v2) ### "), "c-api-v2");
        assert_eq!(slugify("foo__bar -- baz!"), "foo-bar-baz");
        assert_eq!(slugify("---Leading & Trailing---"), "leading-trailing");
        assert_eq!(slugify("Rust 2024: Async/Await"), "rust-2024-asyncawait");
    }

    #[test]
    fn duplicate_headings_disambiguate_deterministically() {
        let body = "## Setup\na\n## Setup\nb\n## Setup\nc\n";
        let secs = parse_sections(body);
        let slugs: Vec<&str> = secs.iter().map(|s| s.slug.as_str()).collect();
        assert_eq!(slugs, ["setup", "setup-1", "setup-2"]);
        assert_eq!(secs[1].slice, "## Setup\nb");
    }

    #[test]
    fn extract_skips_fenced_headings_and_fails_closed_with_available() {
        let body =
            "Preamble.\n\n## Alpha One\nline 1\n```\n## Not A Section\n```\n## Beta Two\nline 2\n";
        let (sec, avail) = extract(body, "_shared/guide", "beta-two").unwrap();
        assert_eq!(sec.slug, "beta-two");
        assert_eq!(sec.slice, "## Beta Two\nline 2");
        assert_eq!(avail, ["alpha-one", "beta-two"]);

        let err = extract(body, "_shared/guide", "missing").unwrap_err();
        assert_eq!(
            err.message,
            "unknown section #missing in _shared/guide; available: [alpha-one, beta-two]"
        );
    }

    #[test]
    fn cross_links_extracts_valid_refs_and_skips_urls_and_code() {
        let body = "\
See `_shared/rust-rules#error-handling` and [retry](net/retry#backoff-policy).
Also relatum:_shared/kernel#invariants@sha256-c1:0000.
Ignore https://example.com/path#anchor and src/main.rs#L10 and #local.
```
_shared/inside-code#ignored
```
";
        let links = cross_links(body);
        assert_eq!(links.len(), 3, "{links:?}");
        assert_eq!(links[0].note_id, "_shared/rust-rules");
        assert_eq!(links[0].slug, "error-handling");
        assert!(!links[0].explicit_relatum);
        assert_eq!(links[1].note_id, "net/retry");
        assert_eq!(links[1].slug, "backoff-policy");
        assert_eq!(links[2].note_id, "_shared/kernel");
        assert_eq!(links[2].slug, "invariants");
        assert!(links[2].explicit_relatum);
    }
}
