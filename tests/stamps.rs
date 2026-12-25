//! Relatum 1.6.0: Sigillum stamps of notes (computed from the file, never
//! stored), `expect` and `id@stamp` on get, `written` on write replies, and
//! the `source` / `source_stamp` keys a Libellus promote writes.

use relatum::json::{self, Value};
use relatum::velum::stamp::{hash, Scheme};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn scratch(tag: &str) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "relatum-stamps-{tag}-{}-{}-{}",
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

fn store(dir: &Path) -> PathBuf {
    dir.join(".swarmnotes")
}

/// One stdio session with the store at `dir`; the result of each call.
fn session(dir: &Path, calls: &[(&str, String)]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_relatum-mcp"))
        .current_dir(dir)
        .env("SWARMNOTES_DIR", store(dir))
        .env_remove("RELATUM_TOOLS")
        .env_remove("RELATUM_DISABLE")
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

fn call(dir: &Path, name: &str, args: &str) -> Value {
    session(dir, &[(name, args.to_string())]).remove(0)
}

fn text(result: &Value) -> String {
    result.get("content").and_then(Value::as_array).unwrap()[0]
        .get("text")
        .and_then(Value::as_str)
        .unwrap()
        .to_string()
}

fn is_error(result: &Value) -> bool {
    result.get("isError").and_then(Value::as_bool).unwrap()
}

fn ok(result: Value) -> Value {
    let raw = text(&result);
    assert!(!is_error(&result), "{raw}");
    let trimmed = raw.trim();
    let inner = trimmed
        .strip_prefix("<stored-data>")
        .and_then(|s| s.strip_suffix("</stored-data>"))
        .map(str::trim)
        .unwrap_or(trimmed);
    json::parse(inner).unwrap()
}

fn err(result: Value) -> String {
    assert!(is_error(&result), "expected an error: {}", text(&result));
    text(&result)
}

fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// The `sha256-c1` stamp of a note file's bytes on disk.
fn disk_stamp(dir: &Path, id: &str) -> String {
    let bytes = fs::read(store(dir).join(format!("{id}.md"))).unwrap();
    hash(&bytes, Scheme::C1).unwrap().to_string()
}

fn new_args(id: &str, body: &str) -> String {
    format!(r#"{{"id":"{id}","kind":"decision","summary":"s","body":"{body}","author":"a"}}"#)
}

/// The first note of a get reply.
fn first_note(reply: &Value) -> Value {
    reply.get("notes").and_then(Value::as_array).unwrap()[0].clone()
}

fn get(dir: &Path, args: &str) -> Value {
    ok(call(dir, "relatum_get", args))
}

#[test]
fn get_returns_the_stamp_of_the_whole_file() {
    let dir = scratch("get");
    ok(call(
        &dir,
        "relatum_new",
        &new_args("net/retry", "Backoff."),
    ));
    let note = first_note(&get(&dir, r#"{"ids":["net/retry"]}"#));
    let stamp = str_of(&note, "stamp").unwrap().to_string();
    assert!(stamp.starts_with("sha256-c1:"), "{stamp}");
    assert_eq!(stamp, disk_stamp(&dir, "net/retry"));
    // Reading does not change it, and no stamp is stored in the file.
    let again = first_note(&get(&dir, r#"{"ids":["net/retry"]}"#));
    assert_eq!(str_of(&again, "stamp"), Some(stamp.as_str()));
    let file = fs::read_to_string(store(&dir).join("net/retry.md")).unwrap();
    assert!(!file.contains("sha256"), "{file}");
    assert!(note.get("changed_since_brief").is_none());

    // A hand-written file with a BOM, CRLF and trailing spaces: the stamp
    // is c1 of the bytes on disk (Relatum reads the text normalised).
    fs::write(
        store(&dir).join("net/crlf.md"),
        "\u{feff}---\r\nkind: decision  \r\nsummary: s\r\n---\r\n\r\nBody. \r\n\r\n",
    )
    .unwrap();
    let crlf = first_note(&get(&dir, r#"{"ids":["net/crlf"]}"#));
    assert_eq!(
        str_of(&crlf, "stamp"),
        Some(disk_stamp(&dir, "net/crlf").as_str())
    );
    assert_eq!(
        str_of(&crlf, "stamp").unwrap(),
        hash(
            b"---\nkind: decision\nsummary: s\n---\n\nBody.\n",
            Scheme::C1
        )
        .unwrap()
        .to_string()
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn expect_reports_a_change_since_the_brief() {
    let dir = scratch("expect");
    ok(call(
        &dir,
        "relatum_new",
        &new_args("net/retry", "Backoff."),
    ));
    let before = str_of(&first_note(&get(&dir, r#"{"ids":["net/retry"]}"#)), "stamp")
        .unwrap()
        .to_string();

    // Unchanged: no extra fields, with expect or with id@stamp, and upper
    // case hex reads the same.
    for args in [
        format!(r#"{{"ids":["net/retry"],"expect":"{before}"}}"#),
        format!(r#"{{"ids":["net/retry@{before}"]}}"#),
        format!(r#"{{"ids":["net/retry@{before}"],"expect":"{before}"}}"#),
        format!(
            r#"{{"ids":["net/retry"],"expect":"sha256-c1:{}"}}"#,
            before["sha256-c1:".len()..].to_uppercase()
        ),
        r#"{"ids":["net/retry"],"expect":""}"#.to_string(),
        r#"{"ids":["net/retry"],"expect":null}"#.to_string(),
    ] {
        let note = first_note(&get(&dir, &args));
        assert_eq!(str_of(&note, "stamp"), Some(before.as_str()), "{args}");
        assert!(note.get("changed_since_brief").is_none(), "{args}");
        assert!(note.get("expected").is_none(), "{args}");
        assert_eq!(str_of(&note, "requested_id"), Some("net/retry"), "{args}");
    }

    ok(call(
        &dir,
        "relatum_edit",
        r#"{"id":"net/retry","author":"a","body":"Backoff with jitter."}"#,
    ));
    for args in [
        format!(r#"{{"ids":["net/retry"],"expect":"{before}"}}"#),
        format!(r#"{{"ids":["net/retry@{before}"]}}"#),
    ] {
        let note = first_note(&get(&dir, &args));
        let now = disk_stamp(&dir, "net/retry");
        assert_ne!(now, before);
        assert_eq!(str_of(&note, "stamp"), Some(now.as_str()), "{args}");
        assert_eq!(str_of(&note, "expected"), Some(before.as_str()), "{args}");
        assert_eq!(
            note.get("changed_since_brief").and_then(Value::as_bool),
            Some(true),
            "{args}"
        );
        assert_eq!(str_of(&note, "body"), Some("Backoff with jitter."));
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_bad_expect_is_an_error_never_a_change() {
    let dir = scratch("bad-expect");
    ok(call(
        &dir,
        "relatum_new",
        &new_args("net/retry", "Backoff."),
    ));
    ok(call(&dir, "relatum_new", &new_args("net/other", "Other.")));
    let stamp = disk_stamp(&dir, "net/retry");
    let other = disk_stamp(&dir, "net/other");
    let hex = &stamp["sha256-c1:".len()..];
    for (expect, needle) in [
        ("nonsense".to_string(), "expect is not a stamp"),
        ("sha256-c1:abc".to_string(), "64 hex digits"),
        (format!("sha256-c2:{hex}"), "unknown scheme"),
        (hex.to_string(), "expect is not a stamp"),
        (format!("sha256:{hex}"), "must be a sha256-c1 stamp"),
    ] {
        let message = err(call(
            &dir,
            "relatum_get",
            &format!(r#"{{"ids":["net/retry"],"expect":"{expect}"}}"#),
        ));
        assert!(message.contains(needle), "{expect}: {message}");
    }
    // expect is for one id; several are pinned one by one.
    let message = err(call(
        &dir,
        "relatum_get",
        &format!(r#"{{"ids":["net/retry","net/other"],"expect":"{stamp}"}}"#),
    ));
    assert!(message.contains("expect applies to one id"), "{message}");
    assert!(message.contains("id@stamp"), "{message}");
    // Both forms with different stamps.
    let message = err(call(
        &dir,
        "relatum_get",
        &format!(r#"{{"ids":["net/retry@{stamp}"],"expect":"{other}"}}"#),
    ));
    assert!(message.contains("give the stamp once"), "{message}");
    // expect of the wrong type.
    let message = err(call(
        &dir,
        "relatum_get",
        r#"{"ids":["net/retry"],"expect":5}"#,
    ));
    assert!(
        message.contains("invalid arguments: expect must be a string"),
        "{message}"
    );

    // A bad pin fails that id only; the other ids are still read.
    let reply = get(
        &dir,
        &format!(r#"{{"ids":["net/retry@sha256-c1:zz","net/other@{other}"]}}"#),
    );
    let notes = reply.get("notes").and_then(Value::as_array).unwrap();
    assert_eq!(notes.len(), 1);
    assert_eq!(str_of(&notes[0], "id"), Some("net/other"));
    assert!(notes[0].get("changed_since_brief").is_none());
    let errors = reply.get("errors").and_then(Value::as_array).unwrap();
    assert_eq!(errors.len(), 1);
    assert_eq!(
        str_of(&errors[0], "id"),
        Some("net/retry@sha256-c1:zz"),
        "{errors:?}"
    );
    assert!(str_of(&errors[0], "error").unwrap().contains("not a stamp"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn expect_compares_the_note_at_the_end_of_the_chain() {
    let dir = scratch("chain");
    ok(call(&dir, "relatum_new", &new_args("net/v1", "One.")));
    let v1 = disk_stamp(&dir, "net/v1");
    // Superseded after the brief: the note returned is v2, so it changed.
    ok(call(
        &dir,
        "relatum_new",
        r#"{"id":"net/v2","kind":"decision","summary":"s","body":"Two.","author":"a","supersedes":"net/v1"}"#,
    ));
    let note = first_note(&get(&dir, &format!(r#"{{"ids":["net/v1@{v1}"]}}"#)));
    assert_eq!(str_of(&note, "id"), Some("net/v2"));
    assert_eq!(str_of(&note, "requested_id"), Some("net/v1"));
    assert_eq!(
        json::write_compact(note.get("chain").unwrap()),
        r#"["net/v1","net/v2"]"#
    );
    let v2 = disk_stamp(&dir, "net/v2");
    assert_eq!(str_of(&note, "stamp"), Some(v2.as_str()));
    assert_eq!(str_of(&note, "expected"), Some(v1.as_str()));
    assert_eq!(
        note.get("changed_since_brief").and_then(Value::as_bool),
        Some(true)
    );
    // A brief written after the supersede pins the stamp get returned for
    // net/v1, which is v2's: unchanged.
    let note = first_note(&get(&dir, &format!(r#"{{"ids":["net/v1@{v2}"]}}"#)));
    assert!(note.get("changed_since_brief").is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ls_returns_stamps_only_with_bodies() {
    let dir = scratch("ls");
    ok(call(&dir, "relatum_new", &new_args("m/a", "A.")));
    let plain = ok(call(&dir, "relatum_ls", r#"{"scope":"m"}"#));
    assert!(!json::write_compact(&plain).contains("stamp"));
    let listed = ok(call(
        &dir,
        "relatum_ls",
        r#"{"scope":"m","include_bodies":true}"#,
    ));
    let note = &listed.get("notes").and_then(Value::as_array).unwrap()[0];
    assert_eq!(
        str_of(note, "stamp"),
        Some(disk_stamp(&dir, "m/a").as_str())
    );
    let _ = fs::remove_dir_all(&dir);
}

/// Each `{ref, stamp}` of a write reply's `written`, checked against the
/// file on disk.
fn written(dir: &Path, reply: &Value) -> Vec<String> {
    reply
        .get("written")
        .and_then(Value::as_array)
        .expect("written")
        .iter()
        .map(|item| {
            let reference = str_of(item, "ref").unwrap();
            let id = reference.strip_prefix("relatum:").unwrap();
            assert_eq!(
                str_of(item, "stamp"),
                Some(disk_stamp(dir, id).as_str()),
                "{reference}"
            );
            reference.to_string()
        })
        .collect()
}

#[test]
fn write_replies_carry_each_written_notes_ref_and_stamp() {
    let dir = scratch("writes");
    let made = ok(call(&dir, "relatum_new", &new_args("w/a", "A.")));
    assert_eq!(written(&dir, &made), ["relatum:w/a"]);
    let edited = ok(call(
        &dir,
        "relatum_edit",
        r#"{"id":"w/a","author":"a","summary":"better"}"#,
    ));
    assert_eq!(written(&dir, &edited), ["relatum:w/a"]);
    ok(call(&dir, "relatum_new", &new_args("w/b", "B.")));
    let superseded = ok(call(
        &dir,
        "relatum_supersede",
        r#"{"old":"w/a","new":"w/b"}"#,
    ));
    // supersede writes only the old note (its status).
    assert_eq!(written(&dir, &superseded), ["relatum:w/a"]);
    assert_eq!(str_of(&superseded, "old"), Some("w/a"));
    ok(call(
        &dir,
        "relatum_new",
        r#"{"id":"w/log","kind":"log","summary":"s","body":"","author":"a"}"#,
    ));
    let appended = ok(call(
        &dir,
        "relatum_append",
        r#"{"id":"w/log","heading":"h","body":"x"}"#,
    ));
    assert_eq!(written(&dir, &appended), ["relatum:w/log"]);
    // The stamp a write returns is the stamp a get returns.
    let got = first_note(&get(&dir, r#"{"ids":["w/log"]}"#));
    let stamp = appended.get("written").and_then(Value::as_array).unwrap()[0]
        .get("stamp")
        .cloned();
    assert_eq!(got.get("stamp").cloned(), stamp);
    let _ = fs::remove_dir_all(&dir);
}

fn lint_lines(dir: &Path) -> Vec<String> {
    relatum::lint::lint(&store(dir), "")
        .unwrap()
        .issues
        .iter()
        .map(|issue| {
            format!(
                "{} [{}] {}",
                issue.severity.word(),
                issue.class,
                issue.message
            )
        })
        .collect()
}

const PROMOTED: &str = "---\nkind: finding\nsummary: Retry q\nauthor: main\nupdated: 2026-12-06\nsource: libellus:main/retry-q\nsource_stamp: sha256-c1:5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03\n---\n\nBody.\n";

#[test]
fn source_and_source_stamp_are_known_keys_and_checked() {
    let dir = scratch("source");
    fs::create_dir_all(store(&dir).join("p")).unwrap();
    fs::write(store(&dir).join("p/ok.md"), PROMOTED).unwrap();
    assert_eq!(lint_lines(&dir), Vec::<String>::new());

    let bad = |source: &str, stamp: &str| {
        PROMOTED.replace("libellus:main/retry-q", source).replace(
            "sha256-c1:5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03",
            stamp,
        )
    };
    let good_stamp = "sha256-c1:5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03";
    let cases = [
        ("no-colon", bad("libellus", good_stamp), "bad source"),
        ("bad-tool", bad("Libellus:main/x", good_stamp), "bad source"),
        ("empty-ref", bad("libellus:", good_stamp), "bad source"),
        ("list", bad("[a, b]", good_stamp), "bad source"),
        (
            "long-ref",
            bad(&format!("libellus:{}", "x".repeat(201)), good_stamp),
            "bad source",
        ),
        (
            "bare-hex",
            bad("libellus:main/x", &good_stamp["sha256-c1:".len()..]),
            "bad source_stamp",
        ),
        (
            "unknown-scheme",
            bad("libellus:main/x", &good_stamp.replace("c1", "c9")),
            "bad source_stamp",
        ),
        (
            "short",
            bad("libellus:main/x", "sha256-c1:abc"),
            "bad source_stamp",
        ),
    ];
    for (name, text, _) in &cases {
        fs::write(store(&dir).join(format!("p/{name}.md")), text).unwrap();
    }
    let lines = lint_lines(&dir);
    for (name, _, class) in &cases {
        let issues: Vec<_> = relatum::lint::lint(&store(&dir), "")
            .unwrap()
            .issues
            .into_iter()
            .filter(|issue| issue.id == format!("p/{name}"))
            .collect();
        assert_eq!(issues.len(), 1, "{name}: {lines:?}");
        assert_eq!(issues[0].class, *class, "{name}");
        assert_eq!(issues[0].severity, relatum::lint::Severity::Error, "{name}");
    }
    // A malformed source never stops the note from loading.
    let note = first_note(&get(&dir, r#"{"ids":["p/no-colon"]}"#));
    assert_eq!(str_of(&note, "summary"), Some("Retry q"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rewrites_keep_source_and_source_stamp() {
    let dir = scratch("keep");
    fs::create_dir_all(store(&dir).join("p")).unwrap();
    fs::write(store(&dir).join("p/promoted.md"), PROMOTED).unwrap();
    ok(call(
        &dir,
        "relatum_edit",
        r#"{"id":"p/promoted","author":"main","body":"Edited."}"#,
    ));
    ok(call(&dir, "relatum_new", &new_args("p/next", "Next.")));
    ok(call(
        &dir,
        "relatum_supersede",
        r#"{"old":"p/promoted","new":"p/next"}"#,
    ));
    // Relatum writes CRLF on Windows (meta.rs); compare as LF.
    let file = fs::read_to_string(store(&dir).join("p/promoted.md"))
        .unwrap()
        .replace("\r\n", "\n");
    assert!(file.contains("\nsource: libellus:main/retry-q\n"), "{file}");
    assert!(
        file.contains("\nsource_stamp: sha256-c1:5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03\n"),
        "{file}"
    );
    assert!(file.contains("\nstatus: superseded\n"), "{file}");
    assert_eq!(lint_lines(&dir), Vec::<String>::new());
    let _ = fs::remove_dir_all(&dir);
}

fn cli(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_relatum"))
        .args(args)
        .current_dir(dir)
        .env("SWARMNOTES_DIR", store(dir))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8(out.stdout).unwrap().replace("\r\n", "\n"),
        String::from_utf8(out.stderr).unwrap().replace("\r\n", "\n"),
    )
}

#[test]
fn cli_get_prints_one_stamp_line_when_asked() {
    let dir = scratch("cli");
    ok(call(
        &dir,
        "relatum_new",
        &new_args("net/retry", "Backoff."),
    ));
    ok(call(&dir, "relatum_new", &new_args("net/other", "Other.")));
    let stamp = disk_stamp(&dir, "net/retry");
    let other = disk_stamp(&dir, "net/other");
    let heading = "## net/retry (decision) \u{2014} s\n";

    // Without --stamp or an expectation the output is as before.
    let (code, out, _) = cli(&dir, &["get", "net/retry"]);
    assert_eq!(code, 0);
    assert_eq!(out, format!("{heading}Backoff.\n"));

    let (code, out, _) = cli(&dir, &["get", "net/retry", "--stamp"]);
    assert_eq!(code, 0);
    assert_eq!(out, format!("{heading}(stamp: {stamp})\nBackoff.\n"));

    for args in [
        vec![
            "get".to_string(),
            "net/retry".into(),
            "--expect".into(),
            stamp.clone(),
        ],
        vec!["get".to_string(), format!("net/retry@{stamp}")],
    ] {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let (code, out, err) = cli(&dir, &args);
        assert_eq!(code, 0, "{err}");
        assert_eq!(
            out,
            format!("{heading}(stamp: {stamp}, unchanged since brief)\nBackoff.\n")
        );
    }
    let (code, out, _) = cli(&dir, &["get", "net/retry", "--expect", &other]);
    assert_eq!(code, 0);
    assert_eq!(
        out,
        format!("{heading}(changed since brief: stamp {stamp}, expected {other})\nBackoff.\n")
    );

    // Usage errors (exit 2): a bad stamp, several ids, two stamps.
    for (args, needle) in [
        (
            vec!["get", "net/retry", "--expect", "x"],
            "argument --expect: expect is not a stamp",
        ),
        (
            vec!["get", "net/retry", "net/other", "--expect", &stamp],
            "argument --expect: applies to one id",
        ),
    ] {
        let (code, _, err) = cli(&dir, &args);
        assert_eq!(code, 2, "{err}");
        assert!(err.contains(needle), "{err}");
    }
    let pinned = format!("net/retry@{stamp}");
    let (code, _, err) = cli(&dir, &["get", &pinned, "--expect", &other]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("pins a different stamp"), "{err}");

    // A bad pin fails that id (exit 1); the others still print.
    let (code, out, err) = cli(&dir, &["get", "net/retry@sha256:00", "net/other"]);
    assert_eq!(code, 1);
    assert!(err.contains("net/retry@...: "), "{err}");
    assert!(out.contains("## net/other"), "{out}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ids_never_contain_at() {
    // The id grammar (SPEC section 2) has no `@`, so id@stamp splits on the
    // last `@` without ambiguity.
    assert!(!relatum::grammar::valid_id("net/a@b"));
    assert!(!relatum::grammar::SEGMENT.contains('@'));
    assert_eq!(
        relatum::stamp::split_pinned("net/a@sha256-c1:00"),
        ("net/a", Some("sha256-c1:00"))
    );
    assert_eq!(relatum::stamp::split_pinned("net/a"), ("net/a", None));
}
