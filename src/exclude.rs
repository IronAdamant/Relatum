//! What is not a note: names starting with `.`, folders holding a
//! `.not-notes` marker, and the patterns in `.relatumignore` at the store
//! root. FORMAT rules: SPEC.md section 1.1.

use std::path::Path;

pub const IGNORE_FILE: &str = ".relatumignore";
pub const MARKER: &str = ".not-notes";

#[derive(Debug, Clone, PartialEq, Eq)]
struct Pattern {
    segments: Vec<String>,
    dir_only: bool,
    /// The line as written, for messages.
    line: String,
}

/// The exclusion rules of one store, read once per call.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    patterns: Vec<Pattern>,
    /// Lines that are not patterns, or a file that cannot be read. Lint
    /// reports them as warnings.
    pub problems: Vec<String>,
}

impl Filter {
    pub fn load(root: &Path) -> Filter {
        let path = root.join(IGNORE_FILE);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Filter::default(),
            Err(err) => {
                return Filter {
                    patterns: Vec::new(),
                    problems: vec![format!(
                        "{IGNORE_FILE} cannot be read ({err}); nothing is excluded by it"
                    )],
                }
            }
        };
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
        match std::str::from_utf8(bytes) {
            Ok(text) => Filter::parse(text),
            Err(_) => Filter {
                patterns: Vec::new(),
                problems: vec![format!(
                    "{IGNORE_FILE} is not UTF-8; nothing is excluded by it"
                )],
            },
        }
    }

    pub fn parse(text: &str) -> Filter {
        let mut filter = Filter::default();
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        for (index, raw) in text.lines().enumerate() {
            let line = raw.trim_matches([' ', '\t']);
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let number = index + 1;
            if line.starts_with('!') {
                filter.problems.push(format!(
                    "{IGNORE_FILE} line {number}: `{line}` is skipped; there is no negation (`!`)"
                ));
                continue;
            }
            let mut pattern = line.replace('\\', "/");
            if let Some(rest) = pattern.strip_prefix('/') {
                pattern = rest.to_string();
            }
            let dir_only = pattern.ends_with('/');
            if dir_only {
                pattern.pop();
            }
            let segments: Vec<String> = pattern.split('/').map(str::to_string).collect();
            if pattern.is_empty()
                || segments
                    .iter()
                    .any(|seg| seg.is_empty() || seg == "." || seg == "..")
            {
                filter.problems.push(format!(
                    "{IGNORE_FILE} line {number}: `{line}` is skipped; write a path under the store such as m6/scratch/"
                ));
                continue;
            }
            filter.patterns.push(Pattern {
                segments,
                dir_only,
                line: line.to_string(),
            });
        }
        filter
    }

    /// The pattern line that excludes the entry at `path` (segments from the
    /// store root), if any.
    pub fn matching(&self, path: &[&str], is_dir: bool) -> Option<&str> {
        self.patterns
            .iter()
            .find(|pattern| {
                (is_dir || !pattern.dir_only)
                    && pattern.segments.len() == path.len()
                    && pattern
                        .segments
                        .iter()
                        .zip(path)
                        .all(|(pat, name)| glob(pat, name))
            })
            .map(|pattern| pattern.line.as_str())
    }

    /// Why the note file at `rel` (segments from the root, the last one the
    /// file name with its extension) is not a note, or `None` when it is
    /// visible. Checks each parent folder for a dot name, a pattern, or the
    /// marker, then the file itself.
    pub fn why_excluded(&self, root: &Path, rel: &[&str], last_is_dir: bool) -> Option<String> {
        let mut dir = root.to_path_buf();
        for depth in 0..rel.len() {
            let name = rel[depth];
            let is_dir = depth + 1 < rel.len() || last_is_dir;
            if name.starts_with('.') {
                return Some(format!("`{name}` starts with a dot"));
            }
            if let Some(line) = self.matching(&rel[..=depth], is_dir) {
                return Some(format!("{IGNORE_FILE} line `{line}`"));
            }
            if is_dir {
                dir.push(name);
                if has_marker(&dir) {
                    return Some(format!("{} holds {MARKER}", rel[..=depth].join("/")));
                }
            }
        }
        None
    }

    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }
}

/// A folder that directly holds an entry named `.not-notes`.
pub fn has_marker(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir.join(MARKER)).is_ok()
}

/// `*` matches any run of characters within one segment; everything else is
/// literal.
pub fn glob(pattern: &str, name: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == name;
    }
    let first = parts[0];
    let last = parts[parts.len() - 1];
    if name.len() < first.len() + last.len() || !name.starts_with(first) || !name.ends_with(last) {
        return false;
    }
    let mut rest = &name[first.len()..name.len() - last.len()];
    for middle in &parts[1..parts.len() - 1] {
        match rest.find(middle) {
            Some(at) => rest = &rest[at + middle.len()..],
            None => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_stays_within_a_segment() {
        assert!(glob("leverage-*", "leverage-a"));
        assert!(glob("leverage-*", "leverage-"));
        assert!(!glob("leverage-*", "leverage"));
        assert!(glob("*.md", "x.md"));
        assert!(glob("a*b*c", "aXbYc"));
        assert!(glob("a*b*c", "abc"));
        assert!(!glob("a*b*c", "acb"));
        assert!(glob("*", "anything"));
        assert!(!glob("Scratch", "scratch"));
        assert!(!glob("ab*ba", "aba"));
    }

    #[test]
    fn the_format_examples_hold() {
        let filter = Filter::parse("# working files\n\nm6/leverage-*/\nm5/lead/reviews/\nscratch\n/drafts/*.md\n!keep\na//b\n");
        assert_eq!(filter.problems.len(), 2, "{:?}", filter.problems);
        let root = Path::new("/nonexistent-relatum-root");
        let hit = |rel: &str| {
            filter
                .why_excluded(root, &rel.split('/').collect::<Vec<_>>(), false)
                .is_some()
        };
        assert!(hit("m6/leverage-a/run.md"));
        assert!(!hit("m6/leverage.md"));
        assert!(hit("scratch/x.md"));
        assert!(!hit("m6/scratch/x.md"));
        assert!(hit("drafts/a.md"));
        assert!(!hit("drafts/sub/a.md"));
        assert!(hit("m5/lead/reviews/r1.md"));
        assert!(!hit("m5/lead/review.md"));
        assert!(hit(".hidden/n.md"));
        assert!(hit("net/.x.md"));
        assert!(!hit("net/retry.md"));
    }

    #[test]
    fn a_folder_only_pattern_never_matches_a_file() {
        let filter = Filter::parse("notes.md/\nscratch\n");
        assert!(filter.matching(&["notes.md"], false).is_none());
        assert!(filter.matching(&["scratch"], false).is_some());
        assert!(filter.matching(&["scratch"], true).is_some());
    }
}
