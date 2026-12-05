//! Sigillum stamps of notes: computed from the note file on read, never
//! stored. A note's stamp is the `sha256-c1` stamp of the whole file, so a
//! line-ending, BOM or trailing-space change is not drift and any other
//! change is. Also the `relatum:<id>` refs write replies carry, the
//! `expect` / `id@stamp` checks of `get`, and the `source` / `source_stamp`
//! frontmatter checks.

use crate::sigillum_core::{hash, Scheme, Stamp};

/// The tool name in a ref: `relatum:<id>`.
pub const REF_TOOL: &str = "relatum";
/// The longest reference after `<tool>:` in a `source` pointer.
pub const SOURCE_REF_MAX: usize = 200;

/// The stamp of a note file's text, as `sha256-c1:<64 hex>`. The text is
/// what `meta::read_note_text` returns (BOM dropped, line endings LF); c1
/// makes the same changes, so this equals the stamp of the bytes on disk.
pub fn of_text(text: &str) -> String {
    // Text is valid UTF-8, the only thing c1 can fail on.
    hash(text.as_bytes(), Scheme::C1)
        .map(|stamp| stamp.to_string())
        .unwrap_or_default()
}

/// `relatum:<id>`, the pointer other tools (and the Mem-Harness registry)
/// use for a note.
pub fn note_ref(id: &str) -> String {
    format!("{REF_TOOL}:{id}")
}

/// Read an `expect` stamp. A note's stamp is always `sha256-c1`, so a
/// `sha256` (exact bytes) stamp is refused rather than reported as a
/// change, as is an unknown scheme or a malformed stamp.
pub fn parse_expect(text: &str) -> Result<Stamp, String> {
    let stamp = Stamp::parse(text).map_err(|err| format!("expect is not a stamp: {err}"))?;
    if stamp.scheme != Scheme::C1 {
        return Err(format!(
            "expect must be a {} stamp (the stamp a get returns), not a {} one",
            Scheme::C1.name(),
            stamp.scheme.name()
        ));
    }
    Ok(stamp)
}

/// Split `id@stamp` (a pinned id in a brief) into the id and the stamp
/// text. Ids never contain `@` (SPEC section 2), so the split is on the
/// last `@`; without one the whole text is the id.
pub fn split_pinned(requested: &str) -> (&str, Option<&str>) {
    match requested.rsplit_once('@') {
        Some((id, stamp)) => (id, Some(stamp)),
        None => (requested, None),
    }
}

/// Why a `source` value is not a `<tool>:<reference>` pointer, or `None`.
/// The tool is a slug (`[a-z0-9][a-z0-9-]*`); the reference is 1 to 200
/// characters with no whitespace, e.g. `libellus:main/retry-q`.
pub fn source_issue(value: &str) -> Option<String> {
    let Some((tool, reference)) = value.split_once(':') else {
        return Some(format!(
            "source must be a <tool>:<reference> pointer such as libellus:main/retry-q, not {}",
            crate::pystr::py_repr(value)
        ));
    };
    if !crate::grammar::valid_tag(tool) {
        return Some(format!(
            "source tool {} must match [a-z0-9][a-z0-9-]*",
            crate::pystr::py_repr(tool)
        ));
    }
    let len = reference.chars().count();
    if len == 0 || len > SOURCE_REF_MAX || reference.chars().any(char::is_whitespace) {
        return Some(format!(
            "source reference after {tool}: must be 1 to {SOURCE_REF_MAX} characters without spaces"
        ));
    }
    None
}

/// Why a `source_stamp` value is not a Sigillum stamp, or `None`.
pub fn source_stamp_issue(value: &str) -> Option<String> {
    Stamp::parse(value)
        .err()
        .map(|err| format!("source_stamp is not a stamp: {err}"))
}
