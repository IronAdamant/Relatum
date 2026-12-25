//! `relatum ready --json`: one line reporting unambiguous 5-state store health
//! (`UNINDEXED | INDEXING | READY_EMPTY | READY | ERROR`) via `velum::health`
//! alongside Relatum's signer/verifier diagnostics.

use crate::compact_out::from_velum_json;
use crate::grammar::{DIR_NAME, LOG_KIND};
use crate::json::{self, Value};
use crate::mcp_groups::Groups;
use crate::meta;
use crate::prog;
use crate::root_resolve::{self, LocateOutcome, StoreContext};
use crate::sig_os;
use crate::store;
use crate::velum::health::{HealthState, ReadyEnvelope};
use std::path::Path;

/// Kinds a brief treats as rules every agent follows.
const RULE_KINDS: &[&str] = &["constraint", "convention", "decision"];

/// Report store readiness for the default process environment / working directory.
pub fn report() -> Value {
    report_with(&StoreContext::default())
}

/// Report store readiness using an explicit per-call `StoreContext` (`--project-root`,
/// `--allow-home-root`, `--store`). Never creates files on disk (`#153`) and never
/// reports false-green `PASS` for empty or missing stores.
pub fn report_with(ctx: &StoreContext) -> Value {
    let surface = Groups::from_env()
        .map(|groups| groups.surface().clone())
        .unwrap_or_default();
    let named = |suffix: &str| surface.is_on(suffix).then(|| prog::shown(suffix));

    let (root, project_root) = match root_resolve::locate_detailed(ctx) {
        Ok(LocateOutcome::Found {
            store,
            project_root,
        }) => (store, project_root),
        Ok(LocateOutcome::Missing {
            search_dir,
            project_root,
        }) => {
            let here = search_dir.display().to_string();
            return answer(
                HealthState::Unindexed,
                "unindexed",
                &format!(
                    "no {DIR_NAME} store yet; the first {} creates it (looked in {here} and above)",
                    prog::shown("new")
                ),
                named("init").or_else(|| named("new")),
                project_root.as_deref(),
                Vec::new(),
            );
        }
        Ok(LocateOutcome::MissingConfiguredStore { label, .. }) => {
            return answer(
                HealthState::Unindexed,
                "unindexed",
                &format!(
                    "{label} is not a directory; the first {} creates it",
                    prog::shown("new")
                ),
                named("init").or_else(|| named("new")),
                None,
                Vec::new(),
            );
        }
        Err(err) => {
            return answer(
                HealthState::Error,
                "error",
                &err.message,
                Some("pass --project-root <repo> (or --allow-home-root)".to_string()),
                None,
                Vec::new(),
            );
        }
    };

    let warnings = project_signers_warnings(&root);
    let found = match store::walk_notes(&root, "", false) {
        Ok(found) => found,
        Err(err) => {
            return answer(
                HealthState::Error,
                "damaged",
                &format!("the store cannot be read: {}", err.message),
                None,
                project_root.as_deref(),
                warnings,
            );
        }
    };

    let paths: Vec<&Path> = found.iter().map(|entry| entry.path.as_path()).collect();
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
        None if notes == 0 => answer(
            HealthState::ReadyEmpty,
            "ready_empty",
            &counts,
            None,
            project_root.as_deref(),
            warnings,
        ),
        None => answer(
            HealthState::Ready,
            "ready",
            &counts,
            None,
            project_root.as_deref(),
            warnings,
        ),
        Some(first) => answer(
            HealthState::Error,
            "damaged",
            &format!("{damaged} of {notes} notes do not load; first {first}"),
            named("check"),
            project_root.as_deref(),
            warnings,
        ),
    }
}

fn project_signers_warnings(root: &Path) -> Vec<String> {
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
    health: HealthState,
    state: &str,
    summary: &str,
    fix: Option<String>,
    project_root: Option<&Path>,
    warnings: Vec<String>,
) -> Value {
    let safe_summary = crate::mcp_redact::redact_secrets(summary);
    let mut envelope = ReadyEnvelope::new(
        prog::NAME,
        prog::VERSION,
        health,
        meta::clip(&safe_summary, 150),
    )
    .with_state(state);
    if let Some(fix_cmd) = fix {
        envelope = envelope.with_fix(fix_cmd);
    }

    let Value::Object(mut pairs) = from_velum_json(envelope.to_json()) else {
        unreachable!("ReadyEnvelope::to_json always returns an Object");
    };

    let signers = sig_os::user_signers_file();
    let signers_state = sig_os::signers_file_state(signers.as_deref());
    let verifier = sig_os::system_verifier();
    pairs.push((
        "signers_file".to_string(),
        signers
            .map(|p| json::s(&p.display().to_string()))
            .unwrap_or(Value::Null),
    ));
    pairs.push(("signers_file_state".to_string(), json::s(&signers_state)));
    pairs.push((
        "verifier".to_string(),
        verifier
            .map(|p| json::s(&p.display().to_string()))
            .unwrap_or(Value::Null),
    ));
    if let Some(root) = project_root {
        pairs.push((
            "project_root".to_string(),
            json::s(&root.display().to_string()),
        ));
    }
    if !warnings.is_empty() {
        pairs.push((
            "warnings".to_string(),
            json::arr(warnings.iter().map(|w| json::s(w)).collect()),
        ));
    }
    Value::Object(pairs)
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
