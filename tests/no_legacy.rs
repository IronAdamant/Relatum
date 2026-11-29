//! Relatum is the Rust binary. The old Python implementation (Examen) is not
//! part of this repository: nothing may fetch, install, start or compare
//! against it, or name the tag or branch it used to live on. This test walks
//! the repository and fails if anything brings it back.

use std::fs;
use std::path::{Path, PathBuf};

/// Text that only appears when something fetches, installs or starts the
/// old implementation. Joined at run time so this file does not match itself.
fn banned() -> Vec<String> {
    [
        ["python", "-legacy"].concat(),
        ["setup", "-python"].concat(),
        ["PARITY", "_PYTHON"].concat(),
        ["examen", "_mcp"].concat(),
        ["examen", ".py"].concat(),
        ["pip", " install"].concat(),
        ["python", " -m"].concat(),
        ["python3", " "].concat(),
        ["Command::new(\"py", "thon"].concat(),
        ["PYTHON", "PATH"].concat(),
    ]
    .to_vec()
}

/// Product uses that are allowed, by path and text: the README test checks
/// that the README does not tell anyone to pip-install the old package.
const ALLOWED: [(&str, &str); 1] = [("tests/notes.rs", "pip install")];

/// Top-level folders and files that hold code, scripts, workflows, tests,
/// examples, benchmarks and docs.
const ROOTS: [&str; 9] = [
    ".github",
    "src",
    "tests",
    "examples",
    "bench",
    "npm",
    "skills",
    "templates",
    "Cargo.toml",
];

fn walk(path: &Path, found: &mut Vec<PathBuf>) {
    if path.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            walk(&entry.unwrap().path(), found);
        }
    } else {
        found.push(path.to_path_buf());
    }
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/")
}

#[test]
fn nothing_fetches_installs_or_starts_the_old_python_implementation() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for top in ROOTS {
        walk(&root.join(top), &mut files);
    }
    // Docs, except the CHANGELOG, whose old entries are history.
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if name.ends_with(".md") && name != "CHANGELOG.md" {
            files.push(path);
        }
    }
    let mut hits = Vec::new();
    for path in &files {
        let rel = relative(root, path);
        if rel == "tests/no_legacy.rs" {
            continue;
        }
        if rel.ends_with(".py") {
            hits.push(format!("{rel}: a Python file"));
        }
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        for word in banned() {
            let allowed = ALLOWED.iter().any(|(p, w)| *p == rel && *w == word);
            if !allowed && text.contains(&word) {
                hits.push(format!("{rel}: {word:?}"));
            }
        }
    }
    assert!(
        hits.is_empty(),
        "the old implementation is not used in this repository; remove:\n{}",
        hits.join("\n")
    );
    // The walk really covered the places that used to start it.
    for must in [".github/workflows/ci.yml", "bench/bench.rs", "Cargo.toml"] {
        assert!(
            files.iter().any(|path| relative(root, path) == must),
            "{must}"
        );
    }
}

#[test]
fn the_guard_sees_what_it_bans() {
    let ci_line = ["git fetch origin tag pre-rust-", "python-legacy"].concat();
    assert!(banned().iter().any(|word| ci_line.contains(word.as_str())));
    let step = ["uses: actions/setup", "-python@v5"].concat();
    assert!(banned().iter().any(|word| step.contains(word.as_str())));
    let spawn = ["Command::new(\"py", "thon3\")"].concat();
    assert!(banned().iter().any(|word| spawn.contains(word.as_str())));
}
