//! The `relatum` / `swarmnotes` command line.

use crate::cli_help::{help_text, usage_only};
use crate::cli_parse::{self, Command, EditArgs, Parsed};
use crate::compact_out;
use crate::error::NoteError;
use crate::ops;
use crate::prog;
use crate::root_resolve::{self, StoreContext};
use crate::sig::{parse_unlock, OwnedUnlock};
use crate::store;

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
        Command::Init { path, ctx } => {
            let (_, shown) = root_resolve::cli_init_store(&path, &ctx)?;
            out.push_str(&shown);
            out.push('\n');
            Ok(0)
        }
        Command::New(new_args) => {
            if let Some(file) = new_args.batch {
                let text = if file == "-" {
                    stdin.to_string()
                } else {
                    crate::velum::root::validate_root_path(std::path::Path::new(&file), true)
                        .map_err(|error| NoteError::new(format!("--batch {file}: {error}")))?;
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
                let root = root_for_write(&new_args.ctx, err, prog_name)?;
                let added = ops::add_notes(&root, notes, true)
                    .map_err(|error| NoteError::new(format!("{error} (nothing was written)")))?;
                for item in added {
                    emit_added(item, true, out, err, prog_name);
                }
                return Ok(0);
            }
            let ctx = new_args.ctx.clone();
            let item = crate::templates::from_cli_new(*new_args, stdin, stdin_is_tty)?;
            let root = root_for_write(&ctx, err, prog_name)?;
            for added in ops::add_notes(&root, vec![item], false)? {
                emit_added(added, false, out, err, prog_name);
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
            verbose,
            ctx,
        } => {
            let since = since.as_deref().map(ops::parse_since).transpose()?;
            let root = root_resolve::find_root_with(&ctx)?;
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
            for warn in &listing.warnings {
                err.push_str(&format!("{prog_name}: warning: {warn}\n"));
            }
            let mut rendered = if bodies {
                ops::format_ls_bodies(&listing.rows)
            } else {
                ops::format_ls(&listing.rows)
            };
            rendered.push_str(&ops::format_more(listing.more));
            out.push_str(&compact_out::shape_text(
                &rendered,
                compact_out::DEFAULT_LIST_MAX_BYTES,
                verbose,
                compact_out::CLI_VERBOSE_HINT,
            ));
            Ok(0)
        }
        Command::Get {
            ids,
            last,
            expect,
            stamp,
            verbose,
            ctx,
        } => {
            let root = root_resolve::find_root_with(&ctx)?;
            let mut failed = false;
            let mut printed = 0usize;
            let mut rendered = String::new();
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
                            rendered.push('\n');
                        }
                        printed += 1;
                        rendered.push_str(&ops::format_get(&resolved, line.as_deref()));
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
            if last.is_some() {
                out.push_str(&rendered);
            } else {
                out.push_str(&compact_out::shape_text(
                    &rendered,
                    compact_out::DEFAULT_GET_MAX_BYTES,
                    verbose,
                    compact_out::CLI_VERBOSE_HINT,
                ));
            }
            Ok(if failed { 1 } else { 0 })
        }
        Command::Supersede {
            old,
            new,
            sig,
            signers,
            namespace,
            ctx,
        } => {
            let root = root_for_write(&ctx, err, prog_name)?;
            let unlock = parse_unlock(sig, signers, namespace)?;
            let unlock_ref = unlock.as_ref().map(OwnedUnlock::as_ref);
            let (old, new, _) =
                ops::supersede_note_with_unlock(&root, &old, &new, unlock_ref.as_ref())?;
            out.push_str(&format!("{old} -> {new}\n"));
            Ok(0)
        }
        Command::Check { summary, json, ctx } if summary || json => {
            let root = root_resolve::find_root_with(&ctx)?;
            let lint = crate::lint::lint(&root, "")?;
            let value =
                crate::mcp_redact::redact_value(crate::lint::summary(&lint, &|suffix: &str| {
                    Some(prog::shown(suffix))
                }));
            if json {
                out.push_str(&crate::json::write_compact(&value));
                out.push('\n');
            } else {
                out.push_str(&crate::lint::summary_text(&value));
            }
            Ok(if lint.errors() == 0 { 0 } else { 1 })
        }
        Command::Check { ctx, .. } => {
            let root = root_resolve::find_root_with(&ctx)?;
            let (errors, warnings) = ops::check(&root)?;
            for warning in &warnings {
                out.push_str(&format!(
                    "warning: {}\n",
                    crate::mcp_redact::redact_secrets(warning)
                ));
            }
            for error in &errors {
                out.push_str(&format!(
                    "error: {}\n",
                    crate::mcp_redact::redact_secrets(error)
                ));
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
            ctx,
        } => {
            let body = match body {
                Some(body) => body,
                None if stdin_is_tty => String::new(),
                None => stdin.to_string(),
            };
            let root = root_for_write(&ctx, err, prog_name)?;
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
        Command::Edit(edit_args) => {
            let EditArgs {
                id,
                author,
                summary,
                body,
                tags,
                amends,
                sig,
                signers,
                namespace,
                ctx,
            } = *edit_args;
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
                csv.split(',')
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .map(str::to_string)
                    .collect()
            });
            let unlock = parse_unlock(sig, signers, namespace)?;
            let unlock_ref = unlock.as_ref().map(OwnedUnlock::as_ref);
            let root = root_resolve::find_root_with(&ctx)?;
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
            verbose,
            ctx,
        } => {
            let root = root_resolve::find_root_with(&ctx)?;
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
                let value = compact_out::shape_search_json(
                    crate::search::format_json(&query, &result),
                    compact_out::DEFAULT_LIST_MAX_BYTES,
                    verbose,
                    compact_out::CLI_VERBOSE_HINT,
                );
                out.push_str(&crate::json::write_compact(&value));
                out.push('\n');
            } else {
                let text = crate::search::format_text(&result);
                out.push_str(&compact_out::shape_text(
                    &text,
                    compact_out::DEFAULT_LIST_MAX_BYTES,
                    verbose,
                    compact_out::CLI_VERBOSE_HINT,
                ));
            }
            Ok(0)
        }
        Command::Ready { json, ctx } => {
            let report = crate::ready::report_with(&ctx);
            if json {
                out.push_str(&format!("{}\n", crate::json::write_compact(&report)));
            } else {
                out.push_str(&crate::ready::format_text(&report));
            }
            let is_error =
                report.get("health").and_then(crate::json::Value::as_str) == Some("ERROR");
            Ok(if is_error { 1 } else { 0 })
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
fn root_for_write(
    ctx: &StoreContext,
    err: &mut String,
    prog_name: &str,
) -> Result<std::path::PathBuf, NoteError> {
    let (root, created) = root_resolve::root_for_write_with(ctx)?;
    if let Some(shown) = created {
        err.push_str(&format!(
            "{prog_name}: created store {}\n",
            store::created_text(&shown)
        ));
    }
    Ok(root)
}

fn emit_added(
    item: ops::Added,
    with_id_prefix: bool,
    out: &mut String,
    err: &mut String,
    prog_name: &str,
) {
    for warn in &item.warnings {
        if with_id_prefix {
            err.push_str(&format!("{prog_name}: warning: {}: {warn}\n", item.id));
        } else {
            err.push_str(&format!("{prog_name}: warning: {warn}\n"));
        }
    }
    out.push_str(&format!("{}\n", item.id));
    if let Some(old) = item.superseded {
        out.push_str(&format!("{old} -> {}\n", item.id));
    }
    if let Some(target) = item.amended {
        out.push_str(&format!("{} amends {target}\n", item.id));
    }
}

pub fn main_from_env(args: &[String], prog_name: &str) -> i32 {
    let stdin_is_tty = std::io::IsTerminal::is_terminal(&std::io::stdin());
    let mut stdin = String::new();
    let needs_stdin = match cli_parse::parse(args) {
        Parsed::Run(Command::New(new)) => {
            new.batch.as_deref() == Some("-")
                || (new.body.is_none() && new.batch.is_none() && new.template.is_none())
        }
        Parsed::Run(Command::Append { body: None, .. }) => true,
        Parsed::Run(Command::Edit(edit)) => {
            edit.body.as_deref() == Some("-")
                || (edit.summary.is_none()
                    && edit.body.is_none()
                    && edit.tags.is_none()
                    && edit.amends.is_none())
        }
        _ => false,
    };
    if needs_stdin && !stdin_is_tty {
        let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut stdin);
    }
    let (code, out, err) = run(args, prog_name, &stdin, !needs_stdin || stdin_is_tty);
    let nl = if cfg!(windows) { "\r\n" } else { "\n" };
    use std::io::Write;
    let (mut so, mut se) = (std::io::stdout(), std::io::stderr());
    let _ = so
        .write_all(out.replace('\n', nl).as_bytes())
        .and_then(|_| so.flush());
    let _ = se
        .write_all(err.replace('\n', nl).as_bytes())
        .and_then(|_| se.flush());
    code
}
