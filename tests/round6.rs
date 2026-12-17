//! Round 6 regressions covering:
//! 1. High-failure-rate MCP argument shapes (`id`/`ids`, JSON-array string, `.md`/path cleaning,
//!    partial matches with hints, fitted long summaries, unknown parameter warnings, `why_empty`).
//! 2. Amendments (`amends`/`amended_by`, top-of-note banner on `get`, dangling checks, immutable refusal).
//! 3. Hardened immutable lock (replay-proof unlock payload, OS-account signers file ignoring
//!    `HOME`/`USERPROFILE`, absolute system `ssh-keygen` ignoring `PATH`/`SIGILLUM_BIN`,
//!    `ready --json` fields, `check` failing with Error after bad-path tamper).
//! 4. Finding 12 (no short-H2 warning; `sections` single type) & Finding 13 (`join_scope_path`).

use relatum::json::{self, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn scratch(tag: &str) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "relatum-r6-{tag}-{}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn mcp_calls(dir: &Path, env: &[(&str, &str)], calls: &[(&str, &str)]) -> Vec<Value> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_relatum-mcp"));
    cmd.current_dir(dir)
        .env("SWARMNOTES_DIR", dir.join(".swarmnotes"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","id":0,"method":"initialize","params":{{}}}}"#
    )
    .unwrap();
    for (i, (name, args)) in calls.iter().enumerate() {
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":{},"method":"tools/call","params":{{"name":"{name}","arguments":{args}}}}}"#,
            i + 1
        )
        .unwrap();
    }
    drop(stdin);
    let reader = BufReader::new(child.stdout.take().unwrap());
    let lines: Vec<String> = reader.lines().map(|l| l.unwrap()).collect();
    let status = child.wait().unwrap();
    assert!(status.success(), "{status}");
    lines[1..]
        .iter()
        .map(|line| {
            json::parse(line)
                .unwrap()
                .get("result")
                .cloned()
                .expect("rpc result")
        })
        .collect()
}

fn cli(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_relatum"));
    cmd.args(args)
        .current_dir(dir)
        .env("SWARMNOTES_DIR", dir.join(".swarmnotes"))
        .stdin(Stdio::null());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn result_ok(res: &Value) -> Value {
    assert_eq!(
        res.get("isError").and_then(Value::as_bool),
        Some(false),
        "{}",
        json::write_compact(res)
    );
    res.get("structuredContent")
        .and_then(|s| s.get("result"))
        .cloned()
        .expect("structuredContent.result")
}

fn result_text(res: &Value) -> String {
    res.get("content")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|item| item.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

#[test]
fn item1_get_accepts_id_json_array_string_paths_and_partial_matches() {
    let dir = scratch("item1");
    let res = mcp_calls(
        &dir,
        &[],
        &[
            (
                "relatum_new",
                r#"{"id":"m6/part4/economy","kind":"decision","summary":"Economy rule","body":"Keep budget tight.","author":"lead"}"#,
            ),
            (
                "relatum_new",
                r#"{"id":"m6/part4/rules","kind":"constraint","summary":"Core rule","body":"Never skip tests.","author":"lead"}"#,
            ),
            // 1) `id` instead of `ids`
            ("relatum_get", r#"{"id":"m6/part4/economy"}"#),
            // 2) JSON array sent as a string
            (
                "relatum_get",
                r#"{"ids":"[\"m6/part4/economy\", \"m6/part4/rules\"]"}"#,
            ),
            // 3) Single id string in `ids`
            ("relatum_get", r#"{"ids":"m6/part4/economy"}"#),
            // 4) `.md` suffix, `.swarmnotes/` prefix, and Windows path with spaces
            (
                "relatum_get",
                r#"{"ids":["m6/part4/economy.md","D:\\My Repo\\.swarmnotes\\m6\\part4\\rules.md"]}"#,
            ),
            // 5) Partial match: found note returned + missing typo + folder hint
            (
                "relatum_get",
                r#"{"ids":["m6/part4/economy","m6/part4/econmy","m6/part4"]}"#,
            ),
            // 6) Unknown extra param on new warns rather than failing
            (
                "relatum_new",
                r#"{"id":"m6/part4/extra","kind":"finding","summary":"Found it","body":"Details.","author":"lead","priority":"high"}"#,
            ),
            // 7) Missing required params with aliases gives exact rename hint
            (
                "relatum_new",
                r#"{"id":"m6/part4/bad","kind":"finding","title":"Oops","content":"Body."}"#,
            ),
            // 8) Append to a non-log note gives exact next call
            (
                "relatum_append",
                r#"{"id":"m6/part4/economy","heading":"Update","body":"Note."}"#,
            ),
            // 9) ls with scope naming a note returns that note + warning
            ("relatum_ls", r#"{"scope":"m6/part4/economy"}"#),
            // 10) ls with nonexistent scope returns why_empty
            ("relatum_ls", r#"{"scope":"missing/scope"}"#),
        ],
    );

    result_ok(&res[0]);
    result_ok(&res[1]);

    // 1) id
    let r2 = result_ok(&res[2]);
    assert_eq!(r2.get("notes").and_then(Value::as_array).unwrap().len(), 1);
    assert_eq!(
        r2.get("notes").and_then(Value::as_array).unwrap()[0]
            .get("id")
            .and_then(Value::as_str),
        Some("m6/part4/economy")
    );

    // 2) JSON array in string
    let r3 = result_ok(&res[3]);
    assert_eq!(r3.get("notes").and_then(Value::as_array).unwrap().len(), 2);

    // 3) Single id string
    let r4 = result_ok(&res[4]);
    assert_eq!(r4.get("notes").and_then(Value::as_array).unwrap().len(), 1);

    // 4) Cleaned `.md` and path with spaces
    let r5 = result_ok(&res[5]);
    assert_eq!(r5.get("notes").and_then(Value::as_array).unwrap().len(), 2);
    assert!(
        json::write_compact(r5.get("warnings").unwrap()).contains("cleaned id"),
        "{}",
        json::write_compact(&r5)
    );

    // 5) Partial match with hints
    let r6 = result_ok(&res[6]);
    assert_eq!(r6.get("notes").and_then(Value::as_array).unwrap().len(), 1);
    let errs = json::write_compact(r6.get("errors").unwrap());
    assert!(errs.contains("closest: m6/part4/economy"), "{errs}");
    assert!(errs.contains("is a folder of 2 notes"), "{errs}");

    // 6) Unknown extra param warns
    let r7 = result_ok(&res[7]);
    assert!(
        json::write_compact(r7.get("warnings").unwrap())
            .contains("ignored unknown argument: priority"),
        "{}",
        json::write_compact(&r7)
    );

    // 7) Alias hint
    assert_eq!(res[8].get("isError"), Some(&Value::Bool(true)));
    let txt8 = result_text(&res[8]);
    assert!(
        txt8.contains("use summary instead of title")
            && txt8.contains("use body instead of content"),
        "{txt8}"
    );

    // 8) Append to non-log
    assert_eq!(res[9].get("isError"), Some(&Value::Bool(true)));
    let txt9 = result_text(&res[9]);
    assert!(
        txt9.contains("not a log") && txt9.contains("m6/part4/economy-log"),
        "{txt9}"
    );

    // 9) ls scope naming a note
    let r10 = result_ok(&res[10]);
    assert_eq!(r10.get("notes").and_then(Value::as_array).unwrap().len(), 1);
    assert!(
        json::write_compact(r10.get("warnings").unwrap()).contains("is a note, not a folder"),
        "{}",
        json::write_compact(&r10)
    );

    // 10) ls missing scope returns why_empty
    let r11 = result_ok(&res[11]);
    assert!(r11
        .get("notes")
        .and_then(Value::as_array)
        .unwrap()
        .is_empty());
    assert!(
        r11.get("why_empty")
            .and_then(Value::as_str)
            .unwrap_or("")
            .contains("missing/scope"),
        "{}",
        json::write_compact(&r11)
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn item2_amendments_link_display_check_and_block_immutable_targets() {
    let dir = scratch("item2");
    let res = mcp_calls(
        &dir,
        &[],
        &[
            (
                "relatum_new",
                r#"{"id":"rules/tracing","kind":"constraint","summary":"Tracing rules","body":"The rule on under-18 figures is unchanged.","author":"owner"}"#,
            ),
            (
                "relatum_new",
                r#"{"id":"rules/under18-change","kind":"decision","summary":"Under-18 figures now require review","body":"Changed under-18 rule.","author":"owner","amends":"rules/tracing"}"#,
            ),
            ("relatum_get", r#"{"id":"rules/tracing"}"#),
            (
                "relatum_new",
                r#"{"id":"rules/second-change","kind":"decision","summary":"Second amendment to tracing","body":"Extra detail.","author":"owner"}"#,
            ),
            (
                "relatum_edit",
                r#"{"id":"rules/second-change","author":"owner","amends":"rules/tracing"}"#,
            ),
            ("relatum_get", r#"{"id":"rules/tracing"}"#),
            ("relatum_check", r#"{"full":true}"#),
        ],
    );

    result_ok(&res[0]);
    let r1 = result_ok(&res[1]);
    assert_eq!(
        r1.get("amended").and_then(Value::as_str),
        Some("rules/tracing")
    );

    // First get shows "amended by rules/under18-change: Under-18 figures now require review" at top.
    let g1 = result_ok(&res[2]);
    let n1 = &g1.get("notes").and_then(Value::as_array).unwrap()[0];
    let body1 = n1.get("body").and_then(Value::as_str).unwrap();
    assert!(
        body1.starts_with(
            "amended by rules/under18-change: Under-18 figures now require review\n\n"
        ),
        "{body1}"
    );
    assert_eq!(
        n1.get("amended_by")
            .and_then(Value::as_array)
            .unwrap()
            .len(),
        1
    );

    // Edit adding a second amendment promotes `amended_by` to a list with both.
    result_ok(&res[3]);
    let e2 = result_ok(&res[4]);
    assert_eq!(
        e2.get("amended").and_then(Value::as_str),
        Some("rules/tracing")
    );
    let g2 = result_ok(&res[5]);
    let n2 = &g2.get("notes").and_then(Value::as_array).unwrap()[0];
    let body2 = n2.get("body").and_then(Value::as_str).unwrap();
    assert!(
        body2.starts_with(
            "amended by rules/under18-change: Under-18 figures now require review\namended by rules/second-change: Second amendment to tracing\n\n"
        ),
        "{body2}"
    );

    // Clean check on valid amendments.
    let chk = result_ok(&res[6]);
    assert_eq!(
        chk.get("ok"),
        Some(&Value::Bool(true)),
        "{}",
        json::write_compact(&chk)
    );

    // CLI `relatum get` also shows the amendment banner at the top.
    let (code, out, err) = cli(&dir, &["get", "rules/tracing"], &[]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains("amended by rules/under18-change: Under-18 figures now require review"),
        "{out}"
    );

    // Dangling amendment (target deleted) causes `relatum check` to FAIL.
    fs::remove_file(dir.join(".swarmnotes/rules/second-change.md")).unwrap();
    let (code, out, _) = cli(&dir, &["check"], &[]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("amended_by points to missing note rules/second-change"),
        "{out}"
    );

    // Immutable note cannot be amended via `relatum_new` or `relatum_edit`.
    let imm = dir.join(".swarmnotes/_shared/frozen.md");
    fs::create_dir_all(imm.parent().unwrap()).unwrap();
    fs::write(
        &imm,
        "---\nkind: constraint\nsummary: Frozen\nauthor: owner\nupdated: 2026-12-17\nimmutable: true\n---\n\nLocked.\n",
    )
    .unwrap();
    let imm_res = mcp_calls(
        &dir,
        &[],
        &[
            (
                "relatum_new",
                r#"{"id":"rules/bypass","kind":"decision","summary":"Bypass","body":"Try amending immutable.","author":"agent","amends":"_shared/frozen"}"#,
            ),
            (
                "relatum_edit",
                r#"{"id":"rules/under18-change","author":"owner","amends":"_shared/frozen"}"#,
            ),
        ],
    );
    for (i, r) in imm_res.iter().enumerate() {
        assert_eq!(r.get("isError"), Some(&Value::Bool(true)), "call {i}");
        assert!(
            result_text(r).contains("is immutable; autonomous agent edits are forbidden"),
            "call {i}: {}",
            result_text(r)
        );
    }

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn item3_ready_and_check_report_signers_verifier_and_tamper_errors() {
    let dir = scratch("item3-ready");
    let store = dir.join(".swarmnotes");
    fs::create_dir_all(store.join("_shared")).unwrap();
    let kernel_path = store.join("_shared/kernel.md");
    fs::write(
        &kernel_path,
        "---\nkind: constraint\nsummary: Kernel\nauthor: owner\nupdated: 2026-12-17\nimmutable: true\n---\n\nOriginal.\n",
    )
    .unwrap();

    // Plant a per-project allowed_signers file (should be ignored & warned once).
    fs::write(store.join("allowed_signers"), "fake ssh-ed25519 AAAA\n").unwrap();

    // Point HOME, USERPROFILE, PATH, SIGILLUM_BIN to fake locations.
    let fake_home = scratch("item3-fake-home");
    let fake_bin_dir = scratch("item3-fake-path");
    fs::write(fake_bin_dir.join("ssh-keygen"), "fake").unwrap();
    fs::write(fake_bin_dir.join("ssh-keygen.exe"), "fake").unwrap();
    let env = [
        ("HOME", fake_home.to_str().unwrap()),
        ("USERPROFILE", fake_home.to_str().unwrap()),
        ("PATH", fake_bin_dir.to_str().unwrap()),
        ("SIGILLUM_BIN", fake_bin_dir.to_str().unwrap()),
    ];

    let (code, out, err) = cli(&dir, &["ready", "--json"], &env);
    assert_eq!(code, 0, "{err}");
    let ready = json::parse(out.trim()).unwrap();

    let signers_file = ready
        .get("signers_file")
        .and_then(Value::as_str)
        .expect("signers_file must be present");
    let norm = signers_file.replace('\\', "/");
    assert!(
        norm.ends_with("/.config/sigillum/allowed_signers"),
        "{signers_file}"
    );
    assert!(
        !norm.contains(&fake_home.to_string_lossy().replace('\\', "/")),
        "signers_file must ignore HOME/USERPROFILE: {signers_file}"
    );
    let state = ready
        .get("signers_file_state")
        .and_then(Value::as_str)
        .expect("signers_file_state");
    assert!(
        state == "present" || state == "missing" || state.starts_with("unusable: "),
        "{state}"
    );

    let verifier = ready
        .get("verifier")
        .and_then(Value::as_str)
        .expect("system verifier must be found");
    assert!(
        !verifier.contains(&fake_bin_dir.to_string_lossy().into_owned()),
        "verifier must ignore PATH: {verifier}"
    );
    assert!(!verifier.starts_with(r"\\?\"), "{verifier}");

    let warnings = json::write_compact(
        ready
            .get("warnings")
            .expect("ignored project signers warning"),
    );
    assert!(warnings.contains("is no longer read"), "{warnings}");

    // Bad-path tamper on an immutable note with a `.sig` sidecar makes `check` FAIL (exit 1).
    let key_dir = scratch("item3-keys");
    let verifier_path = PathBuf::from(verifier);
    let key_path = key_dir.join("owner_ed25519");
    let keygen = Command::new(&verifier_path)
        .env_clear()
        .envs(relatum::sig_os::verifier_env())
        .args(["-t", "ed25519", "-N", "", "-f"])
        .arg(relatum::sig_os::plain_path(&key_path))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(keygen.status.success(), "{keygen:?}");
    let pub_key = fs::read_to_string(key_dir.join("owner_ed25519.pub"))
        .unwrap()
        .trim()
        .to_string();
    let scratch_signers = key_dir.join("allowed_signers");
    fs::write(&scratch_signers, format!("owner {pub_key}\n")).unwrap();

    // Sign canonical note bytes for sidecar.
    let canon = relatum::velum::stamp::canonicalise(
        &fs::read(&kernel_path).unwrap(),
        relatum::velum::stamp::Scheme::C1,
    )
    .unwrap();
    let payload_path = key_dir.join("note_c1");
    fs::write(&payload_path, &canon).unwrap();
    let sign = Command::new(&verifier_path)
        .env_clear()
        .envs(relatum::sig_os::verifier_env())
        .args(["-Y", "sign", "-f"])
        .arg(relatum::sig_os::plain_path(&key_path))
        .args(["-n", "sigillum"])
        .arg(relatum::sig_os::plain_path(&payload_path))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(sign.status.success(), "{sign:?}");
    fs::copy(
        key_dir.join("note_c1.sig"),
        store.join("_shared/kernel.md.sig"),
    )
    .unwrap();

    let policy = relatum::sig::VerifyPolicy {
        signers: Some(&scratch_signers),
        verifier: Some(&verifier_path),
    };
    let clean = relatum::lint::lint_with_policy(&store, "", &policy).unwrap();
    assert_eq!(clean.errors(), 0, "{:?}", clean.issues);
    assert!(
        clean
            .issues
            .iter()
            .any(|i| i.class == "ignored project signers"),
        "{:?}",
        clean.issues
    );

    // Tamper note directly on disk (bad path) -> check MUST fail with Error, not warn.
    fs::write(
        &kernel_path,
        "---\nkind: constraint\nsummary: Kernel\nauthor: owner\nupdated: 2026-12-17\nimmutable: true\n---\n\nAgents may push to main.\n",
    )
    .unwrap();
    let tampered = relatum::lint::lint_with_policy(&store, "", &policy).unwrap();
    assert!(
        tampered.errors() >= 1
            && tampered.issues.iter().any(|i| {
                i.severity == relatum::lint::Severity::Error && i.class == "immutable signature"
            }),
        "{:?}",
        tampered.issues
    );
    // CLI `relatum check` also exits 1 (not 0) when a sidecar cannot verify.
    let (code, out, _) = cli(&dir, &["check"], &env);
    assert_eq!(code, 1, "{out}");

    // Cross-note replay: unlock signed for note A cannot unlock note B, and edit unlock cannot supersede.
    let note_b = store.join("_shared/kernel-b.md");
    fs::write(
        &note_b,
        "---\nkind: constraint\nsummary: Kernel\nauthor: owner\nupdated: 2026-12-17\nimmutable: true\n---\n\nAgents may push to main.\n",
    )
    .unwrap();
    fs::write(
        store.join("_shared/v2.md"),
        "---\nkind: constraint\nsummary: V2\nauthor: owner\nupdated: 2026-12-17\n---\n\nNext.\n",
    )
    .unwrap();
    let before_a = relatum::store::load_text(&store, "_shared/kernel").unwrap();
    let before_a_stamp = relatum::stamp::of_text(&before_a);
    let mut after_a = relatum::meta::parse(&before_a);
    after_a.body = "Legit.".into();
    after_a.set(
        "updated",
        relatum::meta::MetaVal::Str(relatum::clock::today()),
    );
    let after_a_stamp = relatum::stamp::of_text(&relatum::meta::render(&after_a));
    let unlock_payload =
        relatum::sig::unlock_payload("edit", "_shared/kernel", &before_a_stamp, &after_a_stamp);
    let up_path = key_dir.join("unlock_a");
    fs::write(&up_path, unlock_payload.as_bytes()).unwrap();
    let sign_u = Command::new(&verifier_path)
        .env_clear()
        .envs(relatum::sig_os::verifier_env())
        .args(["-Y", "sign", "-f"])
        .arg(relatum::sig_os::plain_path(&key_path))
        .args(["-n", relatum::sig::UNLOCK_NAMESPACE])
        .arg(relatum::sig_os::plain_path(&up_path))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(sign_u.status.success(), "{sign_u:?}");
    let sig_a = key_dir.join("unlock_a.sig");

    // Replaying note A's unlock on note B (identical content!) fails because `id` differs.
    let err_b = relatum::ops::edit_note_with_policy(
        &store,
        "_shared/kernel-b",
        "owner",
        relatum::ops::NoteEdit {
            body: Some("Legit.".into()),
            ..Default::default()
        },
        Some(&relatum::sig::Unlock {
            sig: &sig_a,
            signers: None,
            namespace: relatum::sig::UNLOCK_NAMESPACE,
        }),
        &policy,
    )
    .expect_err("cross-note unlock replay must fail");
    assert!(
        err_b.message.contains("signature verification failed"),
        "{}",
        err_b.message
    );

    // Replaying `edit` unlock for `supersede` fails because `action` differs.
    let err_sup = relatum::ops::supersede_note_with_policy(
        &store,
        "_shared/kernel",
        "_shared/v2",
        Some(&relatum::sig::Unlock {
            sig: &sig_a,
            signers: None,
            namespace: relatum::sig::UNLOCK_NAMESPACE,
        }),
        &policy,
    )
    .expect_err("cross-action unlock replay must fail");
    assert!(
        err_sup.message.contains("signature verification failed"),
        "{}",
        err_sup.message
    );

    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_dir_all(fake_home);
    let _ = fs::remove_dir_all(fake_bin_dir);
    let _ = fs::remove_dir_all(key_dir);
}

#[test]
fn item4_short_h2_does_not_warn_and_sections_has_one_type() {
    let dir = scratch("item4");
    let res = mcp_calls(
        &dir,
        &[],
        &[
            (
                "relatum_new",
                r###"{"id":"guide/howto","kind":"convention","summary":"Three-section how-to","body":"## Step One\nDo A.\n\n## Step Two\nDo B.\n\n## Step Three\nDo C.","author":"lead"}"###,
            ),
            ("relatum_check", r#"{"full":true}"#),
            ("relatum_get", r#"{"id":"guide/howto#step-two"}"#),
            (
                "relatum_append",
                r#"{"id":"guide/log","heading":"First","body":"Logged."}"#,
            ),
            ("relatum_get", r#"{"id":"guide/log","last":1}"#),
        ],
    );

    result_ok(&res[0]);
    let chk = result_ok(&res[1]);
    assert_eq!(chk.get("ok"), Some(&Value::Bool(true)));
    assert!(
        chk.get("warnings")
            .and_then(Value::as_array)
            .unwrap()
            .is_empty(),
        "short H2 sections must not warn: {}",
        json::write_compact(&chk)
    );

    // Anchor get returns `available_sections` (array) and no `sections` field.
    let anchor = result_ok(&res[2]);
    let an = &anchor.get("notes").and_then(Value::as_array).unwrap()[0];
    assert!(an.get("sections").is_none());
    assert_eq!(
        json::write_compact(an.get("available_sections").unwrap()),
        r#"["step-one","step-two","step-three"]"#
    );

    // Log get returns `sections` as integer (1).
    result_ok(&res[3]);
    let log = result_ok(&res[4]);
    let ln = &log.get("notes").and_then(Value::as_array).unwrap()[0];
    assert_eq!(ln.get("sections"), Some(&Value::Number("1".to_string())));

    // plain_path strips Windows verbatim prefixes cleanly.
    #[cfg(windows)]
    {
        assert_eq!(
            relatum::sig_os::plain_path(Path::new(r"\\?\C:\foo\bar")),
            PathBuf::from(r"C:\foo\bar")
        );
        assert_eq!(
            relatum::sig_os::plain_path(Path::new(r"//?/C:/foo/bar")),
            PathBuf::from(r"C:/foo/bar")
        );
        assert_eq!(
            relatum::sig_os::plain_path(Path::new(r"\\?\unc\srv\share\f")),
            PathBuf::from(r"\\srv\share\f")
        );
    }

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn p1_frontmatter_injection_blocked_in_summary_and_author() {
    let dir = scratch("p1-inject");
    let res = mcp_calls(
        &dir,
        &[],
        &[
            // Bare CR in summary must split lines and NEVER inject `immutable: true`
            (
                "relatum_new",
                r#"{"id":"sec/cr-imm","kind":"decision","summary":"Safe summary\rimmutable: true","body":"Body.","author":"lead"}"#,
            ),
            // Bare CR multiline summary must not corrupt header
            (
                "relatum_new",
                r#"{"id":"sec/cr-lines","kind":"decision","summary":"Line1\rLine2","body":"Body.","author":"lead"}"#,
            ),
            // Newline or CR in author must be rejected on new
            (
                "relatum_new",
                r#"{"id":"sec/lf-author","kind":"decision","summary":"Ok","body":"Body.","author":"attacker\nimmutable: true"}"#,
            ),
            (
                "relatum_new",
                r#"{"id":"sec/cr-author","kind":"decision","summary":"Ok","body":"Body.","author":"attacker\rimmutable: true"}"#,
            ),
            // Newline/CR in author must be rejected on edit
            (
                "relatum_edit",
                r#"{"id":"sec/cr-imm","author":"lead\nimmutable: true","body":"Edit."}"#,
            ),
            // Bare CR in append summary must NOT inject `immutable: true` onto created log
            (
                "relatum_append",
                r#"{"id":"sec/cr-log","heading":"Start","body":"Entry 1.","summary":"Log\rimmutable: true"}"#,
            ),
            // Second append proves the log was NOT made immutable!
            (
                "relatum_append",
                r#"{"id":"sec/cr-log","heading":"Second","body":"Entry 2."}"#,
            ),
            ("relatum_check", r#"{"full":true}"#),
        ],
    );

    let r0 = result_ok(&res[0]);
    assert!(
        json::write_compact(r0.get("warnings").unwrap()).contains("summary had 2 lines"),
        "{}",
        json::write_compact(&r0)
    );
    let disk0 = relatum::meta::read_note_text(&dir.join(".swarmnotes/sec/cr-imm.md")).unwrap();
    let parsed0 = relatum::meta::parse(&disk0);
    assert!(
        !parsed0.is_immutable(),
        "bare CR injected immutable: {disk0}"
    );
    assert_eq!(parsed0.summary(), "Safe summary");

    result_ok(&res[1]);
    assert_eq!(res[2].get("isError"), Some(&Value::Bool(true)));
    assert!(result_text(&res[2]).contains("author must be one line"));
    assert_eq!(res[3].get("isError"), Some(&Value::Bool(true)));
    assert!(result_text(&res[3]).contains("author must be one line"));
    assert_eq!(res[4].get("isError"), Some(&Value::Bool(true)));
    assert!(result_text(&res[4]).contains("author must be one line"));

    result_ok(&res[5]);
    let disk_log = relatum::meta::read_note_text(&dir.join(".swarmnotes/sec/cr-log.md")).unwrap();
    assert!(
        !relatum::meta::parse(&disk_log).is_immutable(),
        "{disk_log}"
    );
    result_ok(&res[6]);

    // Store passes `relatum_check` with zero errors!
    let chk = result_ok(&res[7]);
    assert_eq!(
        chk.get("ok"),
        Some(&Value::Bool(true)),
        "{}",
        json::write_compact(&chk)
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn p1_batch_amend_supersede_dedup_trim_and_cli_batch_output() {
    let dir = scratch("p1-batch");
    let res1 = mcp_calls(
        &dir,
        &[],
        &[
            (
                "relatum_new",
                r#"{"id":"rules/base","kind":"constraint","summary":"Base rule","body":"Base body.","author":"lead"}"#,
            ),
            // [amend base, supersede base] in same batch must fail atomically without touching base!
            (
                "relatum_new",
                r#"{"notes":[{"id":"rules/a1","kind":"decision","summary":"Amend","body":"A1","author":"lead","amends":"rules/base"},{"id":"rules/s1","kind":"constraint","summary":"Supersede","body":"S1","author":"lead","supersedes":"rules/base"}]}"#,
            ),
        ],
    );

    result_ok(&res1[0]);
    assert_eq!(res1[1].get("isError"), Some(&Value::Bool(true)));
    assert!(
        result_text(&res1[1]).contains("is amended by another note in this call"),
        "{}",
        result_text(&res1[1])
    );
    assert!(!dir.join(".swarmnotes/rules/a1.md").exists());
    let base_untouched = fs::read_to_string(dir.join(".swarmnotes/rules/base.md")).unwrap();
    assert!(!base_untouched.contains("amended_by"), "{base_untouched}");

    // Double-amend with whitespace around amends + unknown top-level arg
    let res2 = mcp_calls(
        &dir,
        &[],
        &[
            (
                "relatum_new",
                r#"{"extra_flag":true,"notes":[{"id":"rules/a1","kind":"decision","summary":"Amend 1","body":"A1","author":"lead","amends":" rules/base "},{"id":"rules/a2","kind":"decision","summary":"Amend 2","body":"A2","author":"lead","amends":"rules/base"}]}"#,
            ),
            ("relatum_check", r#"{"full":true}"#),
        ],
    );

    let r2 = result_ok(&res2[0]);
    // Unknown top-level arg warning surfaced on batch new
    assert!(
        json::write_compact(r2.get("warnings").unwrap())
            .contains("ignored unknown argument: extra_flag"),
        "{}",
        json::write_compact(&r2)
    );
    // `written` must contain `relatum:rules/base` ONCE with its final on-disk stamp!
    let written = r2.get("written").and_then(Value::as_array).unwrap();
    let base_entries: Vec<&Value> = written
        .iter()
        .filter(|e| e.get("ref").and_then(Value::as_str) == Some("relatum:rules/base"))
        .collect();
    assert_eq!(base_entries.len(), 1, "{}", json::write_compact(&r2));
    let base_disk_stamp = relatum::stamp::of_text(
        &relatum::store::load_text(&dir.join(".swarmnotes"), "rules/base").unwrap(),
    );
    assert_eq!(
        base_entries[0].get("stamp").and_then(Value::as_str),
        Some(base_disk_stamp.as_str())
    );
    assert_eq!(result_ok(&res2[1]).get("ok"), Some(&Value::Bool(true)));

    // CLI `relatum new --batch` surfaces `amended` on stdout and summary warnings on stderr.
    let batch_file = dir.join("batch.json");
    let long_sum = "w".repeat(210);
    fs::write(
        &batch_file,
        format!(
            r#"[{{"id":"rules/a3","kind":"decision","summary":"{long_sum}","body":"A3","author":"lead","amends":"rules/base"}}]"#
        ),
    )
    .unwrap();
    let (code, out, err) = cli(&dir, &["new", "--batch", batch_file.to_str().unwrap()], &[]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("rules/a3 amends rules/base"), "{out}");
    assert!(
        err.contains("warning: rules/a3: summary was 210 characters"),
        "{err}"
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn p1_revert_unlock_replay_and_ancestor_junction_rejected() {
    let dir = scratch("p1-replay");
    let store = dir.join(".swarmnotes");
    fs::create_dir_all(store.join("_shared")).unwrap();
    let kernel_path = store.join("_shared/kernel.md");
    let v1_body = "Version 1 policy.";
    let v2_body = "Version 2 policy.";
    fs::write(
        &kernel_path,
        format!(
            "---\nkind: constraint\nsummary: Kernel\nauthor: owner\nupdated: {}\nimmutable: true\n---\n\n{v1_body}\n",
            relatum::clock::today()
        ),
    )
    .unwrap();

    let verifier = relatum::sig_os::system_verifier().expect("system ssh-keygen");
    let key_dir = scratch("p1-replay-keys");
    let key_path = key_dir.join("owner_ed25519");
    let kg = Command::new(&verifier)
        .env_clear()
        .envs(relatum::sig_os::verifier_env())
        .args(["-t", "ed25519", "-N", "", "-f"])
        .arg(relatum::sig_os::plain_path(&key_path))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(kg.status.success());
    let pub_key = fs::read_to_string(key_dir.join("owner_ed25519.pub"))
        .unwrap()
        .trim()
        .to_string();
    let signers = key_dir.join("allowed_signers");
    fs::write(&signers, format!("owner {pub_key}\n")).unwrap();
    let policy = relatum::sig::VerifyPolicy {
        signers: Some(&signers),
        verifier: Some(&verifier),
    };

    let sign_unlock = |name: &str, before: &str, after: &str| -> PathBuf {
        let p = key_dir.join(name);
        let payload = relatum::sig::unlock_payload("edit", "_shared/kernel", before, after);
        fs::write(&p, payload.as_bytes()).unwrap();
        let out = Command::new(&verifier)
            .env_clear()
            .envs(relatum::sig_os::verifier_env())
            .args(["-Y", "sign", "-f"])
            .arg(relatum::sig_os::plain_path(&key_path))
            .args(["-n", relatum::sig::UNLOCK_NAMESPACE])
            .arg(relatum::sig_os::plain_path(&p))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        key_dir.join(format!("{name}.sig"))
    };

    let t1 = relatum::store::load_text(&store, "_shared/kernel").unwrap();
    let s1_before = relatum::stamp::of_text(&t1);
    let mut n2 = relatum::meta::parse(&t1);
    n2.body = v2_body.to_string();
    let s1_after = relatum::stamp::of_text(&relatum::meta::render(&n2));

    // Step 1: V1 -> V2 with S1 succeeds
    let sig1 = sign_unlock("s1", &s1_before, &s1_after);
    relatum::ops::edit_note_with_policy(
        &store,
        "_shared/kernel",
        "owner",
        relatum::ops::NoteEdit {
            body: Some(v2_body.into()),
            ..Default::default()
        },
        Some(&relatum::sig::Unlock {
            sig: &sig1,
            signers: None,
            namespace: relatum::sig::UNLOCK_NAMESPACE,
        }),
        &policy,
    )
    .expect("V1->V2 must succeed");

    // Step 2: Revert V2 -> V1 with S2 succeeds
    let sig2 = sign_unlock("s2", &s1_after, &s1_before);
    relatum::ops::edit_note_with_policy(
        &store,
        "_shared/kernel",
        "owner",
        relatum::ops::NoteEdit {
            body: Some(v1_body.into()),
            ..Default::default()
        },
        Some(&relatum::sig::Unlock {
            sig: &sig2,
            signers: None,
            namespace: relatum::sig::UNLOCK_NAMESPACE,
        }),
        &policy,
    )
    .expect("V2->V1 revert must succeed");

    // Step 3: Replaying S1 (and a whitespace-padded copy of S1) MUST FAIL!
    let sig1_padded = key_dir.join("s1_padded.sig");
    let raw_s1 = fs::read_to_string(&sig1).unwrap();
    fs::write(&sig1_padded, format!("\n{raw_s1}   \r\n")).unwrap();
    for replay in [&sig1, &sig1_padded] {
        let err = relatum::ops::edit_note_with_policy(
            &store,
            "_shared/kernel",
            "owner",
            relatum::ops::NoteEdit {
                body: Some(v2_body.into()),
                ..Default::default()
            },
            Some(&relatum::sig::Unlock {
                sig: replay,
                signers: None,
                namespace: relatum::sig::UNLOCK_NAMESPACE,
            }),
            &policy,
        )
        .expect_err("replaying S1 after V1->V2->V1 revert must fail");
        assert!(
            err.message.contains("already used (replay rejected)"),
            "{}",
            err.message
        );
    }
    assert!(fs::read_to_string(&kernel_path).unwrap().contains(v1_body));

    // Ancestor symlink / Windows NTFS junction check on parent & grandparent dirs.
    let junc_base = scratch("p1-ancestor");
    let real_target = junc_base.join("real_cfg");
    fs::create_dir_all(real_target.join("sigillum")).unwrap();
    fs::write(
        real_target.join("sigillum/allowed_signers"),
        format!("owner {pub_key}\n"),
    )
    .unwrap();
    let link_cfg = junc_base.join(".config");
    #[cfg(windows)]
    let linked = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link_cfg)
        .arg(&real_target)
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|o| o.status.success());
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&real_target, &link_cfg).is_ok();
    #[cfg(not(any(windows, unix)))]
    let linked = false;

    if linked {
        let grandparent_signers = link_cfg.join("sigillum/allowed_signers");
        assert!(
            relatum::sig_os::symlink_ancestor_reason_until(&grandparent_signers, Some(&junc_base))
                .is_some(),
            "grandparent symlink/junction must be detected"
        );
        let state = relatum::sig_os::signers_file_state(Some(&grandparent_signers));
        assert!(
            state.starts_with("unusable: "),
            "grandparent symlink/junction must be unusable: {state}"
        );
        let junc_policy = relatum::sig::VerifyPolicy {
            signers: Some(&grandparent_signers),
            verifier: Some(&verifier),
        };
        let err = relatum::ops::edit_note_with_policy(
            &store,
            "_shared/kernel",
            "owner",
            relatum::ops::NoteEdit {
                body: Some(v2_body.into()),
                ..Default::default()
            },
            Some(&relatum::sig::Unlock {
                sig: &sig1,
                signers: None,
                namespace: relatum::sig::UNLOCK_NAMESPACE,
            }),
            &junc_policy,
        )
        .expect_err("grandparent junction signers must fail closed");
        assert!(
            err.message.contains("symlink or junction"),
            "{}",
            err.message
        );
        // Clean up junction cleanly before remove_dir_all
        let _ = fs::remove_dir(&link_cfg);
    }

    let _ = fs::remove_dir_all(junc_base);
    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_dir_all(key_dir);
}

#[test]
fn p2_sig_trailing_garbage_and_concurrent_ledger_hold() {
    let dir = scratch("p2-sig-armor");
    let store = dir.join(".swarmnotes");
    fs::create_dir_all(store.join("_shared")).unwrap();
    let kernel_path = store.join("_shared/kernel.md");
    let v1_body = "Version 1 policy.";
    let v2_body = "Version 2 policy.";
    fs::write(
        &kernel_path,
        format!(
            "---\nkind: constraint\nsummary: Kernel\nauthor: owner\nupdated: {}\nimmutable: true\n---\n\n{v1_body}\n",
            relatum::clock::today()
        ),
    )
    .unwrap();

    let verifier = relatum::sig_os::system_verifier().expect("system ssh-keygen");
    let key_dir = scratch("p2-sig-keys");
    let key_path = key_dir.join("owner_ed25519");
    let kg = Command::new(&verifier)
        .env_clear()
        .envs(relatum::sig_os::verifier_env())
        .args(["-t", "ed25519", "-N", "", "-f"])
        .arg(relatum::sig_os::plain_path(&key_path))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(kg.status.success());
    let pub_key = fs::read_to_string(key_dir.join("owner_ed25519.pub"))
        .unwrap()
        .trim()
        .to_string();
    let signers = key_dir.join("allowed_signers");
    fs::write(&signers, format!("owner {pub_key}\n")).unwrap();
    let policy = relatum::sig::VerifyPolicy {
        signers: Some(&signers),
        verifier: Some(&verifier),
    };

    let sign_unlock = |name: &str, before: &str, after: &str| -> PathBuf {
        let p = key_dir.join(name);
        let payload = relatum::sig::unlock_payload("edit", "_shared/kernel", before, after);
        fs::write(&p, payload.as_bytes()).unwrap();
        let out = Command::new(&verifier)
            .env_clear()
            .envs(relatum::sig_os::verifier_env())
            .args(["-Y", "sign", "-f"])
            .arg(relatum::sig_os::plain_path(&key_path))
            .args(["-n", relatum::sig::UNLOCK_NAMESPACE])
            .arg(relatum::sig_os::plain_path(&p))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        key_dir.join(format!("{name}.sig"))
    };

    let t1 = relatum::store::load_text(&store, "_shared/kernel").unwrap();
    let s1_before = relatum::stamp::of_text(&t1);
    let mut n2 = relatum::meta::parse(&t1);
    n2.body = v2_body.to_string();
    let s1_after = relatum::stamp::of_text(&relatum::meta::render(&n2));

    let sig1 = sign_unlock("s1", &s1_before, &s1_after);
    relatum::ops::edit_note_with_policy(
        &store,
        "_shared/kernel",
        "owner",
        relatum::ops::NoteEdit {
            body: Some(v2_body.into()),
            ..Default::default()
        },
        Some(&relatum::sig::Unlock {
            sig: &sig1,
            signers: None,
            namespace: relatum::sig::UNLOCK_NAMESPACE,
        }),
        &policy,
    )
    .expect("V1->V2 succeeds");

    let sig2 = sign_unlock("s2", &s1_after, &s1_before);
    relatum::ops::edit_note_with_policy(
        &store,
        "_shared/kernel",
        "owner",
        relatum::ops::NoteEdit {
            body: Some(v1_body.into()),
            ..Default::default()
        },
        Some(&relatum::sig::Unlock {
            sig: &sig2,
            signers: None,
            namespace: relatum::sig::UNLOCK_NAMESPACE,
        }),
        &policy,
    )
    .expect("V2->V1 revert succeeds");

    let raw_s1 = fs::read_to_string(&sig1).unwrap();
    let raw_s2 = fs::read_to_string(&sig2).unwrap();
    let attacks: &[(&str, Vec<u8>)] = &[
        (
            "trailing_comment",
            format!("{raw_s1}# replay bypass\n").into_bytes(),
        ),
        ("trailing_nul", {
            let mut b = raw_s1.as_bytes().to_vec();
            b.push(0);
            b
        }),
        ("trailing_nbsp", format!("{raw_s1}\u{00a0}\n").into_bytes()),
        (
            "leading_garbage",
            format!("# prefix\n{raw_s1}").into_bytes(),
        ),
        ("double_armor", format!("{raw_s1}\n{raw_s2}").into_bytes()),
    ];
    for (label, bytes) in attacks {
        let p = key_dir.join(format!("attack_{label}.sig"));
        fs::write(&p, bytes).unwrap();
        let err = relatum::ops::edit_note_with_policy(
            &store,
            "_shared/kernel",
            "owner",
            relatum::ops::NoteEdit {
                body: Some(v2_body.into()),
                ..Default::default()
            },
            Some(&relatum::sig::Unlock {
                sig: &p,
                signers: None,
                namespace: relatum::sig::UNLOCK_NAMESPACE,
            }),
            &policy,
        )
        .expect_err(&format!("attack {label} must fail closed"));
        assert!(
            err.message.contains("signature verification failed"),
            "{label}: {}",
            err.message
        );
    }
    assert!(fs::read_to_string(&kernel_path).unwrap().contains(v1_body));

    // Concurrent ledger writes must not lose any consumed digest.
    let ledger_store = scratch("p2-ledger-race");
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let root = ledger_store.clone();
            std::thread::spawn(move || {
                let v = relatum::sig::VerifiedSig {
                    principal: "owner".into(),
                    backend: "ssh-keygen",
                    sig_fingerprint: format!("sha256:digest-{i:02}"),
                };
                relatum::sig::record_consumed_unlock(&root, Some(&v)).unwrap();
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let ledger = fs::read_to_string(ledger_store.join(relatum::sig::UNLOCK_LEDGER_FILE)).unwrap();
    for i in 0..8 {
        assert!(
            ledger.contains(&format!("sha256:digest-{i:02}")),
            "missing digest {i}: {ledger}"
        );
    }

    let _ = fs::remove_dir_all(ledger_store);
    let _ = fs::remove_dir_all(dir);
    let _ = fs::remove_dir_all(key_dir);
}

#[test]
fn p2_ancestor_walker_checks_reparse_before_stop_without_os_privileges() {
    #[cfg(windows)]
    let home = PathBuf::from(r"C:\Users\alice");
    #[cfg(not(windows))]
    let home = PathBuf::from("/home/alice");

    let cfg = home.join(".config");
    let sig_dir = cfg.join("sigillum");
    let signers = sig_dir.join("allowed_signers");

    // 1. Clean ancestors: visits `.config/sigillum` and `.config`, stops at `home` (never checks `home`).
    let mut visited = Vec::new();
    let clean = relatum::sig_os::check_ancestors_with(&signers, Some(&home), |dir| {
        visited.push(dir.to_path_buf());
        false
    });
    assert_eq!(clean, None);
    assert_eq!(visited, vec![sig_dir.clone(), cfg.clone()]);

    // 2. Parent `.config/sigillum` flagged unsafe -> rejected.
    let parent_bad =
        relatum::sig_os::check_ancestors_with(&signers, Some(&home), |dir| dir == sig_dir);
    assert!(parent_bad.is_some());

    // 3. Grandparent `.config` flagged unsafe (simulating junction targeting `home`!) -> rejected
    //    purely lexically without canonicalizing `dir` into `home`.
    let grand_bad = relatum::sig_os::check_ancestors_with(&signers, Some(&home), |dir| dir == cfg);
    assert!(grand_bad.is_some());
}

#[test]
fn p2_bracket_wrapped_summary_and_author_rejected() {
    let dir = scratch("p2-brackets");
    let res = mcp_calls(
        &dir,
        &[],
        &[
            (
                "relatum_new",
                r#"{"id":"b/bad-sum","kind":"decision","summary":"[looks like list]","body":"Body.","author":"lead"}"#,
            ),
            (
                "relatum_new",
                r#"{"id":"b/bad-auth","kind":"decision","summary":"Good summary","body":"Body.","author":"[list-author]"}"#,
            ),
            (
                "relatum_new",
                r#"{"id":"b/good","kind":"decision","summary":"Fix [foo] bracket inside text","body":"Body.","author":"lead"}"#,
            ),
            (
                "relatum_edit",
                r#"{"id":"b/good","author":"lead","summary":"[bad edit]"}"#,
            ),
            (
                "relatum_edit",
                r#"{"id":"b/good","author":"[bad author]","body":"Edit."}"#,
            ),
            (
                "relatum_append",
                r#"{"id":"b/bad-log","heading":"Start","body":"Entry.","summary":"[bad log]"}"#,
            ),
            ("relatum_check", r#"{"full":true}"#),
        ],
    );

    for (i, label) in [
        (0, "new summary"),
        (1, "new author"),
        (3, "edit summary"),
        (4, "edit author"),
        (5, "append summary"),
    ] {
        assert_eq!(res[i].get("isError"), Some(&Value::Bool(true)), "{label}");
        assert!(
            result_text(&res[i]).contains("cannot be wrapped in [...]"),
            "{label}: {}",
            result_text(&res[i])
        );
    }
    result_ok(&res[2]);
    let chk = result_ok(&res[6]);
    assert_eq!(
        chk.get("ok"),
        Some(&Value::Bool(true)),
        "{}",
        json::write_compact(&chk)
    );
    let _ = fs::remove_dir_all(dir);
}
