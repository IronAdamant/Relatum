//! Hygiene lints for `relatum check` / `relatum_check`:
//! - Frontmatter validation for `use_for`, `do_not_use_for`, `route_to`, `immutable`, `amends`, `amended_by`
//! - 100% `<id>#<slug>` cross-link resolution error check
//! - Cross-note 8-gram word Jaccard overlap (`>= 0.05`) between `_shared/*` and task scopes
//! - `>400`-char non-table prose mega-line warning
//! - `max_fixed_rule_bytes` brief-floor budget warning via `.budget` or env
//! - Optional `.glossary` retired-synonym ban with exact `id:line`
//! - Detached-signature verification on `immutable: true` notes with `.sig` sidecars

use crate::error::NoteResult;
use crate::grammar::LOG_KIND;
use crate::lint::{Issue, Severity};
use crate::meta::{self, MetaVal, Note};
use crate::ops;
use crate::section;
use crate::sig;
use crate::store;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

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

    crate::amend::check_note_fields(note, push);

    let is_log = note.get_str("kind") == Some(LOG_KIND);
    let is_superseded = note.get_str("status") == Some("superseded");
    if is_log || is_superseded {
        return;
    }

    // Mega-line hygiene warning (>400 chars outside code fences and Markdown tables).
    // A line cannot exceed MAX_PROSE_LINE_CHARS characters unless the body itself has more bytes.
    if note.body.len() > MAX_PROSE_LINE_CHARS {
        let line_offset = body_line_offset(full_text);
        each_unfenced_line(&note.body, |idx, line| {
            if line.len() <= MAX_PROSE_LINE_CHARS || line.trim_start().starts_with('|') {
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
}

fn push_issue(issues: &mut Vec<Issue>, id: &str, severity: Severity, class: &str, message: String) {
    issues.push(Issue {
        id: id.to_string(),
        severity,
        class: class.to_string(),
        message,
    });
}

/// Reusable buffers for streaming 8-gram `u64` shingling. Keeping one ring of
/// `JACCARD_NGRAM` word strings and one sorted hash vector avoids allocating a
/// `Vec<String>` or `HashSet` per note across multi-thousand-note stores.
struct ShingleScratch {
    ring: [String; JACCARD_NGRAM],
    hashes: Vec<u64>,
}

impl ShingleScratch {
    fn new() -> Self {
        Self {
            ring: std::array::from_fn(|_| String::new()),
            hashes: Vec::new(),
        }
    }

    /// Stream lowercase alphanumeric words from `body` into sorted, deduplicated
    /// 64-bit hashes of every `JACCARD_NGRAM`-word window.
    fn collect(&mut self, body: &str) -> &[u64] {
        self.hashes.clear();
        let mut seen = 0usize;
        let mut slot = 0usize;
        self.ring[slot].clear();
        let mut in_word = false;

        for ch in body.chars() {
            if ch.is_alphanumeric() {
                in_word = true;
                for lc in ch.to_lowercase() {
                    self.ring[slot].push(lc);
                }
            } else if in_word {
                seen += 1;
                if seen >= JACCARD_NGRAM {
                    let start = (slot + 1) % JACCARD_NGRAM;
                    self.hashes.push(hash_window(&self.ring, start));
                }
                slot = (slot + 1) % JACCARD_NGRAM;
                self.ring[slot].clear();
                in_word = false;
            }
        }
        if in_word {
            seen += 1;
            if seen >= JACCARD_NGRAM {
                let start = (slot + 1) % JACCARD_NGRAM;
                self.hashes.push(hash_window(&self.ring, start));
            }
        }
        self.hashes.sort_unstable();
        self.hashes.dedup();
        &self.hashes
    }
}

/// 64-bit FNV-1a over an 8-word window with `0xff` token separators (which
/// cannot occur in valid UTF-8), followed by SplitMix64 avalanche mixing.
fn hash_window(ring: &[String; JACCARD_NGRAM], start: usize) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    let mut h = FNV_OFFSET;
    for i in 0..JACCARD_NGRAM {
        for &b in ring[(start + i) % JACCARD_NGRAM].as_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(FNV_PRIME);
        }
        h ^= 0xff;
        h = h.wrapping_mul(FNV_PRIME);
    }
    h ^= h >> 30;
    h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^ (h >> 31)
}

/// Exact Jaccard similarity `|A ∩ B| / |A ∪ B|` on sorted, deduplicated `u64`
/// shingle slices using zero heap allocations.
fn jaccard_sorted(a: &[u64], b: &[u64]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let (mut i, mut j, mut inter) = (0usize, 0usize, 0usize);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            Ordering::Less => i += 1,
            Ordering::Greater => j += 1,
            Ordering::Equal => {
                inter += 1;
                i += 1;
                j += 1;
            }
        }
    }
    let union = a.len() + b.len() - inter;
    if union == 0 {
        0.0
    } else {
        (inter as f64) / (union as f64)
    }
}

/// Streaming store-wide Section 2 lint checker used by `lint::lint` so notes
/// are checked one at a time and dropped immediately without keeping all note
/// texts, parsed headers, or word token lists in memory.
pub struct StoreChecker {
    top_folders: HashSet<String>,
    cross_link_cache: HashMap<String, Result<(String, Vec<String>), String>>,
    shared_shingles: Vec<(String, Vec<u64>)>,
    shingle_scratch: ShingleScratch,
    checks_shared_budget: bool,
    shared_active_bytes: usize,
    glossary: Vec<GlossaryEntry>,
}

impl StoreChecker {
    /// Prepare store-wide state from walked store entries and their raw texts.
    /// When no `_shared/*` notes exist (or no non-`_shared` notes exist to compare),
    /// zero 8-gram shingle buffers are allocated.
    pub fn from_found(
        root: &Path,
        scope: &str,
        found: &[store::Found],
        texts: &[NoteResult<String>],
    ) -> Self {
        let mut checker = Self::init_common(root, scope, found.iter().map(|e| e.id.as_str()));
        let has_scoped = found.iter().any(|e| !e.id.starts_with("_shared/"));
        if has_scoped {
            for (entry, text) in found.iter().zip(texts.iter()) {
                if !entry.id.starts_with("_shared/") {
                    continue;
                }
                let Ok(text) = text else { continue };
                if meta::load_problem(text).is_some() {
                    continue;
                }
                let note = meta::parse(text);
                if note.get_str("status") != Some("superseded") {
                    checker.add_shared_shingles(&entry.id, &note.body);
                }
            }
            checker.load_external_shared_shingles(root);
        }
        checker
    }

    fn init_common<'a>(root: &Path, scope: &str, ids: impl IntoIterator<Item = &'a str>) -> Self {
        let mut top_folders = HashSet::new();
        for id in ids {
            if let Some((first, _)) = id.split_once('/') {
                top_folders.insert(first.to_string());
            }
        }
        top_folders.insert("_shared".to_string());
        let trimmed = scope.trim_matches('/');
        let checks_shared_budget =
            trimmed.is_empty() || trimmed == "_shared" || trimmed.starts_with("_shared/");
        Self {
            top_folders,
            cross_link_cache: HashMap::new(),
            shared_shingles: Vec::new(),
            shingle_scratch: ShingleScratch::new(),
            checks_shared_budget,
            shared_active_bytes: 0,
            glossary: load_glossary(root),
        }
    }

    fn add_shared_shingles(&mut self, id: &str, body: &str) {
        let hashes = self.shingle_scratch.collect(body);
        if !hashes.is_empty() {
            self.shared_shingles.push((id.to_string(), hashes.to_vec()));
        }
    }

    /// When linting a non-`_shared` scope, also index `_shared/*` kernel notes
    /// so duplication against `_shared/*` is still detected.
    fn load_external_shared_shingles(&mut self, root: &Path) {
        if self.checks_shared_budget {
            return;
        }
        let Ok(shared_found) = store::walk_notes(root, "_shared", false) else {
            return;
        };
        let paths: Vec<&Path> = shared_found.iter().map(|e| e.path.as_path()).collect();
        for (entry, text) in shared_found.iter().zip(meta::read_note_texts(&paths)) {
            let Ok(text) = text else { continue };
            if meta::load_problem(&text).is_some() {
                continue;
            }
            let note = meta::parse(&text);
            if note.get_str("status") != Some("superseded") {
                self.add_shared_shingles(&entry.id, &note.body);
            }
        }
    }

    /// Run all store-wide rules against one loaded note without retaining it.
    pub fn check_note(
        &mut self,
        root: &Path,
        id: &str,
        path: &Path,
        text: &str,
        note: &Note,
        issues: &mut Vec<Issue>,
    ) {
        self.check_note_with_policy(
            root,
            id,
            path,
            text,
            note,
            &sig::VerifyPolicy::system(),
            issues,
        );
    }

    /// Check one note's cross-links, duplication, glossary, amendments, and
    /// immutable `.sig` sidecar under an explicit `VerifyPolicy`.
    #[allow(clippy::too_many_arguments)]
    pub fn check_note_with_policy(
        &mut self,
        root: &Path,
        id: &str,
        path: &Path,
        text: &str,
        note: &Note,
        policy: &sig::VerifyPolicy<'_>,
        issues: &mut Vec<Issue>,
    ) {
        if note.body.contains('#') {
            check_cross_links_note(
                root,
                id,
                text,
                note,
                &self.top_folders,
                &mut self.cross_link_cache,
                issues,
            );
        }
        let status = note.get_str("status");
        if !self.shared_shingles.is_empty()
            && !id.starts_with("_shared/")
            && status != Some("superseded")
        {
            let scoped = self.shingle_scratch.collect(&note.body);
            if !scoped.is_empty() {
                for (shared_id, k_shingles) in &self.shared_shingles {
                    let sim = jaccard_sorted(k_shingles, scoped);
                    if sim >= JACCARD_THRESHOLD {
                        push_issue(
                            issues,
                            id,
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
        if self.checks_shared_budget
            && id.starts_with("_shared/")
            && status.unwrap_or("active") == "active"
        {
            self.shared_active_bytes += text.len();
        }
        if !self.glossary.is_empty() && status != Some("superseded") {
            check_glossary_note(id, text, note, &self.glossary, issues);
        }
        crate::amend::check_note_links(root, id, note, issues);
        if note.is_immutable() {
            check_immutable_sidecar_note(id, path, policy, issues);
        }
    }

    /// Emit aggregate store-wide checks (fixed-rule byte budget, ignored
    /// per-project signers files).
    pub fn finish(&self, root: &Path, issues: &mut Vec<Issue>) {
        if self.checks_shared_budget {
            for ignored in crate::sig_os::ignored_project_signers(root) {
                let target = crate::sig_os::user_signers_file()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "<home>/.config/sigillum/allowed_signers".to_string());
                push_issue(
                    issues,
                    "allowed_signers",
                    Severity::Warning,
                    "ignored project signers",
                    format!(
                        "{} is no longer read; your signers file lives at {target}",
                        ignored.display()
                    ),
                );
            }
        }
        if !self.checks_shared_budget {
            return;
        }
        let Some(max_bytes) = load_max_fixed_rule_bytes(root, issues) else {
            return;
        };
        if self.shared_active_bytes > max_bytes {
            push_issue(
                issues,
                BUDGET_FILE,
                Severity::Warning,
                "fixed rule budget",
                format!(
                    "active _shared/ rules total {} bytes, exceeding max_fixed_rule_bytes ({max_bytes})",
                    self.shared_active_bytes
                ),
            );
        }
    }
}

/// Store-wide Section 2 lint rules run after all notes in `scope` are loaded.
pub fn check_store_rules(root: &Path, scope: &str, loaded: &[LoadedNote], issues: &mut Vec<Issue>) {
    let mut checker =
        StoreChecker::init_common(root, scope, loaded.iter().map(|item| item.id.as_str()));
    let has_scoped = loaded.iter().any(|item| !item.id.starts_with("_shared/"));
    if has_scoped {
        for item in loaded {
            if item.id.starts_with("_shared/") && item.note.get_str("status") != Some("superseded")
            {
                checker.add_shared_shingles(&item.id, &item.note.body);
            }
        }
        checker.load_external_shared_shingles(root);
    }
    for item in loaded {
        checker.check_note(root, &item.id, &item.path, &item.text, &item.note, issues);
    }
    checker.finish(root, issues);
}

fn check_cross_links_note(
    root: &Path,
    id: &str,
    text: &str,
    note: &Note,
    top_folders: &HashSet<String>,
    cache: &mut HashMap<String, Result<(String, Vec<String>), String>>,
    issues: &mut Vec<Issue>,
) {
    let links = section::cross_links(&note.body);
    if links.is_empty() {
        return;
    }
    let line_offset = body_line_offset(text);
    for link in links {
        let file_line = line_offset + link.line;
        let resolved = cache.entry(link.note_id.clone()).or_insert_with(|| {
            match ops::resolve(root, &link.note_id) {
                Ok(res) => {
                    let slugs = section::parse_sections(&res.note.body)
                        .into_iter()
                        .map(|s| s.slug)
                        .collect();
                    Ok((res.final_id, slugs))
                }
                Err(err) => Err(err.message),
            }
        });

        match resolved {
            Ok((final_id, slugs)) => {
                if !slugs.iter().any(|s| s == &link.slug) {
                    push_issue(
                        issues,
                        id,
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
                        id,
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

fn check_glossary_note(
    id: &str,
    text: &str,
    note: &Note,
    entries: &[GlossaryEntry],
    issues: &mut Vec<Issue>,
) {
    let line_offset = body_line_offset(text);
    each_unfenced_line(&note.body, |idx, line| {
        let file_line = line_offset + idx + 1;
        for entry in entries {
            if contains_term_ci(line, &entry.banned) {
                let message = match &entry.canonical {
                    Some(canon) => format!(
                        "{id}:{file_line}: retired glossary term `{}` -> use `{canon}`",
                        entry.banned
                    ),
                    None => format!("{id}:{file_line}: retired glossary term `{}`", entry.banned),
                };
                push_issue(issues, id, Severity::Warning, "glossary term", message);
            }
        }
    });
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

fn check_immutable_sidecar_note(
    id: &str,
    path: &Path,
    policy: &sig::VerifyPolicy<'_>,
    issues: &mut Vec<Issue>,
) {
    let sig_path = sig::sidecar_sig_path(path);
    if fs::symlink_metadata(&sig_path).is_err() {
        return;
    }
    let signers = match policy.signers {
        Some(p) => p.to_path_buf(),
        None => match crate::sig_os::user_signers_file() {
            Some(p) => p,
            None => {
                push_issue(
                    issues,
                    id,
                    Severity::Error,
                    "immutable signature",
                    "has .sig sidecar but account has no home directory on record for the signers file".into(),
                );
                return;
            }
        },
    };
    let state = crate::sig_os::signers_file_state(Some(&signers));
    if state != "present" {
        push_issue(
            issues,
            id,
            Severity::Error,
            "immutable signature",
            format!(
                "has .sig sidecar but signers file {} is {state}",
                signers.display()
            ),
        );
        return;
    }
    let res = match policy.verifier {
        Some(verifier) => {
            sig::verify_detached_with(path, &sig_path, &signers, sig::DEFAULT_NAMESPACE, verifier)
        }
        None => sig::verify_detached(path, &sig_path, &signers, sig::DEFAULT_NAMESPACE),
    };
    if let Err(err) = res {
        push_issue(
            issues,
            id,
            Severity::Error,
            "immutable signature",
            format!("signature verification failed: {}", err.message),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_u64_shingles_match_exact_ngram_jaccard() {
        let cases = [
            (
                "Never run git reset hard or git clean force inside shared agent worktrees.",
                "Task reminder: NEVER run git reset hard or git clean force inside shared agent worktrees when rolling back.",
            ),
            (
                "Body of note 0. A short fact for the checker.",
                "Body of note 1. A short fact for the checker.",
            ),
            (
                "One two three four five six seven eight one two three four five six seven eight.",
                "One two three four five six seven eight nine ten.",
            ),
            ("Too short to shingle.", "Also short."),
            (
                "Über Straße alpha beta gamma delta epsilon zeta eta theta.",
                "über straße alpha beta gamma delta epsilon zeta eta iota.",
            ),
        ];
        let mut scratch = ShingleScratch::new();
        for (a, b) in cases {
            let tok_a = word_tokens(a);
            let tok_b = word_tokens(b);
            let exact = ngram_jaccard(&tok_a, &tok_b, JACCARD_NGRAM);
            let set_a = scratch.collect(a).to_vec();
            let set_b = scratch.collect(b);
            let streamed = jaccard_sorted(&set_a, set_b);
            assert!(
                (exact - streamed).abs() < 1e-12,
                "mismatch for ({a:?}, {b:?}): exact={exact}, streamed={streamed}"
            );
        }
    }

    #[test]
    fn store_checker_skips_shingles_when_no_shared_notes_exist() {
        let found = vec![store::Found {
            id: "b0/n0".to_string(),
            path: PathBuf::from("b0/n0.md"),
            modified: None,
            len: None,
        }];
        let texts = vec![Ok(
            "---\nkind: decision\nsummary: s\n---\n\nOne two three four five six seven eight nine.\n"
                .to_string(),
        )];
        let checker = StoreChecker::from_found(Path::new("."), "", &found, &texts);
        assert!(checker.shared_shingles.is_empty());
        assert_eq!(checker.shingle_scratch.hashes.capacity(), 0);
    }
}
