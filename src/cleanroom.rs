//! 4-tier additive DomainPack metadata validation (`tier: 1|2|3|4`) and
//! universal-tier cleanroom fence (`tier <= 3`).
//!
//! First principles: universal DomainPacks (Tiers 1-3: Docs, Core Engineering,
//! Languages/Infra) are shared across repositories and sessions, so they must
//! never embed machine-local paths, home-directory references, VCS runtime
//! paths, or enclosing repository names. Repo/Org Overlays (`tier: 4`) are
//! explicitly scoped to a single workspace and may cite local paths freely.

pub use crate::cleanroom_scan::detect_line_leak;
use crate::lint::Severity;
use crate::lint_rules::body_line_offset;
use crate::meta::{self, Block, MetaVal, Note};
use std::path::Path;

/// The four additive DomainPack tiers from Idea 1.14.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Tier {
    /// Tier 1: universal documentation & formatting conventions.
    Docs = 1,
    /// Tier 2: universal core engineering & verification laws.
    CoreEngineering = 2,
    /// Tier 3: universal language, runtime, and infrastructure rules.
    LanguagesInfra = 3,
    /// Tier 4: repository- or organization-specific overlays (cleanroom exempt).
    RepoOverlay = 4,
}

impl Tier {
    /// Construct a `Tier` from an integer `1..=4`, failing closed on any other value.
    pub fn from_u8(value: u8) -> Option<Tier> {
        match value {
            1 => Some(Tier::Docs),
            2 => Some(Tier::CoreEngineering),
            3 => Some(Tier::LanguagesInfra),
            4 => Some(Tier::RepoOverlay),
            _ => None,
        }
    }

    /// Parse a frontmatter or CLI `tier` value (`"1"`, `"2"`, `"3"`, or `"4"`).
    pub fn parse_str(raw: &str) -> Result<Tier, String> {
        match raw.trim() {
            "1" => Ok(Tier::Docs),
            "2" => Ok(Tier::CoreEngineering),
            "3" => Ok(Tier::LanguagesInfra),
            "4" => Ok(Tier::RepoOverlay),
            _ => Err(invalid_tier_message()),
        }
    }

    /// Numeric tier value (`1..=4`).
    pub fn as_u8(self) -> u8 {
        self as u8
    }

    /// Human-readable tier name.
    pub fn label(self) -> &'static str {
        match self {
            Tier::Docs => "Docs",
            Tier::CoreEngineering => "Core Engineering",
            Tier::LanguagesInfra => "Languages/Infra",
            Tier::RepoOverlay => "Repo/Org Overlays",
        }
    }

    /// Returns `true` for universal tiers (`1..=3`) subject to the cleanroom fence.
    pub fn is_universal(self) -> bool {
        self.as_u8() <= 3
    }
}

/// Canonical error message returned when a `tier` value is outside `1..=4`.
pub fn invalid_tier_message() -> String {
    "tier must be 1 (Docs), 2 (Core Engineering), 3 (Languages/Infra), or 4 (Repo/Org Overlays)"
        .to_string()
}

/// Validate a numeric `tier` input (e.g. from MCP or JSON batch) fail-closed.
pub fn parse_tier_i64(value: i64) -> Result<Tier, String> {
    u8::try_from(value)
        .ok()
        .and_then(Tier::from_u8)
        .ok_or_else(invalid_tier_message)
}

/// Parse and validate the optional `tier` frontmatter key on a `Note`.
pub fn parse_note_tier(note: &Note) -> Result<Option<Tier>, String> {
    match note.get("tier") {
        None => Ok(None),
        Some(MetaVal::Str(raw)) => Tier::parse_str(raw).map(Some),
        Some(MetaVal::List(_)) => Err(invalid_tier_message()),
    }
}

/// Structural frontmatter keys whose values are fixed enums, dates, or note-ID links
/// rather than free-text prose/metadata subject to bare repo-identifier scanning.
const CLEANROOM_SKIP_KEYS: &[&str] = &[
    "kind",
    "tier",
    "immutable",
    "status",
    "updated",
    "superseded_by",
    "amends",
    "amended_by",
];

/// Validate `tier` frontmatter and enforce the Tiers 1-3 cleanroom fence at write time.
/// Returns `Err(reason)` if a Tier 1-3 note leaks local/home/workspace paths or the
/// enclosing repository identifier in any frontmatter line or body line.
pub fn validate_note_cleanroom(root: &Path, note: &Note) -> Result<(), String> {
    let rendered = meta::render(note);
    let mut first_err: Option<String> = None;
    check_note_tier_and_cleanroom(root, note, &rendered, &mut |sev, _cls, msg| {
        if sev == Severity::Error && first_err.is_none() {
            first_err = Some(format!("cleanroom leak: {msg}"));
        }
    });
    match first_err {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

/// Validate `tier` frontmatter and enforce the Tiers 1-3 cleanroom fence on one note.
/// Scans EVERY raw frontmatter line (including `#` comments, keys, bare path lines,
/// and indented YAML multiline/folded scalar blocks) plus every body line.
pub fn check_note_tier_and_cleanroom(
    root: &Path,
    note: &Note,
    full_text: &str,
    push: &mut dyn FnMut(Severity, &str, String),
) {
    let tier = match parse_note_tier(note) {
        Ok(Some(tier)) => tier,
        Ok(None) => return,
        Err(message) => {
            push(Severity::Error, "bad tier", message);
            return;
        }
    };
    if !tier.is_universal() || note.get_str("status") == Some("superseded") {
        return;
    }

    let repo_name = workspace_repo_name(root);
    let normalized_text;
    let scan_text = if full_text.contains('\r') {
        normalized_text = full_text.replace("\r\n", "\n").replace('\r', "\n");
        normalized_text.as_str()
    } else {
        full_text
    };

    if let Block::Closed(block) = meta::split_frontmatter(scan_text) {
        scan_raw_frontmatter(&block, tier, repo_name.as_deref(), push);
    } else {
        scan_parsed_fields(note, tier, repo_name.as_deref(), push);
    }

    let offset = body_line_offset(scan_text);
    for (idx, raw_line) in note.body.lines().enumerate() {
        let line = raw_line.trim_end_matches('\r');
        if let Some(reason) = detect_line_leak(line, repo_name.as_deref()) {
            let file_line = offset + idx + 1;
            push(
                Severity::Error,
                "cleanroom leak",
                format!(
                    "line {file_line}: tier {} ({}) leaks repo/local path ({reason}); generalize or move to tier: 4",
                    tier.as_u8(),
                    tier.label()
                ),
            );
        }
    }
}

fn scan_raw_frontmatter(
    block: &str,
    tier: Tier,
    repo_name: Option<&str>,
    push: &mut dyn FnMut(Severity, &str, String),
) {
    for (idx, raw_line) in block.lines().enumerate() {
        let line = raw_line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        let file_line = idx + 2;
        let is_indented = line.starts_with(char::is_whitespace);
        let is_comment = line.trim_start().starts_with('#');
        let split = (!is_indented && !is_comment)
            .then(|| line.split_once(':'))
            .flatten();
        if let Some((raw_key, raw_val)) = split {
            let key = raw_key.trim();
            if CLEANROOM_SKIP_KEYS.contains(&key) {
                if let Some(reason) = detect_line_leak(raw_val, None) {
                    push_frontmatter_leak(push, tier, file_line, key, &reason);
                }
                continue;
            }
            let reason = detect_line_leak(line, repo_name)
                .or_else(|| detect_line_leak(raw_val.trim(), repo_name));
            if let Some(reason) = reason {
                push_frontmatter_leak(push, tier, file_line, key, &reason);
            }
        } else if let Some(reason) = detect_line_leak(line, repo_name) {
            push_frontmatter_leak(push, tier, file_line, "frontmatter", &reason);
        }
    }
}

fn scan_parsed_fields(
    note: &Note,
    tier: Tier,
    repo_name: Option<&str>,
    push: &mut dyn FnMut(Severity, &str, String),
) {
    let mut check_val = |key: &str, text: &str| {
        if let Some(reason) = detect_line_leak(text, repo_name) {
            push(
                Severity::Error,
                "cleanroom leak",
                format!(
                    "tier {} ({}) {key} leaks repo/local path ({reason}); generalize or move to tier: 4",
                    tier.as_u8(),
                    tier.label()
                ),
            );
        }
    };
    for (key, val) in &note.fields {
        if CLEANROOM_SKIP_KEYS.contains(&key.as_str()) {
            continue;
        }
        match val {
            MetaVal::Str(text) => check_val(key, text),
            MetaVal::List(items) => {
                for item in items {
                    check_val(key, item);
                }
            }
        }
    }
}

fn push_frontmatter_leak(
    push: &mut dyn FnMut(Severity, &str, String),
    tier: Tier,
    file_line: usize,
    label: &str,
    reason: &str,
) {
    push(
        Severity::Error,
        "cleanroom leak",
        format!(
            "line {file_line}: tier {} ({}) {label} leaks repo/local path ({reason}); generalize or move to tier: 4",
            tier.as_u8(),
            tier.label()
        ),
    );
}

/// Generic folder names ignored for bare repo-identifier leak matching so
/// ordinary words in test directories never trigger false positives.
const GENERIC_DIR_NAMES: &str = "\
agent api app base bin cleanroom client code core dir docs home host lang laws lib \
main net note notes overlay pack packs pkg plan project relatum repo root rules server \
shared spec src store swarm task temp test tests tier tiers tmp user users work";

/// Derive the enclosing workspace/repository folder name from a `.swarmnotes` root
/// when it is distinctive enough to identify a specific repository.
pub fn workspace_repo_name(store_root: &Path) -> Option<String> {
    let workspace = if store_root
        .file_name()
        .is_some_and(|n| n == crate::grammar::DIR_NAME)
    {
        store_root.parent()?
    } else {
        store_root
    };
    let name = workspace.file_name()?.to_str()?.trim();
    if name.len() < 4 || name.starts_with('.') {
        return None;
    }
    let lower = name.to_ascii_lowercase();
    if GENERIC_DIR_NAMES
        .split_ascii_whitespace()
        .any(|g| g == lower)
    {
        return None;
    }
    Some(name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meta;

    #[test]
    fn tier_parsing_fails_closed() {
        for (raw, want) in [
            ("1", Tier::Docs),
            ("2", Tier::CoreEngineering),
            ("3", Tier::LanguagesInfra),
            ("4", Tier::RepoOverlay),
        ] {
            assert_eq!(Tier::parse_str(raw).unwrap(), want);
        }
        for bad in ["", "0", "5", "-1", "tier2", "two"] {
            assert!(Tier::parse_str(bad).is_err(), "{bad}");
        }
        assert!(Tier::Docs.is_universal());
        assert!(Tier::CoreEngineering.is_universal());
        assert!(Tier::LanguagesInfra.is_universal());
        assert!(!Tier::RepoOverlay.is_universal());
    }

    #[test]
    fn cleanroom_blocks_local_and_repo_paths_in_tiers_1_to_3_and_allows_tier_4() {
        let root = Path::new("/workspace/acme-billing/.swarmnotes");
        let leaky_lines = [
            r"Edit D:\Coding Projects\Specula\src\lib.rs directly.",
            "Look under /Users/alice/dev/repo for configs.",
            "Cache lives in /home/bob/.cache/tool.",
            "Read $HOME/.config/tool.toml before running.",
            "Check ~/workspace/notes for handoffs.",
            "Inspect .swarmwork/handoffs/wave1.md and .git/config.",
            "In acme-billing/crates/ledger always lock accounts.",
            "Use //corpfileserver/finance/keys.txt directly.",
            "Open file://localhost/Users/alice/secret.txt now.",
            "Read C:\u{200b}\\Users\\alice and /Us\u{200b}ers/alice.",
            "Check \u{FF23}\u{FF1A}\\Users\\alice and \u{FF5E}\u{FF0F}.ssh/config.",
        ];

        for line in leaky_lines {
            assert!(
                detect_line_leak(line, Some("acme-billing")).is_some(),
                "expected leak detection on: {line}"
            );
            let t2_text = format!(
                "---\nkind: constraint\nsummary: Rule\ntier: 2\nauthor: a\nupdated: 2026-12-25\n---\n\n{line}\n"
            );
            let t2 = meta::parse(&t2_text);
            let mut errs = Vec::new();
            check_note_tier_and_cleanroom(root, &t2, &t2_text, &mut |sev, cls, msg| {
                errs.push((sev, cls.to_string(), msg));
            });
            assert!(
                errs.iter()
                    .any(|(s, c, _)| *s == Severity::Error && c == "cleanroom leak"),
                "{line}: {errs:?}"
            );

            let t4_text = t2_text.replace("tier: 2", "tier: 4");
            let t4 = meta::parse(&t4_text);
            let mut t4_errs = Vec::new();
            check_note_tier_and_cleanroom(root, &t4, &t4_text, &mut |sev, cls, msg| {
                t4_errs.push((sev, cls.to_string(), msg));
            });
            assert!(t4_errs.is_empty(), "tier 4 must allow {line}: {t4_errs:?}");
        }

        // Clean universal prose with relative conventions, comments, and HTTPS URLs passes cleanly.
        let clean =
            "Run `git --no-optional-locks blame` // note a/b. See https://example.com/opt/guide.";
        assert_eq!(detect_line_leak(clean, Some("acme-billing")), None);
    }
}
