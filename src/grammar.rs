//! Id, tag, and date grammars from SPEC.md, checked without the regex crate.

pub const SEGMENT: &str = "_?[a-z0-9][a-z0-9-]*";
pub const KINDS: &[&str] = &[
    "decision",
    "constraint",
    "convention",
    "context",
    "format",
    "finding",
    "attempt",
    "log",
];
/// The kind of an append-only note of dated sections (no word budget).
pub const LOG_KIND: &str = "log";
pub const STATUSES: &[&str] = &["active", "draft", "superseded"];
pub const KNOWN_KEYS: &[&str] = &[
    "kind",
    "summary",
    "author",
    "updated",
    "tags",
    "status",
    "superseded_by",
    "source",
    "source_stamp",
    "use_for",
    "do_not_use_for",
    "route_to",
    "immutable",
    "amends",
    "amended_by",
    "tier",
];
/// Longest summary, in characters. Raised from 100 in 1.4.0.
pub const SUMMARY_MAX: usize = 200;
pub const WORD_BUDGET: usize = 300;
pub const MAX_SUPERSEDE_HOPS: usize = 32;
pub const DIR_NAME: &str = ".swarmnotes";

fn alnum(c: u8) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit()
}

pub fn valid_segment(seg: &str) -> bool {
    let b = seg.as_bytes();
    if b.is_empty() {
        return false;
    }
    let mut i = 0;
    if b[0] == b'_' {
        i = 1;
    }
    if i >= b.len() || !alnum(b[i]) {
        return false;
    }
    i += 1;
    while i < b.len() {
        if !(alnum(b[i]) || b[i] == b'-') {
            return false;
        }
        i += 1;
    }
    true
}

pub fn valid_id(id: &str) -> bool {
    if id.is_empty() {
        return false;
    }
    id.split('/').all(valid_segment)
}

pub fn valid_tag(tag: &str) -> bool {
    let b = tag.as_bytes();
    if b.is_empty() || !alnum(b[0]) {
        return false;
    }
    b[1..].iter().all(|c| alnum(*c) || *c == b'-')
}

/// Python `str.isspace`, used by `str.split()`.
pub fn is_py_space(c: char) -> bool {
    let u = c as u32;
    (0x9..=0xd).contains(&u)
        || (0x1c..=0x20).contains(&u)
        || u == 0x85
        || u == 0xa0
        || u == 0x1680
        || (0x2000..=0x200a).contains(&u)
        || (0x2028..=0x2029).contains(&u)
        || u == 0x202f
        || u == 0x205f
        || u == 0x3000
}

/// Python `text.split()` with no arguments.
pub fn py_words(text: &str) -> usize {
    let mut n = 0;
    let mut in_word = false;
    for c in text.chars() {
        if is_py_space(c) {
            in_word = false;
        } else if !in_word {
            in_word = true;
            n += 1;
        }
    }
    n
}

pub fn joined(items: &[&str]) -> String {
    items.join(", ")
}

/// What a caller most plausibly meant by text that is not an id but names
/// one: a `relatum:` ref, a path to the note file (`.swarmnotes/net/x.md`,
/// `C:\proj\.swarmnotes\net\x.md`), a `.md` ending, back slashes, quotes or
/// back ticks around it, upper case. `None` when `text` is already an id, or
/// when no such reading gives one.
pub fn cleaned_id(text: &str) -> Option<String> {
    if valid_id(text) {
        return None;
    }
    let mut id = unwrapped(text).replace('\\', "/");
    if let Some(rest) = id.strip_prefix("relatum:") {
        id = rest.to_string();
    }
    let marker = format!("{DIR_NAME}/");
    if let Some(at) = id.rfind(&marker) {
        id = id[at + marker.len()..].to_string();
    }
    let mut id = id.trim_start_matches("./").trim_matches('/').to_string();
    if id.len() > 3 && id.as_bytes()[id.len() - 3..].eq_ignore_ascii_case(b".md") {
        id.truncate(id.len() - 3);
    }
    if !valid_id(&id) {
        id = id.to_ascii_lowercase();
    }
    valid_id(&id).then_some(id)
}

/// A scope as a caller most plausibly meant it: the folder's path from the
/// store root, whatever slashes, quotes or `.swarmnotes/` prefix it came
/// with. The store root is the empty scope.
pub fn cleaned_scope(text: &str) -> String {
    let scope = unwrapped(text).replace('\\', "/");
    let marker = format!("{DIR_NAME}/");
    let scope = match scope.rfind(&marker) {
        Some(at) => &scope[at + marker.len()..],
        None if scope == DIR_NAME || scope.ends_with(&format!("/{DIR_NAME}")) => "",
        None => scope.as_str(),
    };
    let scope = scope.trim_start_matches("./").trim_matches('/');
    if scope == "." {
        String::new()
    } else {
        scope.to_string()
    }
}

/// `text` trimmed, without one pair of quotes or back ticks around it.
fn unwrapped(text: &str) -> &str {
    let text = text.trim();
    for quote in ['"', '\'', '`'] {
        if text.len() >= 2 && text.starts_with(quote) && text.ends_with(quote) {
            return text[1..text.len() - 1].trim();
        }
    }
    text
}

/// A valid id made from text that is not one (`Plan/Bad Id` gives
/// `plan/bad-id`), for the error that refuses it. `None` when nothing
/// usable is left.
pub fn suggested_id(text: &str) -> Option<String> {
    let segments: Vec<String> = unwrapped(text)
        .replace('\\', "/")
        .split('/')
        .map(|segment| {
            let segment = segment.trim();
            let (lead, rest) = match segment.strip_prefix('_') {
                Some(rest) => ("_", rest),
                None => ("", segment),
            };
            let mut out = String::new();
            for c in rest.chars().flat_map(char::to_lowercase) {
                if c.is_ascii_lowercase() || c.is_ascii_digit() {
                    out.push(c);
                } else if !out.is_empty() && !out.ends_with('-') {
                    out.push('-');
                }
            }
            format!("{lead}{}", out.trim_end_matches('-'))
        })
        .filter(|segment| !segment.is_empty())
        .collect();
    let id = segments.join("/");
    (valid_id(&id) && id != text).then_some(id)
}

/// How far apart two short texts are, in single-character edits. For
/// "did you mean" on a note id that does not exist.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = if ca == cb { prev } else { prev + 1 };
            prev = row[j + 1];
            row[j + 1] = cost.min(row[j] + 1).min(prev + 1);
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleaned_id_reads_refs_paths_and_endings() {
        for (given, want) in [
            ("relatum:net/retry", "net/retry"),
            ("net/retry.md", "net/retry"),
            (".swarmnotes/net/retry.md", "net/retry"),
            ("./.swarmnotes/net/retry.MD", "net/retry"),
            (r"C:\proj\.swarmnotes\net\retry.md", "net/retry"),
            (
                "/home/u/p/.swarmnotes/_shared/report-format.md",
                "_shared/report-format",
            ),
            ("`net/retry`", "net/retry"),
            (" \"net/retry\" ", "net/retry"),
            ("Net/Retry", "net/retry"),
            ("/net/retry/", "net/retry"),
        ] {
            assert_eq!(cleaned_id(given).as_deref(), Some(want), "{given}");
        }
        // Already an id, or nothing an id can be read from.
        for given in ["net/retry", "", "Not An Id", "net//x", "a b.md", ".md"] {
            assert_eq!(cleaned_id(given), None, "{given}");
        }
    }

    #[test]
    fn cleaned_scope_is_the_path_from_the_store_root() {
        for (given, want) in [
            ("m6/part4/", "m6/part4"),
            (".swarmnotes/m6/part4", "m6/part4"),
            (r"D:\p\.swarmnotes\m6", "m6"),
            (".swarmnotes", ""),
            ("/x/.swarmnotes/", ""),
            (".", ""),
            ("", ""),
            ("`_shared`", "_shared"),
            ("Not A Scope", "Not A Scope"),
        ] {
            assert_eq!(cleaned_scope(given), want, "{given}");
        }
    }

    #[test]
    fn suggested_id_slugs_each_segment() {
        assert_eq!(suggested_id("Plan/Bad Id").as_deref(), Some("plan/bad-id"));
        assert_eq!(
            suggested_id("_Shared/Report_Format!").as_deref(),
            Some("_shared/report-format")
        );
        assert_eq!(suggested_id("net/retry"), None);
        assert_eq!(suggested_id("///"), None);
        assert_eq!(edit_distance("economy", "econmy"), 1);
        assert_eq!(edit_distance("", "abc"), 3);
        assert_eq!(edit_distance("kitten", "sitting"), 3);
    }
}
