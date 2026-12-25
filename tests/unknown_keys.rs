//! Relatum 1.7.0: the cross-tool compatibility rule (Sigillum
//! docs/WIRING.md). Frontmatter keys Relatum does not recognise load, are
//! kept verbatim and in order on every rewrite (edit, supersede, append),
//! and are a lint warning, never an error. Bad values of known keys stay
//! errors. Files are compared as LF: Relatum writes CRLF on Windows.

use relatum::json::{self, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn scratch(tag: &str) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "relatum-unknown-{tag}-{}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(dir.join(".swarmnotes")).unwrap();
    dir
}

fn note_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(".swarmnotes").join(format!("{id}.md"))
}

fn put(dir: &Path, id: &str, text: &str) {
    let path = note_path(dir, id);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// The note file as LF text.
fn read(dir: &Path, id: &str) -> String {
    fs::read_to_string(note_path(dir, id))
        .unwrap()
        .replace("\r\n", "\n")
}

/// The value of the `updated:` line a rewrite wrote.
fn updated_of(text: &str) -> String {
    let line = text
        .lines()
        .find(|line| line.starts_with("updated: "))
        .expect("an updated line");
    let date = line["updated: ".len()..].to_string();
    assert!(relatum::clock::valid_date(&date), "{date}");
    date
}

/// One stdio session with the store at `dir`; the result of each call.
fn session(dir: &Path, calls: &[(&str, &str)]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_relatum-mcp"))
        .current_dir(dir)
        .env("SWARMNOTES_DIR", dir.join(".swarmnotes"))
        .env_remove("RELATUM_TOOLS")
        .env_remove("RELATUM_DISABLE")
        .env_remove("MEM_HARNESS")
        .env_remove("MEM_HARNESS_TOOL_PREFIX")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn relatum-mcp");
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut send = |line: String| -> Value {
        writeln!(stdin, "{line}").unwrap();
        stdin.flush().unwrap();
        let mut reply = String::new();
        reader.read_line(&mut reply).unwrap();
        json::parse(reply.trim_end()).unwrap()
    };
    send(r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#.to_string());
    let results = calls
        .iter()
        .enumerate()
        .map(|(i, (name, args))| {
            let reply = send(format!(
                r#"{{"jsonrpc":"2.0","id":{},"method":"tools/call","params":{{"name":"{name}","arguments":{args}}}}}"#,
                i + 1
            ));
            reply.get("result").cloned().expect("result")
        })
        .collect();
    drop(stdin);
    child.wait().unwrap();
    results
}

/// The parsed reply of one successful call.
fn ok(dir: &Path, name: &str, args: &str) -> Value {
    let result = session(dir, &[(name, args)]).remove(0);
    let text = result.get("content").and_then(Value::as_array).unwrap()[0]
        .get("text")
        .and_then(Value::as_str)
        .unwrap()
        .to_string();
    assert!(
        !result.get("isError").and_then(Value::as_bool).unwrap(),
        "{name}: {text}"
    );
    let trimmed = text.trim();
    let inner = trimmed
        .strip_prefix("<stored-data>")
        .and_then(|s| s.strip_suffix("</stored-data>"))
        .map(str::trim)
        .unwrap_or(trimmed);
    json::parse(inner).unwrap()
}

fn cli(dir: &Path, args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_relatum"))
        .args(args)
        .current_dir(dir)
        .env("SWARMNOTES_DIR", dir.join(".swarmnotes"))
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
    )
}

/// A header another tool wrote into: unknown keys before, between and after
/// the known ones, odd spacing, a list Relatum would print differently, a
/// comment, a blank line, and a repeated unknown key.
const HEADER_TOP: &str = "---\nkind: decision\nx-owner:   lane-3  \nsummary: Retries back off.\n# owned by the harness\npaths: [crates/fx,crates/ui]\n\nauthor: lead\nstamp:sha256-c1:0000\n";
const HEADER_END: &str = "x-owner: again\n---\n";

fn hand_note(updated: &str, body: &str) -> String {
    format!("{HEADER_TOP}updated: {updated}\n{HEADER_END}\n{body}\n")
}

#[test]
fn a_note_with_unknown_keys_loads_in_get_and_ls() {
    let dir = scratch("load");
    put(&dir, "m1/rule", &hand_note("2026-11-27", "Body."));
    let got = ok(&dir, "relatum_get", r#"{"ids":["m1/rule"]}"#);
    let note = &got.get("notes").and_then(Value::as_array).unwrap()[0];
    assert_eq!(
        note.get("summary").and_then(Value::as_str),
        Some("Retries back off.")
    );
    assert!(got
        .get("errors")
        .is_none_or(|errors| errors.as_array().is_some_and(<[Value]>::is_empty)));
    let listing = json::write_compact(&ok(&dir, "relatum_ls", r#"{"scope":"m1"}"#));
    assert!(listing.contains(r#""id":"m1/rule""#), "{listing}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn edit_keeps_unknown_keys_verbatim_and_in_order() {
    let dir = scratch("edit");
    put(&dir, "m1/rule", &hand_note("2026-11-27", "Old body."));
    let done = ok(
        &dir,
        "relatum_edit",
        r#"{"id":"m1/rule","author":"lead","body":"New body."}"#,
    );
    let today = done.get("updated").and_then(Value::as_str).unwrap();
    assert_eq!(read(&dir, "m1/rule"), hand_note(today, "New body."));

    // A summary edit rewrites summary in place; the rest stays.
    ok(
        &dir,
        "relatum_edit",
        r#"{"id":"m1/rule","author":"lead","summary":"Retries back off, capped."}"#,
    );
    let text = read(&dir, "m1/rule");
    let want = hand_note(&updated_of(&text), "New body.").replace(
        "summary: Retries back off.",
        "summary: Retries back off, capped.",
    );
    assert_eq!(text, want);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn edit_adding_and_removing_tags_leaves_unknown_keys_alone() {
    let dir = scratch("tags");
    put(&dir, "m1/rule", &hand_note("2026-11-27", "Body."));
    ok(
        &dir,
        "relatum_edit",
        r#"{"id":"m1/rule","author":"lead","tags":["net","retry"]}"#,
    );
    let text = read(&dir, "m1/rule");
    let updated = updated_of(&text);
    // A field the header did not have goes after its last line.
    let want = format!(
        "{HEADER_TOP}updated: {updated}\n{}tags: [net, retry]\n---\n\nBody.\n",
        HEADER_END.trim_end_matches("---\n")
    );
    assert_eq!(text, want);
    ok(
        &dir,
        "relatum_edit",
        r#"{"id":"m1/rule","author":"lead","tags":[]}"#,
    );
    let text = read(&dir, "m1/rule");
    assert_eq!(text, hand_note(&updated_of(&text), "Body."));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn supersede_keeps_unknown_keys_on_the_old_note() {
    let dir = scratch("supersede");
    put(&dir, "m1/rule", &hand_note("2026-11-27", "Body."));
    ok(
        &dir,
        "relatum_new",
        r#"{"id":"m1/rule-v2","kind":"decision","summary":"s","body":"b","author":"lead"}"#,
    );
    ok(
        &dir,
        "relatum_supersede",
        r#"{"old":"m1/rule","new":"m1/rule-v2"}"#,
    );
    let text = read(&dir, "m1/rule");
    let want = format!(
        "{HEADER_TOP}updated: {}\n{}status: superseded\nsuperseded_by: m1/rule-v2\n---\n\nBody.\n",
        updated_of(&text),
        HEADER_END.trim_end_matches("---\n")
    );
    assert_eq!(text, want);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn new_with_supersedes_keeps_unknown_keys_and_a_status_in_place() {
    let dir = scratch("new-supersedes");
    // status already in the header: rewritten where it stands.
    let old = "---\nkind: decision\nstatus: active\nx-lane: m1\nsummary: s\nauthor: lead\nupdated: 2026-11-27\n---\n\nBody.\n";
    put(&dir, "m1/rule", old);
    ok(
        &dir,
        "relatum_new",
        r#"{"id":"m1/rule-v2","kind":"decision","summary":"s","body":"b","author":"lead","supersedes":"m1/rule"}"#,
    );
    let text = read(&dir, "m1/rule");
    let want = format!(
        "---\nkind: decision\nstatus: superseded\nx-lane: m1\nsummary: s\nauthor: lead\nupdated: {}\nsuperseded_by: m1/rule-v2\n---\n\nBody.\n",
        updated_of(&text)
    );
    assert_eq!(text, want);

    // The batch form takes the same path.
    put(&dir, "m1/other", &hand_note("2026-11-27", "Body."));
    ok(
        &dir,
        "relatum_new",
        r#"{"notes":[{"id":"m1/other-v2","kind":"decision","summary":"s","body":"b","author":"lead","supersedes":"m1/other"}]}"#,
    );
    let text = read(&dir, "m1/other");
    assert!(
        text.starts_with(HEADER_TOP) && text.contains("x-owner: again\nstatus: superseded\n"),
        "{text}"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn append_keeps_unknown_keys_on_a_log() {
    let dir = scratch("append");
    let top = HEADER_TOP.replace("kind: decision", "kind: log");
    put(
        &dir,
        "m1/log",
        &format!("{top}updated: 2026-11-27\n{HEADER_END}\nPreamble.\n"),
    );
    let done = ok(
        &dir,
        "relatum_append",
        r#"{"id":"m1/log","heading":"First","body":"Did a thing."}"#,
    );
    let heading = done.get("heading").and_then(Value::as_str).unwrap();
    let today = done.get("updated").and_then(Value::as_str).unwrap();
    assert_eq!(
        read(&dir, "m1/log"),
        format!("{top}updated: {today}\n{HEADER_END}\nPreamble.\n\n## {heading}\nDid a thing.\n")
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn unknown_keys_are_lint_warnings_not_errors() {
    let dir = scratch("lint");
    put(
        &dir,
        "m1/rule",
        "---\nkind: decision\nsummary: s\nauthor: lead\nupdated: 2026-11-27\nstamp: sha256-c1:0000\nx-lane: [a, b]\n---\n\nBody.\n",
    );
    let (code, out) = cli(&dir, &["check"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("m1/rule: unknown frontmatter key: stamp"),
        "{out}"
    );
    assert!(
        out.contains("m1/rule: unknown frontmatter key: x-lane"),
        "{out}"
    );

    let summary = ok(&dir, "relatum_check", "{}");
    assert_eq!(summary.get("ok").and_then(Value::as_bool), Some(true));
    assert_eq!(
        summary.get("errors").and_then(Value::as_str_number),
        Some(0)
    );
    assert_eq!(
        summary.get("warnings").and_then(Value::as_str_number),
        Some(2)
    );
    let full = ok(&dir, "relatum_check", r#"{"full":true}"#);
    let warnings = json::write_compact(full.get("warnings").unwrap());
    assert!(
        warnings.contains("m1/rule: unknown frontmatter key: x-lane"),
        "{warnings}"
    );
    assert_eq!(
        full.get("errors")
            .and_then(Value::as_array)
            .map(<[Value]>::len),
        Some(0)
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn bad_values_of_known_keys_stay_errors_beside_unknown_keys() {
    let dir = scratch("known");
    put(
        &dir,
        "m1/rule",
        "---\nkind: decision\nsummary: s\nauthor: lead\nupdated: someday\nsource: not a pointer\nx-lane: m1\n---\n\nBody.\n",
    );
    let (code, out) = cli(&dir, &["check"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("m1/rule: updated must be YYYY-MM-DD"), "{out}");
    let summary = ok(&dir, "relatum_check", "{}");
    assert_eq!(summary.get("ok").and_then(Value::as_bool), Some(false));
    assert_eq!(
        summary.get("errors").and_then(Value::as_str_number),
        Some(2)
    );
    assert_eq!(
        summary.get("warnings").and_then(Value::as_str_number),
        Some(1)
    );
    // A bad status still stops the note from loading.
    put(
        &dir,
        "m1/broken",
        "---\nkind: decision\nsummary: s\nstatus: stale\nx-lane: m1\n---\n\nBody.\n",
    );
    let (code, out) = cli(&dir, &["check"]);
    assert_eq!(code, 1);
    assert!(out.contains("m1/broken: status must be one of"), "{out}");
    let _ = fs::remove_dir_all(dir);
}
