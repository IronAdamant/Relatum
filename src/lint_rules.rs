//! Section 2 hygiene lints for `relatum check` / `relatum_check`:
//! - Frontmatter validation for `use_for`, `do_not_use_for`, `route_to`, `immutable`
//! - `<25`-line playbook H2 section cohesion warning (`2.6.1`)
//! - 100% `<id>#<slug>` cross-link resolution error check (`2.6.1`)
//! - Cross-note 8-gram word Jaccard overlap (`>= 0.05`) between `_shared/*` and task scopes (`2.6.2`)
//! - `>400`-char non-table prose mega-line warning (`2.6.2`)
//! - `max_fixed_rule_bytes` brief-floor budget warning via `.budget` or env (`2.6.2`)
//! - Optional `.glossary` retired-synonym ban with exact `id:line` (`2.6.2`)
//! - Optional `<note>.md.sig` detached-signature verification on `immutable: true` notes (`2.6.2`)

use crate::grammar::LOG_KIND;
use crate::lint::{Issue, Severity};
use crate::meta::{self, MetaVal, Note};
use crate::ops;
use crate::section;
use crate::sig;
use crate::store;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Minimum H2 section length (lines) on non-log playbook/rule notes.
pub const MIN_SECTION_LINES: usize = 25;
/// Maximum prose line length (characters) outside code fences and tables.
pub const MAX_PROSE_LINE_CHARS: usize = 400;
/// Word n-gram width for 3NF duplication detection.
pub const JACCARD_NGRAM: usize = 8;
/// Jaccard similarity threshold flagging `_shared/*` copy-paste into task scopes.
pub const JACCARD_THRESHOLD: f64 = 0.05;

pub const BUDGET_FILE: &str = ".budget";
pub const GLOSSARY_FILE: &str = ".glossary";

/// A loaded note passed from `lint::lint` to store-wide hygiene checks.
pub struct LoadedNote {
    pub id: String,
    pub path: PathBuf,
    pub text: String,
    pub note: Note,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlossaryEntry {
    pub banned: String,
    pub canonical: Option<String>,
}

/// 0-based line offset of `note.body` inside full note file `text`.
pub fn body_line_offset(text: &str) -> usize {
    if !text.starts_with("---\n") {
        return 0;
    }
    let Some(rel) = text[4..].find("\n---\n") else {
        return 0;
    };
    let after_end = 4 + rel + 5;
    let after = &text[after_end..];
    let leading_newlines = after.bytes().take_while(|&b| b == b'\n').count();
    text[..after_end + leading_newlines]
        .bytes()
        .filter(|&b| b == b'\n')
        .count()
}

/// Visit every line in `body` outside column-0 fenced code blocks (` ``` ` / `~~~`),
/// passing its 0-based body line index and CR-trimmed line text.
fn each_unfenced_line(body: &str, mut visit: impl FnMut(usize, &str)) {
    let mut fence: Option<&str> = None;
    for (idx, raw_line) in body.lines().enumerate() {
        let line = raw_line.trim_end_matches('\r');
        let fence_mark = ["```", "~~~"]
            .into_iter()
            .find(|mark| line.starts_with(mark));
        match (fence, fence_mark) {
            (None, Some(mark)) => fence = Some(mark),
            (Some(open), Some(mark)) if open == mark => fence = None,
            (Some(_), _) => {}
            (None, None) => visit(idx, line),
        }
    }
}

/// Per-note validation of Section 2 frontmatter keys and single-note body rules.
pub fn check_note_fields_and_body(
    note: &Note,
    full_text: &str,
    push: &mut dyn FnMut(Severity, &str, String),
) {
    use Severity::{Error, Warning};

    // Validate `immutable: true | false`.
    match note.get("immutable") {
        None => {}
        Some(MetaVal::Str(val)) if matches!(val.trim(), "true" | "false") => {}
        _ => push(
            Error,
            "bad immutable",
            "immutable must be true or false".to_string(),
        ),
    }

    // Validate routing keys (`use_for`, `do_not_use_for`, `route_to`): non-empty scalar or list.
    for key in ["use_for", "do_not_use_for", "route_to"] {
        if note.get(key).is_some() && note.list_field(key).is_none() {
            push(
                Error,
                &format!("bad {key}"),
                format!("{key} must be a non-empty string or inline list"),
            );
        }
    }

    let is_log = note.get_str("kind") == Some(LOG_KIND);
    let is_superseded = note.get_str("status") == Some("superseded");
    if is_log || is_superseded {
        return;
    }

    // Playbook H2 section cohesion warning (<25 lines).
    for sec in section::parse_sections(&note.body) {
        if sec.line_count < MIN_SECTION_LINES {
            push(
                Warning,
                "thin section",
                format!(
                    "section #{} has {} lines; merge thin playbook sections (< {MIN_SECTION_LINES} lines)",
                    sec.slug, sec.line_count
                ),
            );
        }
    }

    // Mega-line hygiene warning (>400 chars outside code fences and Markdown tables).
    let line_offset = body_line_offset(full_text);
    each_unfenced_line(&note.body, |idx, line| {
        if line.trim_start().starts_with('|') {
            return;
        }
        let len = line.chars().count();
        if len > MAX_PROSE_LINE_CHARS {
            let file_line = line_offset + idx + 1;
            push(
                Warning,
                "mega-line",
                format!(
                    "line {file_line} is {len} characters (limit {MAX_PROSE_LINE_CHARS}); wrap long prose lines"
                ),
            );
        }
    });
}

fn push_issue(issues: &mut Vec<Issue>, id: &str, severity: Severity, class: &str, message: String) {
    issues.push(Issue {
        id: id.to_string(),
        severity,
        class: class.to_string(),
        message,
    });
}

/// Store-wide Section 2 lint rules run after all notes in `scope` are loaded.
pub fn check_store_rules(root: &Path, scope: &str, loaded: &[LoadedNote], issues: &mut Vec<Issue>) {
    check_cross_links(root, loaded, issues);
    check_3nf_overlap(root, scope, loaded, issues);
    check_fixed_rule_budget(root, scope, loaded, issues);
    check_glossary(root, loaded, issues);
    check_immutable_sidecars(root, loaded, issues);
}

fn check_cross_links(root: &Path, loaded: &[LoadedNote], issues: &mut Vec<Issue>) {
    let mut top_folders: HashSet<String> = HashSet::new();
    for item in loaded {
        if let Some((first, _)) = item.id.split_once('/') {
            top_folders.insert(first.to_string());
        }
    }
    top_folders.insert("_shared".to_string());

    // Cache target_id -> Ok((final_id, slugs)) | Err(reason)
    let mut cache: HashMap<String, Result<(String, Vec<String>), String>> = HashMap::new();

    for item in loaded {
        let line_offset = body_line_offset(&item.text);
        for link in section::cross_links(&item.note.body) {
            let file_line = line_offset + link.line;
            let resolved = cache
                .entry(link.note_id.clone())
                .or_insert_with(|| match ops::resolve(root, &link.note_id) {
                    Ok(res) => {
                        let slugs = section::parse_sections(&res.note.body)
                            .into_iter()
                            .map(|s| s.slug)
                            .collect();
                        Ok((res.final_id, slugs))
                    }
                    Err(err) => Err(err.message),
                });

            match resolved {
                Ok((final_id, slugs)) => {
                    if !slugs.iter().any(|s| s == &link.slug) {
                        push_issue(
                            issues,
                            &item.id,
                            Severity::Error,
                            "broken section link",
                            format!(
                                "line {file_line}: broken link {}#{} (unknown section #{} in {final_id}; available: [{}])",
                                link.note_id, link.slug, link.slug, slugs.join(", ")
                            ),
                        );
                    }
                }
                Err(reason) => {
                    let known_scope = link
                        .note_id
                        .split_once('/')
                        .is_some_and(|(first, _)| top_folders.contains(first));
                    let looks_like_note_link = link.explicit_relatum
                        || (link.note_id.contains('/')
                            && (known_scope || !link.slug.chars().all(|c| c.is_ascii_digit())));
                    if looks_like_note_link {
                        push_issue(
                            issues,
                            &item.id,
                            Severity::Error,
                            "broken section link",
                            format!(
                                "line {file_line}: broken link {}#{} ({reason})",
                                link.note_id, link.slug
                            ),
                        );
                    }
                }
            }
        }
    }
}

/// Lowercase alphanumeric word tokens for n-gram Jaccard overlap.
pub fn word_tokens(body: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for ch in body.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                current.push(lc);
            }
        } else if !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Word `JACCARD_NGRAM`-gram Jaccard similarity `|A ∩ B| / |A ∪ B|`.
pub fn ngram_jaccard(a: &[String], b: &[String], n: usize) -> f64 {
    if a.len() < n || b.len() < n || n == 0 {
        return 0.0;
    }
    let set_a: HashSet<&[String]> = a.windows(n).collect();
    let set_b: HashSet<&[String]> = b.windows(n).collect();
    let inter = set_a.intersection(&set_b).count();
    let union = set_a.len() + set_b.len() - inter;
    if union == 0 {
        0.0
    } else {
        (inter as f64) / (union as f64)
    }
}

fn check_3nf_overlap(root: &Path, scope: &str, loaded: &[LoadedNote], issues: &mut Vec<Issue>) {
    let mut shared_tokens: Vec<(String, Vec<String>)> = Vec::new();
    let mut scoped_tokens: Vec<(String, Vec<String>)> = Vec::new();

    for item in loaded {
        if item.note.get_str("status") == Some("superseded") {
            continue;
        }
        let tokens = word_tokens(&item.note.body);
        if tokens.len() < JACCARD_NGRAM {
            continue;
        }
        if item.id.starts_with("_shared/") {
            shared_tokens.push((item.id.clone(), tokens));
        } else {
            scoped_tokens.push((item.id.clone(), tokens));
        }
    }

    // If checking a non-`_shared` scope, also load `_shared/` kernel notes so
    // duplication against `_shared/*` is still detected.
    let trimmed = scope.trim_matches('/');
    if !trimmed.is_empty() && trimmed != "_shared" && !trimmed.starts_with("_shared/") {
        if let Ok(shared_found) = store::walk_notes(root, "_shared", false) {
            let paths: Vec<&Path> = shared_found.iter().map(|e| e.path.as_path()).collect();
            for (entry, text) in shared_found.iter().zip(meta::read_note_texts(&paths)) {
                let Ok(text) = text else { continue };
                if meta::load_problem(&text).is_some() {
                    continue;
                }
                let note = meta::parse(&text);
                if note.get_str("status") == Some("superseded") {
                    continue;
                }
                let tokens = word_tokens(&note.body);
                if tokens.len() >= JACCARD_NGRAM {
                    shared_tokens.push((entry.id.clone(), tokens));
                }
            }
        }
    }

    for (scoped_id, s_toks) in &scoped_tokens {
        for (shared_id, k_toks) in &shared_tokens {
            let sim = ngram_jaccard(k_toks, s_toks, JACCARD_NGRAM);
            if sim >= JACCARD_THRESHOLD {
                push_issue(
                    issues,
                    scoped_id,
                    Severity::Warning,
                    "3nf overlap",
                    format!(
                        "duplicates {shared_id} ({JACCARD_NGRAM}-gram Jaccard {sim:.2} >= {JACCARD_THRESHOLD:.2}); cite it by id instead of copying"
                    ),
                );
            }
        }
    }
}

fn load_max_fixed_rule_bytes(root: &Path, issues: &mut Vec<Issue>) -> Option<usize> {
    if let Ok(raw) = std::env::var("RELATUM_MAX_FIXED_RULE_BYTES") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            if let Ok(limit) = trimmed.parse::<usize>() {
                return Some(limit);
            }
        }
    }
    let mut ceiling = None;
    for path in store::config_files(root, BUDGET_FILE) {
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        for (idx, line) in raw.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Ok(val) = trimmed.parse::<usize>() {
                ceiling = Some(val);
                continue;
            }
            if let Some((key, val)) = trimmed.split_once('=').or_else(|| trimmed.split_once(':')) {
                if key.trim() == "max_fixed_rule_bytes" {
                    if let Ok(limit) = val.trim().parse::<usize>() {
                        ceiling = Some(limit);
                        continue;
                    }
                }
            }
            push_issue(
                issues,
                BUDGET_FILE,
                Severity::Warning,
                "budget file line",
                format!(
                    "line {}: expected integer or `max_fixed_rule_bytes: <bytes>`",
                    idx + 1
                ),
            );
        }
    }
    ceiling
}

fn check_fixed_rule_budget(
    root: &Path,
    scope: &str,
    loaded: &[LoadedNote],
    issues: &mut Vec<Issue>,
) {
    let trimmed = scope.trim_matches('/');
    if !trimmed.is_empty() && trimmed != "_shared" && !trimmed.starts_with("_shared/") {
        return;
    }
    let Some(max_bytes) = load_max_fixed_rule_bytes(root, issues) else {
        return;
    };
    let total_bytes: usize = loaded
        .iter()
        .filter(|item| {
            item.id.starts_with("_shared/")
                && item.note.get_str("status").unwrap_or("active") == "active"
        })
        .map(|item| item.text.len())
        .sum();
    if total_bytes > max_bytes {
        push_issue(
            issues,
            BUDGET_FILE,
            Severity::Warning,
            "fixed rule budget",
            format!("active _shared/ rules total {total_bytes} bytes, exceeding max_fixed_rule_bytes ({max_bytes})"),
        );
    }
}

fn load_glossary(root: &Path) -> Vec<GlossaryEntry> {
    let mut entries = Vec::new();
    for path in store::config_files(root, GLOSSARY_FILE) {
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let (banned, canonical) = match trimmed.split_once("->") {
                Some((left, right)) => {
                    let r = right.trim();
                    (left.trim(), (!r.is_empty()).then(|| r.to_string()))
                }
                None => (trimmed, None),
            };
            if !banned.is_empty() {
                entries.push(GlossaryEntry {
                    banned: banned.to_string(),
                    canonical,
                });
            }
        }
    }
    entries
}

fn check_glossary(root: &Path, loaded: &[LoadedNote], issues: &mut Vec<Issue>) {
    let entries = load_glossary(root);
    if entries.is_empty() {
        return;
    }
    for item in loaded {
        if item.note.get_str("status") == Some("superseded") {
            continue;
        }
        let line_offset = body_line_offset(&item.text);
        each_unfenced_line(&item.note.body, |idx, line| {
            let file_line = line_offset + idx + 1;
            for entry in &entries {
                if contains_term_ci(line, &entry.banned) {
                    let message = match &entry.canonical {
                        Some(canon) => format!(
                            "{}:{file_line}: retired glossary term `{}` -> use `{canon}`",
                            item.id, entry.banned
                        ),
                        None => format!(
                            "{}:{file_line}: retired glossary term `{}`",
                            item.id, entry.banned
                        ),
                    };
                    push_issue(
                        issues,
                        &item.id,
                        Severity::Warning,
                        "glossary term",
                        message,
                    );
                }
            }
        });
    }
}

/// Case-insensitive whole-word/term match so banning `master` does not match
/// `remastered`, while multi-word phrases match cleanly at boundaries.
pub fn contains_term_ci(line: &str, term: &str) -> bool {
    let line_lc = line.to_lowercase();
    let term_lc = term.to_lowercase();
    if term_lc.is_empty() {
        return false;
    }
    let starts_word = term_lc
        .chars()
        .next()
        .is_some_and(|c| c.is_alphanumeric() || c == '_');
    let ends_word = term_lc
        .chars()
        .next_back()
        .is_some_and(|c| c.is_alphanumeric() || c == '_');

    let mut start = 0;
    while let Some(rel) = line_lc[start..].find(&term_lc) {
        let abs = start + rel;
        let end = abs + term_lc.len();
        let left_ok = !starts_word
            || line_lc[..abs]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_alphanumeric() && c != '_');
        let right_ok = !ends_word
            || line_lc[end..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_alphanumeric() && c != '_');
        if left_ok && right_ok {
            return true;
        }
        // Advance by one char to avoid infinite loop on non-ASCII boundaries.
        let step = line_lc[abs..].chars().next().map_or(1, char::len_utf8);
        start = abs + step;
    }
    false
}

fn check_immutable_sidecars(root: &Path, loaded: &[LoadedNote], issues: &mut Vec<Issue>) {
    for item in loaded {
        if !item.note.is_immutable() {
            continue;
        }
        let sig_path = sig::sidecar_sig_path(&item.path);
        if !sig_path.exists() {
            continue;
        }
        let Some(signers) = store::allowed_signers_for(root, &item.id) else {
            push_issue(
                issues,
                &item.id,
                Severity::Warning,
                "immutable signature",
                "has .sig sidecar but allowed_signers is missing".into(),
            );
            continue;
        };
        if let Err(err) =
            sig::verify_detached(&item.path, &sig_path, &signers, sig::DEFAULT_NAMESPACE)
        {
            push_issue(
                issues,
                &item.id,
                Severity::Warning,
                "immutable signature",
                format!("signature verification failed: {}", err.message),
            );
        }
    }
}
