//! `relatum ready --json`: one line saying whether the store can be used,
//! for a host (Mem-Harness) to report without knowing Relatum's insides.

use crate::grammar::{DIR_NAME, LOG_KIND};
use crate::json::{self, Value};
use crate::mcp_groups::Groups;
use crate::meta;
use crate::prog;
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
            )
        }
    };
    let found = match store::walk_notes(&root, "", false) {
        Ok(found) => found,
        Err(err) => {
            return answer(
                false,
                "damaged",
                &format!("the store cannot be read: {}", err.message),
                None,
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
        None => answer(true, "ready", &counts, None),
        // The notes that load are still served (and the rules among them),
        // so the store is usable; the summary names the first cause.
        Some(first) => answer(
            true,
            "damaged",
            &format!("{damaged} of {notes} notes do not load; first {first}"),
            named("check"),
        ),
    }
}

fn answer(ready: bool, state: &str, summary: &str, fix: Option<String>) -> Value {
    json::obj(vec![
        ("tool", json::s(prog::NAME)),
        ("version", json::s(prog::VERSION)),
        ("ready", json::bool_val(ready)),
        ("state", json::s(state)),
        ("summary", json::s(&meta::clip(summary, 150))),
        ("fix", fix.map(|fix| json::s(&fix)).unwrap_or(Value::Null)),
    ])
}
