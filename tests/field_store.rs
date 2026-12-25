//! Relatum 1.5.0, from a field report (2026-11-27/29): a store
//! used as a working folder, a lint answer too large to return, hand-written
//! notes that silently stopped loading, and a lane's decisions file that
//! only fits a log.

use relatum::json::{self, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn scratch(tag: &str) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "relatum-field-{tag}-{}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn put(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn note(kind: &str, summary: &str) -> String {
    format!("---\nkind: {kind}\nsummary: {summary}\nauthor: lead\nupdated: 2026-11-27\n---\n\nBody of {summary}\n")
}

/// A live MCP session: send calls one at a time, between which the test
/// may change files.
struct Session {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    reader: BufReader<std::process::ChildStdout>,
    next: usize,
}

impl Session {
    fn start(cwd: &Path, env: &[(&str, &str)]) -> Session {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_relatum-mcp"));
        cmd.current_dir(cwd)
            .env_remove("SWARMNOTES_DIR")
            .env_remove("RELATUM_TOOLS")
            .env_remove("RELATUM_DISABLE")
            .env_remove("MEM_HARNESS")
            .env_remove("MEM_HARNESS_TOOL_PREFIX")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (key, value) in env {
            cmd.env(key, value);
        }
        let mut child = cmd.spawn().expect("spawn relatum-mcp");
        let stdin = child.stdin.take().unwrap();
        let reader = BufReader::new(child.stdout.take().unwrap());
        let mut session = Session {
            child,
            stdin,
            reader,
            next: 1,
        };
        session.raw(r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#);
        session
    }

    fn raw(&mut self, line: &str) -> Value {
        writeln!(self.stdin, "{line}").unwrap();
        self.stdin.flush().unwrap();
        loop {
            let mut reply = String::new();
            self.reader.read_line(&mut reply).unwrap();
            let value = json::parse(reply.trim_end()).unwrap();
            if value.get("id").is_some() {
                return value;
            }
        }
    }

    fn initialize_text(&mut self) -> String {
        let reply = self.raw(r#"{"jsonrpc":"2.0","id":99,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#);
        reply
            .get("result")
            .and_then(|r| r.get("instructions"))
            .and_then(Value::as_str)
            .unwrap()
            .to_string()
    }

    fn list(&mut self) -> Value {
        let reply = self.raw(r#"{"jsonrpc":"2.0","id":98,"method":"tools/list","params":{}}"#);
        reply
            .get("result")
            .and_then(|r| r.get("tools"))
            .cloned()
            .unwrap()
    }

    /// (isError, text, structured result if any)
    fn call(&mut self, name: &str, args: &str) -> (bool, String, Option<Value>) {
        let id = self.next;
        self.next += 1;
        let reply = self.raw(&format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"{name}","arguments":{args}}}}}"#
        ));
        let result = reply.get("result").unwrap();
        let text = result.get("content").and_then(Value::as_array).unwrap()[0]
            .get("text")
            .and_then(Value::as_str)
            .unwrap()
            .to_string();
        let error = result.get("isError").and_then(Value::as_bool).unwrap();
        let structured = result
            .get("structuredContent")
            .and_then(|s| s.get("result"))
            .cloned();
        (error, text, structured)
    }

    fn ok(&mut self, name: &str, args: &str) -> Value {
        let (error, text, value) = self.call(name, args);
        assert!(!error, "{name} {args}: {text}");
        value.unwrap()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn cli(cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_relatum"));
    cmd.args(args)
        .current_dir(cwd)
        .env_remove("SWARMNOTES_DIR")
        .env_remove("RELATUM_TOOLS")
        .env_remove("RELATUM_DISABLE")
        .env_remove("MEM_HARNESS")
        .env_remove("MEM_HARNESS_TOOL_PREFIX")
        .stdin(Stdio::null());
    for (key, value) in env {
        cmd.env(key, value);
    }
    let out = cmd.output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"),
    )
}

fn ids(listing: &Value) -> Vec<String> {
    listing
        .get("notes")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(|n| n.get("id").and_then(Value::as_str).unwrap().to_string())
        .collect()
}

fn num(value: &Value, key: &str) -> usize {
    value
        .get(key)
        .and_then(Value::as_str_number)
        .unwrap_or_else(|| panic!("{key} in {}", json::write_compact(value)))
}

/// The store the field had: real notes beside hundreds of header-less
/// working files, copies of another project's notes (kind/title/about), and
/// thousands of artefacts.
fn field_store(root: &Path) {
    let store = root.join(".swarmnotes");
    for i in 0..12 {
        put(
            &store.join(format!("m6/part4/rule-{i}.md")),
            &note("convention", &format!("Rule {i}.")),
        );
    }
    for run in 0..12 {
        for i in 0..40 {
            put(
                &store.join(format!("m6/leverage-{run}/out/report-{i}.md")),
                "# Report\n\nworking text\n",
            );
        }
        for i in 0..150 {
            put(
                &store.join(format!("m6/leverage-{run}/out/artefact-{i}.json")),
                "{}",
            );
        }
    }
    for i in 0..98 {
        put(
            &store.join(format!("m5/lead/reviews/Review_{i}.md")),
            "Review text\n",
        );
    }
    for i in 0..107 {
        put(
            &store.join(format!("m6/scratch-copy/memoria/note-{i}.md")),
            "---\nkind: insight\ntitle: Memoria\nabout: engine\n---\n\nbody\n",
        );
    }
}

#[test]
fn a_store_used_as_a_working_folder_answers_in_a_few_kilobytes() {
    let dir = scratch("summary");
    field_store(&dir);
    let mut session = Session::start(&dir, &[]);
    let started = std::time::Instant::now();
    let (_, text, value) = session.call("relatum_check", "{}");
    let took = started.elapsed();
    let value = value.unwrap();
    // 1.4.0 returned every line here: about 140 KB for this store.
    assert!(
        text.len() <= relatum::lint::SUMMARY_BYTES,
        "{} bytes: {text}",
        text.len()
    );
    assert!(took.as_secs() < 10, "{took:?}");
    assert_eq!(value.get("ok"), Some(&Value::Bool(false)));
    assert_eq!(num(&value, "notes"), 12 + 12 * 40 + 98 + 107);
    assert_eq!(num(&value, "damaged"), 12 * 40 + 98);
    let classes = value.get("classes").and_then(Value::as_array).unwrap();
    let first = &classes[0];
    assert_eq!(
        first.get("class").and_then(Value::as_str),
        Some("no header")
    );
    assert_eq!(num(first, "count"), 12 * 40 + 98);
    let fix = first.get("fix").and_then(Value::as_str).unwrap();
    assert!(
        fix.starts_with(
            "578 files have no header: if they are not notes, add their folders to .relatumignore"
        ),
        "{fix}"
    );
    assert!(!first
        .get("examples")
        .and_then(Value::as_array)
        .unwrap()
        .is_empty());
    let suggestions: Vec<&str> = value
        .get("ignore_suggestions")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(
        suggestions[0].starts_with("m6/leverage-*/"),
        "{suggestions:?}"
    );
    assert!(
        suggestions
            .iter()
            .any(|line| line.starts_with("m6/scratch-copy/")),
        "{suggestions:?}"
    );
    assert!(
        suggestions.iter().any(|line| line.starts_with("m5/")),
        "{suggestions:?}"
    );
    assert!(
        !suggestions.iter().any(|line| line.starts_with("m6/part4")),
        "{suggestions:?}"
    );

    // The full list is paged, in the shape check had before.
    let page = session.ok("relatum_check", r#"{"full":true,"limit":50}"#);
    assert_eq!(
        page.get("errors").and_then(Value::as_array).unwrap().len(),
        50
    );
    assert_eq!(num(&page, "next_offset"), 50);
    let total = num(&page, "total");
    let last = session.ok(
        "relatum_check",
        &format!(r#"{{"full":true,"offset":{},"limit":50}}"#, total - 3),
    );
    assert!(last.get("next_offset").is_none());
    let rest = last.get("errors").and_then(Value::as_array).unwrap().len()
        + last
            .get("warnings")
            .and_then(Value::as_array)
            .unwrap()
            .len();
    assert_eq!(rest, 3);
    // scope narrows to one folder.
    let part = session.ok("relatum_check", r#"{"scope":"m6/part4"}"#);
    assert_eq!(part.get("ok"), Some(&Value::Bool(true)));
    assert_eq!(num(&part, "notes"), 12);

    // Apply the suggestions: the store is clean, and the excluded files are
    // invisible to every tool.
    put(
        &dir.join(".swarmnotes/.relatumignore"),
        "# working folders\nm6/leverage-*/\nm6/scratch-copy/\n",
    );
    put(&dir.join(".swarmnotes/m5/lead/reviews/.not-notes"), "");
    let clean = session.ok("relatum_check", "{}");
    assert_eq!(
        clean.get("ok"),
        Some(&Value::Bool(true)),
        "{}",
        json::write_compact(&clean)
    );
    assert_eq!(num(&clean, "notes"), 12);
    assert_eq!(ids(&session.ok("relatum_ls", "{}")).len(), 12);
    let got = session.ok("relatum_get", r#"{"ids":["m6/leverage-1/out/report-1"]}"#);
    let error = json::write_compact(got.get("errors").unwrap());
    assert!(
        error.contains("excluded from notes") && error.contains("m6/leverage-*/"),
        "{error}"
    );
    let (is_error, text, res) = session.call("relatum_ls", r#"{"scope":"m6/scratch-copy"}"#);
    assert!(!is_error, "{text}");
    let res = res.unwrap();
    assert!(res
        .get("notes")
        .and_then(Value::as_array)
        .unwrap()
        .is_empty());
    assert!(
        res.get("why_empty")
            .and_then(Value::as_str)
            .unwrap_or("")
            .contains("excluded"),
        "{text}"
    );
    let (is_error, text, _) = session.call(
        "relatum_new",
        r#"{"id":"m6/leverage-2/out/new","kind":"finding","summary":"s","body":"b"}"#,
    );
    assert!(is_error && text.contains("would not be a note"), "{text}");
    // In a batch, an excluded id is caught before anything is written.
    let (is_error, text, _) = session.call(
        "relatum_new",
        r#"{"notes":[{"id":"m6/part4/fine","kind":"finding","summary":"s","body":"b"},{"id":"m6/scratch-copy/x","kind":"finding","summary":"s","body":"b"}]}"#,
    );
    assert!(
        is_error && text.contains("notes[1]") && text.contains("would not be a note"),
        "{text}"
    );
    assert!(!dir.join(".swarmnotes/m6/part4/fine.md").exists());
    // The CLI sees the same store.
    let (code, out, _) = cli(&dir, &["check", "--summary"], &[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.starts_with("0 errors, 0 warnings in 12 notes"), "{out}");
    drop(session);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn check_summary_and_json_on_the_cli() {
    let dir = scratch("cli-summary");
    field_store(&dir);
    let (code, out, _) = cli(&dir, &["check", "--json"], &[]);
    assert_eq!(code, 1);
    assert!(
        out.len() <= relatum::lint::SUMMARY_BYTES + 1,
        "{}",
        out.len()
    );
    let value = json::parse(out.trim_end()).unwrap();
    assert_eq!(num(&value, "damaged"), 12 * 40 + 98);
    let (code, text, _) = cli(&dir, &["check", "--summary"], &[]);
    assert_eq!(code, 1);
    assert!(
        text.contains("error no header x578: 578 files have no header"),
        "{text}"
    );
    assert!(
        text.contains("lines for .relatumignore:\n    m6/leverage-*/"),
        "{text}"
    );
    // Without a flag the full list is unchanged.
    let (_, full, _) = cli(&dir, &["check"], &[]);
    assert!(
        full.contains("error: m5/lead/reviews/Review_0: missing frontmatter\n"),
        "{}",
        &full[..200]
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_note_that_stops_loading_is_named_on_the_next_call() {
    let dir = scratch("notice");
    let store = dir.join(".swarmnotes");
    put(&store.join("m6/rule.md"), &note("constraint", "A rule."));
    put(
        &store.join("m6/broken.md"),
        "---\nkind: decision\n---\n\nno summary\n",
    );
    let mut session = Session::start(&dir, &[]);
    // First call of the session: the damaged notes already there, once.
    let first = session.ok("relatum_ls", "{}");
    let notice = json::write_compact(first.get("note_problems").unwrap());
    assert!(
        notice.contains("1 note does not load (first: m6/broken: summary is missing)"),
        "{notice}"
    );
    let again = session.ok("relatum_ls", "{}");
    assert!(
        again.get("note_problems").is_none(),
        "{}",
        json::write_compact(&again)
    );

    // A lead writes decisions by hand with title and paths: the note loads
    // (title is the summary). An unknown key is only a warning (another tool
    // may own it), so the notice does not name the note.
    put(
        &store.join("m6/x-decisions.md"),
        "---\nkind: decision\ntitle: Effects use a fixed timestep.\npaths: [crates/fx]\n---\n\nBody.\n",
    );
    // Someone breaks the rule note.
    put(
        &store.join("m6/rule.md"),
        "kind: constraint\nsummary: header lost\n\nbody\n",
    );
    let got = session.ok("relatum_get", r#"{"ids":["m6/x-decisions"]}"#);
    let problems = json::write_compact(got.get("note_problems").unwrap());
    assert!(
        problems.contains("m6/rule does not load: no header"),
        "{problems}"
    );
    assert!(!problems.contains("m6/x-decisions"), "{problems}");
    let fetched = &got.get("notes").and_then(Value::as_array).unwrap()[0];
    assert_eq!(
        fetched.get("summary").and_then(Value::as_str),
        Some("Effects use a fixed timestep.")
    );
    // An error answer carries the notice too.
    put(
        &store.join("m6/broken.md"),
        "---\nkind: decision\nstatus: weird\nsummary: s\n---\n\nb\n",
    );
    let (is_error, text, _) = session.call("relatum_get", r#"{"ids":[]}"#);
    assert!(
        is_error && text.contains("Note problems: m6/broken does not load: status `weird`"),
        "{text}"
    );
    // Lint reports the synonym and the unknown key as warnings.
    let check = session.ok("relatum_check", r#"{"full":true}"#);
    let all = json::write_compact(&check);
    let warnings = json::write_compact(check.get("warnings").unwrap());
    let errors = json::write_compact(check.get("errors").unwrap());
    assert!(
        warnings.contains("m6/x-decisions: unknown frontmatter key: paths"),
        "{all}"
    );
    assert!(!errors.contains("m6/x-decisions"), "{all}");
    assert!(
        all.contains("m6/x-decisions: title read as summary; rename the key to summary"),
        "{all}"
    );
    assert!(!all.contains("m6/x-decisions: missing summary"), "{all}");
    assert!(
        !all.contains("m6/x-decisions: unknown frontmatter key: title"),
        "{all}"
    );
    // ls shows the title as the summary too, and a rewrite keeps the extra key.
    let listing = json::write_compact(&session.ok("relatum_ls", r#"{"scope":"m6"}"#));
    assert!(
        listing.contains(
            r#""id":"m6/x-decisions","kind":"decision","summary":"Effects use a fixed timestep.""#
        ),
        "{listing}"
    );
    session.ok(
        "relatum_edit",
        r#"{"id":"m6/x-decisions","author":"lead","body":"New body."}"#,
    );
    let text = std::fs::read_to_string(store.join("m6/x-decisions.md")).unwrap();
    assert!(
        text.contains("paths: [crates/fx]") && text.contains("title: Effects use"),
        "{text}"
    );
    drop(session);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_log_takes_dated_sections_and_reads_from_the_end() {
    let dir = scratch("log");
    let mut session = Session::start(&dir, &[]);
    session.ok("relatum_new", r#"{"id":"m6/fx/log","kind":"log","summary":"Effects lane: running decisions.","body":"","author":"lead"}"#);
    for i in 0..20 {
        let body = "word ".repeat(400);
        let done = session.ok(
            "relatum_append",
            &format!(r#"{{"id":"m6/fx/log","heading":"Decision {i}","body":"{body}\n### why\nbecause {i}"}}"#),
        );
        assert_eq!(num(&done, "sections"), i + 1);
        let heading = done.get("heading").and_then(Value::as_str).unwrap();
        // YYYY-MM-DD HH:MMZ Decision i
        assert_eq!(&heading[10..11], " ");
        assert!(heading.ends_with(&format!("Z Decision {i}")), "{heading}");
    }
    let got = session.ok("relatum_get", r#"{"ids":["m6/fx/log"],"last":2}"#);
    let fetched = &got.get("notes").and_then(Value::as_array).unwrap()[0];
    assert_eq!(num(fetched, "sections"), 20);
    let body = fetched.get("body").and_then(Value::as_str).unwrap();
    assert!(
        body.starts_with("## ") && body.contains("Z Decision 18\n"),
        "{}",
        &body[..80]
    );
    assert!(body.contains("because 19") && !body.contains("Decision 17"));
    // ls names the newest section.
    let listing = json::write_compact(&session.ok("relatum_ls", r#"{"scope":"m6/fx"}"#));
    assert!(
        listing.contains(r#""last_section":""#) && listing.contains("Z Decision 19\""),
        "{listing}"
    );
    // 8,000 words and no word-budget warning: a log has none.
    let check = json::write_compact(&session.ok("relatum_check", r#"{"full":true}"#));
    assert!(!check.contains("m6/fx/log"), "{check}");
    // Mistakes say what to do.
    session.ok(
        "relatum_new",
        r#"{"id":"m6/fx/rule","kind":"decision","summary":"s","body":"b"}"#,
    );
    let (e, text, _) = session.call(
        "relatum_append",
        r#"{"id":"m6/fx/rule","heading":"h","body":"b"}"#,
    );
    assert!(
        e && text.contains("m6/fx/rule is a decision note, not a log"),
        "{text}"
    );
    let (e, text, _) = session.call(
        "relatum_append",
        r#"{"id":"m6/fx/log","heading":"h","body":"a\n## sneaky\nb"}"#,
    );
    assert!(
        e && text.contains("body line 2 starts with `## `"),
        "{text}"
    );
    // First append to a missing id creates the log with no setup step.
    let created = session.ok(
        "relatum_append",
        r#"{"id":"m6/fx/none","heading":"h","body":"b"}"#,
    );
    assert_eq!(created.get("created"), Some(&Value::Bool(true)));
    assert_eq!(num(&created, "sections"), 1);
    // A fenced ## line inside an entry is text, not a section.
    session.ok(
        "relatum_append",
        r#"{"id":"m6/fx/log","heading":"Fenced","body":"```\n## comment\n```"}"#,
    );
    let got = session.ok("relatum_get", r#"{"ids":["m6/fx/log"],"last":1}"#);
    let fetched = &got.get("notes").and_then(Value::as_array).unwrap()[0];
    assert_eq!(num(fetched, "sections"), 21);
    drop(session);
    // The CLI appends and reads the end the same way.
    let (code, out, err) = cli(
        &dir,
        &[
            "append",
            "m6/fx/log",
            "--heading",
            "From the shell",
            "--body",
            "cli body",
        ],
        &[],
    );
    assert_eq!(code, 0, "{err}");
    assert!(
        out.starts_with("m6/fx/log: ## ") && out.ends_with("Z From the shell (22 sections)\n"),
        "{out}"
    );
    let (code, out, _) = cli(&dir, &["get", "m6/fx/log", "--last", "1"], &[]);
    assert_eq!(code, 0);
    assert!(
        out.contains("(last 1 of 22 sections)\n## ") && out.contains("cli body"),
        "{out}"
    );
    assert!(!out.contains("Fenced"), "{out}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn concurrent_appends_keep_every_section() {
    let dir = scratch("log-race");
    let (code, _, err) = cli(&dir, &["init"], &[]);
    assert_eq!(code, 0, "{err}");
    let (code, _, err) = cli(
        &dir,
        &[
            "new",
            "lane/log",
            "--kind",
            "log",
            "--summary",
            "race",
            "--body",
            "start",
        ],
        &[],
    );
    assert_eq!(code, 0, "{err}");
    let workers: Vec<_> = (0..6)
        .map(|w| {
            let dir = dir.clone();
            std::thread::spawn(move || {
                for i in 0..5 {
                    let heading = format!("w{w} entry {i}");
                    let (code, _, err) = cli(
                        &dir,
                        &["append", "lane/log", "--heading", &heading, "--body", "x"],
                        &[],
                    );
                    assert_eq!(code, 0, "{err}");
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
    let text = std::fs::read_to_string(dir.join(".swarmnotes/lane/log.md")).unwrap();
    assert_eq!(text.matches("\n## ").count(), 30, "{text}");
    let leftovers: Vec<_> = std::fs::read_dir(dir.join(".swarmnotes/lane"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .filter(|name| name != "log.md")
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_first_note_creates_the_store_and_says_so_once() {
    let dir = scratch("c5");
    let mut session = Session::start(&dir, &[]);
    let first = session.ok(
        "relatum_new",
        r#"{"id":"m1/rule","kind":"constraint","summary":"s","body":"b"}"#,
    );
    let created = first.get("created_store").and_then(Value::as_str).unwrap();
    assert!(
        created.contains(".swarmnotes") && created.contains("there was no store"),
        "{created}"
    );
    assert!(dir.join(".swarmnotes/m1/rule.md").is_file());
    assert!(dir.join(".swarmnotes/_shared/report-format.md").is_file());
    let second = session.ok(
        "relatum_new",
        r#"{"id":"m1/other","kind":"constraint","summary":"s","body":"b"}"#,
    );
    assert!(second.get("created_store").is_none());
    drop(session);
    // SWARMNOTES_DIR names a folder that does not exist yet: it is created there.
    let elsewhere = dir.join("notes-elsewhere");
    let mut session = Session::start(&dir, &[("SWARMNOTES_DIR", elsewhere.to_str().unwrap())]);
    let first = session.ok(
        "relatum_new",
        r#"{"id":"m2/rule","kind":"constraint","summary":"s","body":"b"}"#,
    );
    assert!(first.get("created_store").is_some());
    assert!(elsewhere.join("m2/rule.md").is_file());
    drop(session);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn ready_says_missing_ready_or_damaged_in_one_line() {
    let dir = scratch("ready");
    let read = |env: &[(&str, &str)], want_code: i32| -> Value {
        let started = std::time::Instant::now();
        let (code, out, err) = cli(&dir, &["ready", "--json"], env);
        assert_eq!(code, want_code, "{err}");
        assert!(started.elapsed().as_secs() < 5);
        assert_eq!(out.lines().count(), 1, "{out}");
        let value = json::parse(out.trim_end()).unwrap();
        let summary = value.get("summary").and_then(Value::as_str).unwrap();
        assert!(summary.chars().count() < 160, "{summary}");
        assert_eq!(value.get("tool").and_then(Value::as_str), Some("relatum"));
        assert_eq!(
            value.get("version").and_then(Value::as_str),
            Some(relatum::VERSION)
        );
        value
    };
    let missing = read(&[], 0);
    assert_eq!(
        missing.get("state").and_then(Value::as_str),
        Some("unindexed")
    );
    assert_eq!(
        missing.get("health").and_then(Value::as_str),
        Some("UNINDEXED")
    );
    assert_eq!(missing.get("ready"), Some(&Value::Bool(false)));
    assert!(missing
        .get("summary")
        .and_then(Value::as_str)
        .unwrap()
        .contains("the first relatum_new creates it"));
    assert_eq!(
        missing.get("fix").and_then(Value::as_str),
        Some("relatum_init")
    );
    let store = dir.join(".swarmnotes");
    put(&store.join("a/rule.md"), &note("decision", "Rule."));
    put(&store.join("a/lane.md"), &note("log", "Lane."));
    let ready = read(&[], 0);
    assert_eq!(ready.get("state").and_then(Value::as_str), Some("ready"));
    assert_eq!(ready.get("ready"), Some(&Value::Bool(true)));
    assert_eq!(
        ready.get("summary").and_then(Value::as_str),
        Some("2 notes (1 rules, 1 logs)")
    );
    assert_eq!(ready.get("fix"), Some(&Value::Null));
    put(&store.join("a/hand.md"), "just text\n");
    let damaged = read(&[], 1);
    assert_eq!(
        damaged.get("state").and_then(Value::as_str),
        Some("damaged")
    );
    assert_eq!(damaged.get("health").and_then(Value::as_str), Some("ERROR"));
    assert_eq!(damaged.get("ready"), Some(&Value::Bool(false)));
    // With lint off, fix never names relatum_check.
    assert_eq!(
        read(&[("RELATUM_DISABLE", "lint")], 1).get("fix"),
        Some(&Value::Null)
    );
    assert_eq!(
        damaged.get("summary").and_then(Value::as_str),
        Some("1 of 3 notes do not load; first a/hand: no header (the file does not start with a --- line)")
    );
    assert_eq!(
        damaged.get("fix").and_then(Value::as_str),
        Some("relatum_check")
    );
    let (code, text, _) = cli(&dir, &["ready"], &[]);
    assert_eq!(code, 1);
    assert_eq!(text, "1 of 3 notes do not load; first a/hand: no header (the file does not start with a --- line)\nfix: relatum_check\n");
    // Behind the harness, the fix carries the host's prefix.
    let prefixed = read(
        &[("MEM_HARNESS", "1"), ("MEM_HARNESS_TOOL_PREFIX", "mh_")],
        1,
    );
    assert_eq!(
        prefixed.get("fix").and_then(Value::as_str),
        Some("mh_relatum_check")
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// Every tool name a session can show an agent: the tool list, the
/// instructions, and the errors and hints of common calls.
fn everything_said(env: &[(&str, &str)]) -> String {
    let dir = scratch("hints");
    let mut session = Session::start(&dir, env);
    let mut said = session.initialize_text();
    said.push_str(&json::write_compact(&session.list()));
    let calls: &[(&str, &str)] = &[
        ("relatum_ls", "{}"),
        ("relatum_get", r#"{"ids":["a/b"]}"#),
        (
            "relatum_new",
            r#"{"id":"a/b","kind":"decision","summary":"s","body":"b","author":"x"}"#,
        ),
        (
            "relatum_new",
            r#"{"id":"a/b","kind":"decision","summary":"s","body":"b"}"#,
        ),
        (
            "relatum_new",
            r#"{"id":"a/long","kind":"decision","summary":"s","body":"too long"}"#,
        ),
        ("relatum_edit", r#"{"id":"a/b","author":"y","body":"c"}"#),
        (
            "relatum_append",
            r#"{"id":"a/none","heading":"h","body":"b"}"#,
        ),
        ("relatum_ls", r#"{"scope":"zz"}"#),
    ];
    for (name, args) in calls {
        said.push_str(&session.call(name, args).1);
    }
    put(
        &dir.join(".swarmnotes/a/long.md"),
        &format!(
            "---\nkind: decision\nsummary: s\n---\n\n{}\n",
            "w ".repeat(400)
        ),
    );
    put(&dir.join(".swarmnotes/a/hand.md"), "text\n");
    said.push_str(&session.call("relatum_ls", "{}").1);
    said.push_str(&session.call("relatum_check", "{}").1);
    drop(session);
    let _ = std::fs::remove_dir_all(dir);
    said
}

#[test]
fn hints_never_name_a_tool_that_is_off() {
    let groups: &[(&str, &[&str])] = &[
        ("revise", &["relatum_edit", "relatum_supersede"]),
        ("lint", &["relatum_check"]),
        ("setup", &["relatum_init"]),
        ("log", &["relatum_append"]),
    ];
    for (group, tools) in groups {
        let said = everything_said(&[("RELATUM_DISABLE", group)]);
        for tool in *tools {
            // The refusal of a call to a tool that is off names it, by design.
            let cleaned = said.replace(&format!("tool \"{tool}\" is disabled"), "");
            assert!(
                !cleaned.contains(tool),
                "{group} off, yet {tool} is named:\n{cleaned}"
            );
        }
    }
    // Everything on: the same walk names them (so the check above can fail).
    let said = everything_said(&[]);
    for tool in [
        "relatum_edit",
        "relatum_supersede",
        "relatum_check",
        "relatum_init",
        "relatum_append",
    ] {
        assert!(said.contains(tool), "{tool}");
    }
}

#[test]
fn behind_the_harness_hints_use_the_prefix_and_drop_standalone_advice() {
    let dir = scratch("harness");
    let mut session = Session::start(
        &dir,
        &[("MEM_HARNESS", "1"), ("MEM_HARNESS_TOOL_PREFIX", "mh_")],
    );
    let (is_error, text, _) = session.call("relatum_ls", "{}");
    assert!(is_error, "{text}");
    assert!(
        text.contains("mh_relatum_new with your first note creates the store"),
        "{text}"
    );
    assert!(
        !text.contains("MCP config") && !text.contains("SWARMNOTES_DIR"),
        "{text}"
    );
    let instructions = session.initialize_text();
    assert!(!instructions.contains("SWARMNOTES_DIR"), "{instructions}");
    assert!(instructions.contains("mh_relatum_get"), "{instructions}");
    drop(session);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn read_only_tools_are_marked() {
    let tools = relatum::mcp_schema::tools(&|_| true);
    let mut marked = Vec::new();
    for tool in tools.as_array().unwrap() {
        let name = tool.get("name").and_then(Value::as_str).unwrap();
        if tool.get("annotations").and_then(|a| a.get("readOnlyHint")) == Some(&Value::Bool(true)) {
            marked.push(name.to_string());
        }
    }
    assert_eq!(marked, ["relatum_ls", "relatum_get", "relatum_check"]);
}

#[test]
fn descriptions_use_a_leads_words() {
    let tools = relatum::mcp_schema::tools(&|_| true);
    let description = |name: &str| -> String {
        tools
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool.get("name").and_then(Value::as_str) == Some(name))
            .and_then(|tool| tool.get("description"))
            .and_then(Value::as_str)
            .unwrap()
            .replace('\n', " ")
    };
    assert!(description("relatum_new").starts_with(
        "Write a rule or decision every agent must follow, cited by id instead of pasted into every brief"
    ));
    assert!(description("relatum_append").starts_with("Add to a log: a running record"));
    assert!(description("relatum_check")
        .starts_with("Find note files that are broken or are not notes"));
    assert!(description("relatum_get").contains("last: 2 returns only its last two sections"));
    for tool in tools.as_array().unwrap() {
        let text = tool.get("description").and_then(Value::as_str).unwrap();
        assert!(
            text.len() < 560,
            "{}: {} bytes",
            tool.get("name").and_then(Value::as_str).unwrap(),
            text.len()
        );
    }
}
