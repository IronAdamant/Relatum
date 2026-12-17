//! `relatum ready --json`: one line saying whether the store can be used,
//! for a host (Mem-Harness) to report without knowing Relatum's insides.

use crate::grammar::{DIR_NAME, LOG_KIND};
use crate::json::{self, Value};
use crate::mcp_groups::Groups;
use crate::meta;
use crate::prog;
use crate::sig_os;
use crate::store;

/// Kinds a brief treats as rules every agent follows.
const RULE_KINDS: &[&str] = &["constraint", "convention", "decision"];

pub fn report() -> Value {
    // The tools the MCP server would expose in this environment, so `fix`
    // never names one that is off.
    let surface = Groups::from_env()
        .map(|groups| groups.surface().clone())
        .unwrap_or_default();
    let named = |suffix: &str| surface.is_on(suffix).then(|| prog::shown(suffix));
    let here = std::env::current_dir()
        .map(|dir| store::canonical_dir(dir).display().to_string())
        .unwrap_or_else(|_| ".".to_string());
    let root = match store::locate() {
        Ok(Some(root)) => root,
        // Ready means a call works now with no set-up step: the first
        // relatum_new creates the store by itself.
        Ok(None) => {
            return answer(
                true,
                "missing",
                &format!(
                    "no {DIR_NAME} store yet; the first {} creates it (looked in {here} and above)",
                    prog::shown("new")
                ),
                None,
                Vec::new(),
            )
        }
        Err(err) => {
            return answer(
                true,
                "missing",
                &format!(
                    "{}; the first {} creates it",
                    err.message,
                    prog::shown("new")
                ),
                None,
                Vec::new(),
            )
        }
    };
    let warnings = project_signers_warnings(&root);
    let found = match store::walk_notes(&root, "", false) {
        Ok(found) => found,
        Err(err) => {
            return answer(
                false,
                "damaged",
                &format!("the store cannot be read: {}", err.message),
                None,
                warnings,
            )
        }
    };
    let paths: Vec<&std::path::Path> = found.iter().map(|entry| entry.path.as_path()).collect();
    let (mut rules, mut logs, mut damaged) = (0, 0, 0);
    let mut first = None;
    for (entry, text) in found.iter().zip(meta::read_note_texts(&paths)) {
        let cause = match &text {
            Ok(text) => meta::load_problem(text),
            Err(err) => Some(err.to_string()),
        };
        if let Some(cause) = cause {
            damaged += 1;
            first.get_or_insert_with(|| format!("{}: {cause}", entry.id));
            continue;
        }
        let note = meta::parse(text.as_deref().unwrap_or(""));
        let live = note.get_str("status").unwrap_or("active") == "active";
        match note.get_str("kind") {
            Some(kind) if live && RULE_KINDS.contains(&kind) => rules += 1,
            Some(LOG_KIND) if live => logs += 1,
            _ => {}
        }
    }
    let notes = found.len();
    let counts = format!("{notes} notes ({rules} rules, {logs} logs)");
    match first {
        None => answer(true, "ready", &counts, None, warnings),
        // The notes that load are still served (and the rules among them),
        // so the store is usable; the summary names the first cause.
        Some(first) => answer(
            true,
            "damaged",
            &format!("{damaged} of {notes} notes do not load; first {first}"),
            named("check"),
            warnings,
        ),
    }
}

fn project_signers_warnings(root: &std::path::Path) -> Vec<String> {
    let target = sig_os::user_signers_file()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "<home>/.config/sigillum/allowed_signers".to_string());
    sig_os::ignored_project_signers(root)
        .into_iter()
        .map(|ignored| {
            format!(
                "{} is no longer read; your signers file lives at {target}",
                ignored.display()
            )
        })
        .collect()
}

fn answer(
    ready: bool,
    state: &str,
    summary: &str,
    fix: Option<String>,
    warnings: Vec<String>,
) -> Value {
    let signers = sig_os::user_signers_file();
    let signers_state = sig_os::signers_file_state(signers.as_deref());
    let verifier = sig_os::system_verifier();
    let mut pairs = vec![
        ("tool", json::s(prog::NAME)),
        ("version", json::s(prog::VERSION)),
        ("ready", json::bool_val(ready)),
        ("state", json::s(state)),
        ("summary", json::s(&meta::clip(summary, 150))),
        ("fix", fix.map(|fix| json::s(&fix)).unwrap_or(Value::Null)),
        (
            "signers_file",
            signers
                .map(|p| json::s(&p.display().to_string()))
                .unwrap_or(Value::Null),
        ),
        ("signers_file_state", json::s(&signers_state)),
        (
            "verifier",
            verifier
                .map(|p| json::s(&p.display().to_string()))
                .unwrap_or(Value::Null),
        ),
    ];
    if !warnings.is_empty() {
        pairs.push((
            "warnings",
            json::arr(warnings.iter().map(|w| json::s(w)).collect()),
        ));
    }
    json::obj(pairs)
}

/// Format a `ready` JSON report as plain CLI text.
pub fn format_text(report: &Value) -> String {
    let mut out = String::new();
    let text = |k: &str| report.get(k).and_then(Value::as_str).unwrap_or("");
    out.push_str(&format!("{}\n", text("summary")));
    if !text("fix").is_empty() {
        out.push_str(&format!("fix: {}\n", text("fix")));
    }
    if let Some(Value::Array(ws)) = report.get("warnings") {
        for line in ws.iter().filter_map(Value::as_str) {
            out.push_str(&format!("warning: {line}\n"));
        }
    }
    out
}
