//! The `relatum` / `swarmnotes` command line.

use crate::cli_help::{help_text, usage_only};
use crate::cli_parse::{self, Command, Parsed};
use crate::error::NoteError;
use crate::ops::{self, TagsIn};
use crate::prog;
use crate::store;
use std::path::Path;

pub fn run(
    args: &[String],
    prog_name: &str,
    stdin: &str,
    stdin_is_tty: bool,
) -> (i32, String, String) {
    prog::set_current(prog_name);
    let mut out = String::new();
    let mut err = String::new();
    let code = match cli_parse::parse(args) {
        Parsed::Help(cmd) => {
            out.push_str(&help_text(prog_name, cmd.as_deref()));
            0
        }
        Parsed::Fail { child, message } => {
            err.push_str(&usage_only(prog_name, child.as_deref()));
            let who = match &child {
                Some(cmd) => format!("{prog_name} {cmd}"),
                None => prog_name.to_string(),
            };
            err.push_str(&format!("{who}: error: {message}\n"));
            2
        }
        Parsed::Run(cmd) => match dispatch(cmd, stdin, stdin_is_tty, &mut out, &mut err, prog_name)
        {
            Ok(code) => code,
            Err(error) => {
                err.push_str(&format!("{prog_name}: {error}\n"));
                1
            }
        },
    };
    (code, out, err)
}

fn dispatch(
    cmd: Command,
    stdin: &str,
    stdin_is_tty: bool,
    out: &mut String,
    err: &mut String,
    prog_name: &str,
) -> Result<i32, NoteError> {
    match cmd {
        Command::Init { path } => {
            let root = Path::new(if path.is_empty() { "." } else { path.as_str() })
                .join(crate::grammar::DIR_NAME);
            store::ensure_store(&root)?;
            out.push_str(&store::init_display(&path));
            out.push('\n');
            Ok(0)
        }
        Command::New {
            batch: Some(file), ..
        } => {
            let text = if file == "-" {
                stdin.to_string()
            } else {
                std::fs::read_to_string(&file)
                    .map_err(|error| NoteError::new(format!("--batch {file}: {error}")))?
            };
            let value = crate::json::parse(&text)
                .map_err(|error| NoteError::new(format!("--batch: not JSON ({error})")))?;
            let crate::json::Value::Array(items) = value else {
                return Err(NoteError::new("--batch: expected a JSON array of notes"));
            };
            let notes = crate::batch::notes_from_json(&items)
                .map_err(|error| NoteError::new(format!("--batch: {}", error.text)))?;
            let root = root_for_write(err, prog_name)?;
            let added = ops::add_notes(&root, notes, true)
                .map_err(|error| NoteError::new(format!("{error} (nothing was written)")))?;
            for item in added {
                for warn in &item.warnings {
                    err.push_str(&format!("{prog_name}: warning: {}: {warn}\n", item.id));
                }
                out.push_str(&item.id);
                out.push('\n');
                if let Some(old) = item.superseded {
                    out.push_str(&format!("{old} -> {}\n", item.id));
                }
                if let Some(target) = item.amended {
                    out.push_str(&format!("{} amends {target}\n", item.id));
                }
            }
            Ok(0)
        }
        Command::New {
            id,
            kind,
            summary,
            author,
            tags,
            body,
            supersedes,
            amends,
            batch: None,
        } => {
            let body = match body {
                Some(body) => body,
                None if stdin_is_tty => String::new(),
                None => stdin.to_string(),
            };
            let root = root_for_write(err, prog_name)?;
            let item = ops::NewNote {
                id,
                kind,
                summary,
                body,
                author,
                tags: tags.map(TagsIn::Csv),
                supersedes: supersedes.filter(|old| !old.is_empty()),
                amends: amends.filter(|old| !old.is_empty()),
            };
            for added in ops::add_notes(&root, vec![item], false)? {
                for warn in &added.warnings {
                    err.push_str(&format!("{prog_name}: warning: {warn}\n"));
                }
                out.push_str(&format!("{}\n", added.id));
                if let Some(old) = added.superseded {
                    out.push_str(&format!("{old} -> {}\n", added.id));
                }
                if let Some(target) = added.amended {
                    out.push_str(&format!("{} amends {target}\n", added.id));
                }
            }
            Ok(0)
        }
        Command::Ls {
            scope,
            kind,
            tag,
            all,
            limit,
            since,
            details,
            bodies,
        } => {
            let since = since.as_deref().map(ops::parse_since).transpose()?;
            let root = store::find_root()?;
            let query = ops::LsQuery {
                scope,
                kind,
                tag,
                include_superseded: all,
                since,
                limit,
                details,
                bodies,
                lenient_scope: false,
            };
            let listing = ops::list_notes_with(&root, &query)?;
            if bodies {
                out.push_str(&ops::format_ls_bodies(&listing.rows));
            } else {
                out.push_str(&ops::format_ls(&listing.rows));
            }
            out.push_str(&ops::format_more(listing.more));
            Ok(0)
        }
        Command::Get {
            ids,
            last,
            expect,
            stamp,
        } => {
            let root = store::find_root()?;
            let mut failed = false;
            let mut printed = 0usize;
            for requested in &ids {
                let (id_and_anchor, pinned) = crate::stamp::split_pinned(requested);
                let (raw_id, anchor) = crate::section::split_anchor(id_and_anchor);
                let cleaned = crate::grammar::cleaned_id(raw_id);
                let id = cleaned.as_deref().unwrap_or(raw_id);
                let pinned = match pinned.map(crate::stamp::parse_expect).transpose() {
                    Ok(pinned) => pinned.map(|pinned| pinned.to_string()),
                    Err(error) => {
                        err.push_str(&format!("{prog_name}: {id_and_anchor}@...: {error}\n"));
                        failed = true;
                        continue;
                    }
                };
                let expected = pinned.or_else(|| expect.clone());
                match ops::resolve(&root, id) {
                    Ok(mut resolved) => {
                        if let Some(clean) = &cleaned {
                            err.push_str(&format!(
                                "{prog_name}: warning: cleaned id \"{raw_id}\" to \"{clean}\"\n"
                            ));
                        }
                        let line = stamp_line(&resolved.stamp(), expected.as_deref(), stamp);
                        if let Some(slug) = anchor {
                            let extracted = crate::section::extract(
                                &resolved.note.body,
                                &resolved.final_id,
                                slug,
                            )
                            .map(|(sec, _)| (sec.slug, sec.slice.to_string()));
                            match extracted {
                                Ok((matched_slug, slice)) => {
                                    resolved.note.body = slice;
                                    resolved.final_id =
                                        format!("{}#{matched_slug}", resolved.final_id);
                                }
                                Err(error) => {
                                    err.push_str(&format!("{prog_name}: {error}\n"));
                                    failed = true;
                                    continue;
                                }
                            }
                        } else {
                            let is_log =
                                resolved.note.get_str("kind") == Some(crate::grammar::LOG_KIND);
                            if let (Some(n), true) = (last, is_log) {
                                let (tail, total) =
                                    crate::log::last_sections(&resolved.note.body, n);
                                resolved.note.body = format!(
                                    "(last {} of {total} sections)\n{tail}\n",
                                    n.min(total)
                                );
                            }
                        }
                        if printed > 0 {
                            out.push('\n');
                        }
                        printed += 1;
                        out.push_str(&ops::format_get(&resolved, line.as_deref()));
                    }
                    Err(error) => {
                        let mut msg = error.message;
                        if msg == format!("no such note: {id}") {
                            if let Some(hint) = ops::missing_note_hint(&root, id) {
                                msg = format!("{msg} ({hint})");
                            }
                        }
                        err.push_str(&format!("{prog_name}: {msg}\n"));
                        failed = true;
                    }
                }
            }
            Ok(if failed { 1 } else { 0 })
        }
        Command::Supersede {
            old,
            new,
            sig,
            signers,
            namespace,
        } => {
            let root = root_for_write(err, prog_name)?;
            let unlock = parse_unlock(sig, signers, namespace)?;
            let unlock_ref = unlock.as_ref().map(OwnedUnlock::as_ref);
            let (old, new, _) =
                ops::supersede_note_with_unlock(&root, &old, &new, unlock_ref.as_ref())?;
            out.push_str(&format!("{old} -> {new}\n"));
            Ok(0)
        }
        Command::Check { summary, json } if summary || json => {
            let root = store::find_root()?;
            let lint = crate::lint::lint(&root, "")?;
            let value = crate::lint::summary(&lint, &|suffix: &str| Some(prog::shown(suffix)));
            if json {
                out.push_str(&crate::json::write_compact(&value));
                out.push('\n');
            } else {
                out.push_str(&crate::lint::summary_text(&value));
            }
            Ok(if lint.errors() == 0 { 0 } else { 1 })
        }
        Command::Check { .. } => {
            let root = store::find_root()?;
            let (errors, warnings) = ops::check(&root)?;
            for warning in &warnings {
                out.push_str(&format!("warning: {warning}\n"));
            }
            for error in &errors {
                out.push_str(&format!("error: {error}\n"));
            }
            if errors.is_empty() && warnings.is_empty() {
                out.push_str("ok\n");
            }
            Ok(if errors.is_empty() { 0 } else { 1 })
        }
        Command::Append {
            id,
            heading,
            body,
            sig,
            signers,
            namespace,
        } => {
            let body = match body {
                Some(body) => body,
                None if stdin_is_tty => String::new(),
                None => stdin.to_string(),
            };
            let root = root_for_write(err, prog_name)?;
            let unlock = parse_unlock(sig, signers, namespace)?;
            let unlock_ref = unlock.as_ref().map(OwnedUnlock::as_ref);
            let done =
                crate::log::append_with_unlock(&root, &id, &heading, &body, unlock_ref.as_ref())?;
            out.push_str(&format!(
                "{id}: ## {} ({} sections)\n",
                done.heading, done.sections
            ));
            Ok(0)
        }
        Command::Edit {
            id,
            author,
            summary,
            body,
            tags,
            amends,
            sig,
            signers,
            namespace,
        } => {
            let body = match body {
                Some(val) if val == "-" => Some(stdin.to_string()),
                Some(val) => Some(val),
                None if summary.is_none()
                    && tags.is_none()
                    && amends.is_none()
                    && !stdin_is_tty
                    && !stdin.trim().is_empty() =>
                {
                    Some(stdin.to_string())
                }
                None => None,
            };
            let tags = tags.map(|csv| {
                if csv.trim().is_empty() {
                    Vec::new()
                } else {
                    csv.split(',')
                        .map(str::trim)
                        .filter(|part| !part.is_empty())
                        .map(str::to_string)
                        .collect()
                }
            });
            let unlock = parse_unlock(sig, signers, namespace)?;
            let unlock_ref = unlock.as_ref().map(OwnedUnlock::as_ref);
            let root = store::find_root()?;
            let change = ops::NoteEdit {
                summary,
                body,
                tags,
                amends,
            };
            let (updated, _) =
                ops::edit_note_with_unlock(&root, &id, &author, change, unlock_ref.as_ref())?;
            out.push_str(&format!("{id} (updated {updated})\n"));
            Ok(0)
        }
        Command::Search {
            query,
            scope,
            kind,
            tag,
            all,
            limit,
            json,
        } => {
            let root = store::find_root()?;
            let sq = crate::search::SearchQuery {
                query: query.clone(),
                scope,
                kind,
                tag,
                include_superseded: all,
                limit,
            };
            let result = crate::search::search_notes(&root, &sq)?;
            if json {
                let value = crate::search::format_json(&query, &result);
                out.push_str(&crate::json::write_compact(&value));
                out.push('\n');
            } else {
                out.push_str(&crate::search::format_text(&result));
            }
            Ok(0)
        }
        Command::Ready { json } => {
            let report = crate::ready::report();
            if json {
                out.push_str(&crate::json::write_compact(&report));
                out.push('\n');
            } else {
                let text = |key: &str| {
                    report
                        .get(key)
                        .and_then(crate::json::Value::as_str)
                        .unwrap_or("")
                        .to_string()
                };
                out.push_str(&format!("{}\n", text("summary")));
                let fix = text("fix");
                if !fix.is_empty() {
                    out.push_str(&format!("fix: {fix}\n"));
                }
                if let Some(crate::json::Value::Array(warnings)) = report.get("warnings") {
                    for warn in warnings {
                        if let Some(line) = warn.as_str() {
                            out.push_str(&format!("warning: {line}\n"));
                        }
                    }
                }
            }
            Ok(0)
        }
        Command::Mcp => Ok(crate::mcp::serve()),
    }
}

/// The stamp line `get` prints under the heading: with an expected stamp,
/// whether the note changed since; with `--stamp`, the stamp; else none.
fn stamp_line(current: &str, expected: Option<&str>, show: bool) -> Option<String> {
    match expected {
        Some(expected) if expected != current => Some(format!(
            "(changed since brief: stamp {current}, expected {expected})"
        )),
        Some(_) => Some(format!("(stamp: {current}, unchanged since brief)")),
        None if show => Some(format!("(stamp: {current})")),
        None => None,
    }
}

/// The store for `new`. With none, it is created where `init` would create
/// it, the same as the first `relatum_new`, and stderr says so once (stdout
/// stays the ids written).
fn root_for_write(err: &mut String, prog_name: &str) -> Result<std::path::PathBuf, NoteError> {
    let (root, created) = store::root_for_write()?;
    if let Some(shown) = created {
        err.push_str(&format!(
            "{prog_name}: created store {}\n",
            store::created_text(&shown)
        ));
    }
    Ok(root)
}

struct OwnedUnlock {
    sig: std::path::PathBuf,
    signers: Option<std::path::PathBuf>,
    namespace: String,
}

impl OwnedUnlock {
    fn as_ref(&self) -> crate::sig::Unlock<'_> {
        crate::sig::Unlock {
            sig: &self.sig,
            signers: self.signers.as_deref(),
            namespace: &self.namespace,
        }
    }
}

fn parse_unlock(
    sig: Option<String>,
    signers: Option<String>,
    namespace: Option<String>,
) -> Result<Option<OwnedUnlock>, NoteError> {
    match (sig, signers) {
        (None, None) => Ok(None),
        (None, Some(_)) => Err(NoteError::new("--signers requires --sig <file.sig>")),
        (Some(sig), signers) => Ok(Some(OwnedUnlock {
            sig: std::path::PathBuf::from(sig),
            signers: signers.map(std::path::PathBuf::from),
            namespace: namespace
                .filter(|ns| !ns.trim().is_empty())
                .unwrap_or_else(|| crate::sig::UNLOCK_NAMESPACE.to_string()),
        })),
    }
}

pub fn main_from_env(args: &[String], prog_name: &str) -> i32 {
    let stdin_is_tty = std::io::IsTerminal::is_terminal(&std::io::stdin());
    let mut stdin = String::new();
    let needs_stdin = match cli_parse::parse(args) {
        Parsed::Run(Command::New {
            batch: Some(file), ..
        }) => file == "-",
        Parsed::Run(Command::New { body: None, .. }) => true,
        Parsed::Run(Command::Append { body: None, .. }) => true,
        Parsed::Run(Command::Edit {
            summary: None,
            body: None,
            tags: None,
            amends: None,
            ..
        }) => true,
        Parsed::Run(Command::Edit {
            body: Some(val), ..
        }) => val == "-",
        _ => false,
    };
    if needs_stdin && !stdin_is_tty {
        let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut stdin);
    }
    let (code, out, err) = run(args, prog_name, &stdin, !needs_stdin || stdin_is_tty);
    let nl = if cfg!(windows) { "\r\n" } else { "\n" };
    use std::io::Write;
    let _ = std::io::stdout().write_all(out.replace('\n', nl).as_bytes());
    let _ = std::io::stderr().write_all(err.replace('\n', nl).as_bytes());
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    code
}
