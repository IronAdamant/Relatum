//! Stdio MCP server. Newline-delimited JSON-RPC, no third-party crate.

use crate::batch;
use crate::error::NoteError;
use crate::grammar::{self, DIR_NAME};
use crate::json::{self, Value};
use crate::mcp_groups::{Groups, Surface};
use crate::mcp_schema;
use crate::mcp_support::{
    bool_or, check_optional_bool, check_optional_str, id_list, lookup, optional_int,
    optional_string, optional_tags, path_is_null, require_present_str, require_str, store_for_init,
    string_or, type_error, unknown_keys_warning, validate_ls, InvokeErr, Want, INVALID,
};
use crate::ops::{self, TagsIn};
use crate::prog;
use crate::pystr::{py_list, py_repr};
use crate::stamp;
use crate::store::{self, canonical_dir};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

pub fn main_mcp(args: &[String]) -> i32 {
    if !args.is_empty() {
        let nl = if cfg!(windows) { "\r\n" } else { "\n" };
        let _ = std::io::stderr().write_all(
            format!(
                "{name}-mcp takes no arguments. Set SWARMNOTES_DIR to choose a store.{nl}",
                name = prog::NAME
            )
            .as_bytes(),
        );
        return 2;
    }
    prog::set_current(prog::NAME);
    serve()
}

pub fn serve() -> i32 {
    // A typo in RELATUM_TOOLS / RELATUM_DISABLE stops the server, so the host
    // shows it as failed instead of serving a surprise surface. Mistakes in
    // the AGENTS.md block are warnings in the instructions instead.
    let mut groups = match Groups::from_env() {
        Ok(groups) => groups,
        Err(line) => {
            eprint_line(&line);
            return 2;
        }
    };
    let mut initialized = false;
    let mut watch = crate::watch::Watch::default();
    let stdin = std::io::stdin();
    let mut reader = std::io::BufReader::new(stdin.lock());
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let trimmed = line.trim_end_matches(['\r', '\n']);
                if trimmed.is_empty() {
                    continue;
                }
                // One stat per message: an agent may edit the AGENTS.md
                // block mid-session. Tell the client before answering.
                if groups.refresh() && initialized {
                    let mut stdout = std::io::stdout();
                    let _ = stdout.write_all(LIST_CHANGED.as_bytes());
                    let _ = stdout.write_all(b"\n");
                    let _ = stdout.flush();
                }
                if let Some(response) = handle_line(trimmed, &groups, &mut initialized, &mut watch)
                {
                    let mut stdout = std::io::stdout();
                    let _ = stdout.write_all(response.as_bytes());
                    let _ = stdout.write_all(b"\n");
                    let _ = stdout.flush();
                }
            }
        }
    }
    0
}

const LIST_CHANGED: &str = r#"{"jsonrpc":"2.0","method":"notifications/tools/list_changed"}"#;

fn handle_line(
    line: &str,
    groups: &Groups,
    initialized: &mut bool,
    watch: &mut crate::watch::Watch,
) -> Option<String> {
    let surface = groups.surface();
    let value = match json::parse(line) {
        Ok(value) => value,
        Err(_) => {
            return Some(rpc_error(&Value::Null, -32700, "Parse error", None));
        }
    };
    let Value::Object(_) = &value else {
        return Some(rpc_error(&Value::Null, -32600, "Invalid Request", None));
    };
    let Some(method) = value.get("method").and_then(Value::as_str) else {
        let id = value.get("id").cloned().unwrap_or(Value::Null);
        return Some(rpc_error(&id, -32600, "Invalid Request", None));
    };
    let id = value.get("id").cloned();
    let id = id?;

    let params = value.get("params");
    let result = match method {
        "initialize" => {
            *initialized = true;
            Ok(initialize(params, groups))
        }
        "ping" => Ok(json::obj(vec![])),
        "tools/list" => Ok(json::obj(vec![("tools", listed_tools(surface))])),
        "tools/call" => call_tool(params, surface, watch),
        "resources/list" => Ok(json::obj(vec![("resources", json::arr(vec![]))])),
        "prompts/list" => Ok(json::obj(vec![("prompts", json::arr(vec![]))])),
        other => Err(rpc_error(
            &id,
            -32601,
            "Method not found",
            Some(json::s(other)),
        )),
    };
    match result {
        Ok(body) => Some(rpc_ok(&id, body)),
        Err(message) => Some(message),
    }
}

/// tools/list, minus switched-off tools.
fn listed_tools(surface: &Surface) -> Value {
    let on = |suffix: &str| surface.is_on(suffix);
    let Value::Array(tools) = mcp_schema::tools(&on) else {
        return mcp_schema::tools(&on);
    };
    let prefix = format!("{}_", prog::NAME);
    Value::Array(
        tools
            .into_iter()
            .filter(|tool| {
                let name = tool.get("name").and_then(Value::as_str).unwrap_or("");
                surface.is_on(name.strip_prefix(&prefix).unwrap_or(name))
            })
            .collect(),
    )
}

fn initialize(params: Option<&Value>, groups: &Groups) -> Value {
    let surface = groups.surface();
    let mut instructions = mcp_schema::instructions(&|suffix: &str| surface.is_on(suffix));
    instructions.push_str(&groups.instructions_tail());
    let version = params
        .and_then(|params| params.get("protocolVersion"))
        .and_then(Value::as_str)
        .unwrap_or("2024-11-05");
    json::obj(vec![
        (
            "capabilities",
            json::obj(vec![
                (
                    "prompts",
                    json::obj(vec![("listChanged", json::bool_val(false))]),
                ),
                (
                    "resources",
                    json::obj(vec![
                        ("listChanged", json::bool_val(false)),
                        ("subscribe", json::bool_val(false)),
                    ]),
                ),
                (
                    "tools",
                    // The AGENTS.md block can change the tool list mid-session.
                    json::obj(vec![("listChanged", json::bool_val(true))]),
                ),
            ]),
        ),
        ("instructions", json::s(&instructions)),
        ("protocolVersion", json::s(version)),
        (
            "serverInfo",
            json::obj(vec![
                ("name", json::s(prog::NAME)),
                ("version", json::s(prog::VERSION)),
            ]),
        ),
    ])
}

fn call_tool(
    params: Option<&Value>,
    surface: &Surface,
    watch: &mut crate::watch::Watch,
) -> Result<Value, String> {
    let name = params
        .and_then(|params| params.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let arguments = params
        .and_then(|params| params.get("arguments"))
        .cloned()
        .unwrap_or_else(|| json::obj(vec![]));
    if name.is_empty() || !known_tool(name) {
        let text = format!("Unknown tool: {name}");
        log_fail(name, &text);
        return Ok(tool_error(&text));
    }
    let suffix = name
        .strip_prefix(&format!("{}_", prog::NAME))
        .unwrap_or(name);
    if let Some(text) = surface.refusal(suffix) {
        log_fail(name, &text);
        return Ok(tool_error(&text));
    }
    // Note files changed by hand since the last call: say at once which no
    // longer load. `check` reports everything itself.
    let notices = watch.notices(&|suffix: &str| named(surface, suffix), suffix == "check");
    match invoke(name, &arguments, surface) {
        Ok(mut value) => {
            if !notices.is_empty() {
                if let Value::Object(pairs) = &mut value {
                    pairs.push((
                        "note_problems".to_string(),
                        json::arr(notices.iter().map(|line| json::s(line)).collect()),
                    ));
                }
            }
            Ok(tool_ok(value))
        }
        Err(InvokeErr::Note(message)) => {
            let text = format!(
                "Error executing tool {name}: {message}{}",
                notice_text(&notices)
            );
            log_fail(name, &text);
            Ok(tool_error(&text))
        }
        Err(InvokeErr::Validation { fields, text }) => {
            log_rejected(name, &fields);
            let text = format!(
                "Error executing tool {name}: {text}{}",
                notice_text(&notices)
            );
            Ok(tool_error(&text))
        }
    }
}

fn notice_text(notices: &[String]) -> String {
    if notices.is_empty() {
        return String::new();
    }
    format!("\nNote problems: {}", notices.join("; "))
}

/// A tool's name as the agent sees it, or `None` when it is switched off
/// in this session (a hint must never point at a tool that is off).
pub(crate) fn named(surface: &Surface, suffix: &str) -> Option<String> {
    surface.is_on(suffix).then(|| prog::shown(suffix))
}

fn known_tool(name: &str) -> bool {
    [
        "init",
        "ls",
        "get",
        "new",
        "edit",
        "supersede",
        "check",
        "append",
    ]
    .iter()
    .any(|suffix| name == prog::tool(suffix))
}

fn invoke(name: &str, args: &Value, surface: &Surface) -> Result<Value, InvokeErr> {
    if name == prog::tool("init") {
        let path = require_str(args, "path", true)?;
        let path = path.unwrap_or(".");
        if path_is_null(args, "path") {
            return Err(type_error(name, "path", Want::Str, &Value::Null));
        }
        let store = store_for_init(path).map_err(|err| InvokeErr::Note(err.message))?;
        let root = store::ensure_store(&store).map_err(|err| InvokeErr::Note(err.message))?;
        let shown = canonical_dir(root);
        return Ok(json::obj(vec![
            ("root", json::s(&shown.display().to_string())),
            ("report_format", json::s("_shared/report-format")),
        ]));
    }
    if name == prog::tool("ls") {
        validate_ls(name, args)?;
        let scope = string_or(args, "scope", "");
        let kind = optional_string(args, "kind").filter(|text| !text.is_empty());
        let tag = optional_string(args, "tag").filter(|text| !text.is_empty());
        let include = bool_or(args, "include_superseded", false);
        let details = bool_or(args, "details", false);
        let bodies = bool_or(args, "include_bodies", false);
        let limit = optional_int(name, args, "limit")?.map(|n| usize::try_from(n).unwrap_or(0));
        let since = optional_string(args, "since")
            .filter(|text| !text.is_empty())
            .map(|text| ops::parse_since(&text))
            .transpose()
            .map_err(|err| note(err, surface))?;
        let root = tool_root(surface)?;
        let scope = grammar::cleaned_scope(scope);
        let query = ops::LsQuery {
            scope: scope.clone(),
            kind,
            tag,
            include_superseded: include,
            since,
            limit,
            details,
            bodies,
            lenient_scope: true,
        };
        let listing = ops::list_notes_with(&root, &query).map_err(|err| note(err, surface))?;
        let (why_empty, scope_is_note, more) =
            (listing.why_empty, listing.scope_is_note, listing.more);
        let listing = ops::Listing {
            rows: listing.rows,
            more,
            why_empty,
            scope_is_note,
        };
        let notes = listing
            .rows
            .into_iter()
            .map(|row| {
                let mut pairs = vec![
                    ("id", json::s(&row.id)),
                    ("kind", json::s(&row.kind)),
                    ("summary", json::s(&row.summary)),
                    ("status", json::s(&row.status)),
                ];
                if let Some(next) = row.superseded_by {
                    pairs.push(("superseded_by", json::s(&next)));
                }
                if let Some(last) = row.last_section {
                    pairs.push(("last_section", json::s(&last)));
                }
                if let Some(details) = row.details {
                    if let Some(author) = details.author {
                        pairs.push(("author", json::s(&author)));
                    }
                    if let Some(updated) = details.updated {
                        pairs.push(("updated", json::s(&updated)));
                    }
                    pairs.push(("modified", json::s(&details.modified)));
                }
                if let Some(body) = row.body {
                    pairs.push(("body", json::s(&body)));
                }
                if row.truncated {
                    pairs.push(("truncated", json::bool_val(true)));
                }
                if let Some(stamp) = row.stamp {
                    pairs.push(("stamp", json::s(&stamp)));
                }
                if let Some(use_for) = row.use_for {
                    pairs.push((
                        "use_for",
                        json::arr(use_for.iter().map(|s| json::s(s)).collect()),
                    ));
                }
                if let Some(do_not) = row.do_not_use_for {
                    pairs.push((
                        "do_not_use_for",
                        json::arr(do_not.iter().map(|s| json::s(s)).collect()),
                    ));
                }
                if let Some(route_to) = row.route_to {
                    pairs.push((
                        "route_to",
                        json::arr(route_to.iter().map(|s| json::s(s)).collect()),
                    ));
                }
                if row.immutable {
                    pairs.push(("immutable", json::bool_val(true)));
                }
                if let Some(amended_by) = row.amended_by {
                    pairs.push((
                        "amended_by",
                        json::arr(amended_by.iter().map(|s| json::s(s)).collect()),
                    ));
                }
                json::obj(pairs)
            })
            .collect();
        let mut result = vec![("notes", json::arr(notes))];
        if listing.more > 0 {
            result.push(("more", Value::Number(listing.more.to_string())));
        }
        if let Some(why) = &listing.why_empty {
            result.push(("why_empty", json::s(why)));
        }
        let mut ls_warnings = Vec::new();
        if listing.scope_is_note {
            ls_warnings.push(format!(
                "{scope} is a note, not a folder: it is listed alone; {get} reads it",
                get = prog::shown("get")
            ));
        }
        if let Some(warn) = unknown_keys_warning(
            name,
            args,
            &[
                "scope",
                "kind",
                "tag",
                "include_superseded",
                "limit",
                "since",
                "details",
                "include_bodies",
            ],
        ) {
            ls_warnings.push(warn);
        }
        if !ls_warnings.is_empty() {
            result.push((
                "warnings",
                json::arr(ls_warnings.iter().map(|w| json::s(w)).collect()),
            ));
        }
        return Ok(json::obj(result));
    }
    if name == prog::tool("get") {
        let ids = id_list(name, args)?;
        if ids.is_empty() {
            return Err(InvokeErr::Note(format!(
                "{} needs at least one note id",
                prog::shown("get")
            )));
        }
        check_optional_bool(name, args, "include_superseded")?;
        let history = bool_or(args, "include_superseded", false);
        let last = match optional_int(name, args, "last")? {
            Some(n) if n < 1 => {
                return Err(InvokeErr::Note(format!(
                    "last must be at least 1 (the number of sections to return from the end of a log), not {n}"
                )))
            }
            other => other.map(|n| usize::try_from(n).unwrap_or(usize::MAX)),
        };
        check_optional_str(name, args, "expect")?;
        let expect = optional_string(args, "expect")
            .filter(|text| !text.trim().is_empty())
            .map(|text| stamp::parse_expect(&text))
            .transpose()
            .map_err(InvokeErr::Note)?;
        if expect.is_some() && ids.len() != 1 {
            return Err(InvokeErr::Note(format!(
                "expect applies to one id, and {} were given; to pin several, write each id as \
                 id@stamp",
                ids.len()
            )));
        }
        let root = tool_root(surface)?;
        let mut found = Vec::new();
        let mut errors = Vec::new();
        let mut warnings = Vec::new();
        if let Some(warn) = unknown_keys_warning(
            name,
            args,
            &["ids", "id", "include_superseded", "last", "expect"],
        ) {
            warnings.push(warn);
        }
        for requested in &ids {
            let (id_and_anchor, pinned) = stamp::split_pinned(requested);
            let (raw_id, anchor) = crate::section::split_anchor(id_and_anchor);
            let cleaned = grammar::cleaned_id(raw_id);
            let lookup_id = cleaned.as_deref().unwrap_or(raw_id);
            let pinned = match pinned.map(stamp::parse_expect).transpose() {
                Ok(pinned) => pinned,
                Err(err) => {
                    errors.push(json::obj(vec![
                        ("id", json::s(requested)),
                        ("error", json::s(&format!("{id_and_anchor}@...: {err}"))),
                    ]));
                    continue;
                }
            };
            let expected = match (pinned, expect) {
                (Some(pinned), Some(given)) if pinned != given => {
                    return Err(InvokeErr::Note(format!(
                        "{requested} pins {pinned} but expect is {given}; give the stamp once \
                         (id@stamp or expect)"
                    )))
                }
                (pinned, given) => pinned.or(given),
            };
            match ops::resolve(&root, lookup_id) {
                Ok(resolved) => {
                    if let Some(clean) = &cleaned {
                        warnings.push(format!(
                            "cleaned id \"{raw_id}\" to \"{clean}\" (note ids omit .md and folder prefixes)"
                        ));
                    }
                    match anchor {
                        Some(slug) => {
                            let extracted = crate::section::extract(
                                &resolved.note.body,
                                &resolved.final_id,
                                slug,
                            )
                            .map(|(sec, all_slugs)| (sec.slug, sec.slice.to_string(), all_slugs));
                            match extracted {
                                Ok(hit) => found.push((
                                    id_and_anchor.to_string(),
                                    resolved,
                                    expected,
                                    Some(hit),
                                )),
                                Err(err) => errors.push(json::obj(vec![
                                    ("id", json::s(id_and_anchor)),
                                    ("error", json::s(&err.message)),
                                ])),
                            }
                        }
                        None => found.push((raw_id.to_string(), resolved, expected, None)),
                    }
                }
                Err(err) => {
                    let mut msg = agent_message(err, surface);
                    if msg == format!("no such note: {lookup_id}") {
                        if let Some(hint) = ops::missing_note_hint(&root, lookup_id) {
                            msg = format!("{msg} ({hint})");
                        }
                    }
                    errors.push(json::obj(vec![
                        ("id", json::s(id_and_anchor)),
                        ("error", json::s(&msg)),
                    ]));
                }
            }
        }
        let mut notes: Vec<Value> = found
            .iter()
            .map(|(id, resolved, expected, section_hit)| {
                fetched(id, resolved, last, expected.as_ref(), section_hit.as_ref())
            })
            .collect();
        if history && !found.is_empty() {
            let live: Vec<&str> = found
                .iter()
                .map(|(_, resolved, _, _)| resolved.final_id.as_str())
                .collect();
            let replaced = ops::replaced_notes(&root, &live).map_err(|err| note(err, surface))?;
            for (fetched, replaced) in notes.iter_mut().zip(replaced) {
                if let Value::Object(pairs) = fetched {
                    pairs.push(("superseded".to_string(), replaced_list(&replaced)));
                }
            }
        }
        let mut result = vec![("notes", json::arr(notes)), ("errors", json::arr(errors))];
        if !warnings.is_empty() {
            result.push((
                "warnings",
                json::arr(warnings.iter().map(|w| json::s(w)).collect()),
            ));
        }
        return Ok(json::obj(result));
    }
    if name == prog::tool("new") {
        if let Some(items) = lookup(args, "notes").filter(|value| !matches!(value, Value::Null)) {
            return new_batch(name, args, items, surface);
        }
        let id = require_present_str(name, args, "id")?;
        let kind = require_present_str(name, args, "kind")?;
        let summary = require_present_str(name, args, "summary")?;
        let body = require_present_str(name, args, "body")?;
        check_optional_str(name, args, "author")?;
        check_optional_str(name, args, "supersedes")?;
        check_optional_str(name, args, "amends")?;
        let tags = optional_tags(name, args)?;
        let author = optional_string(args, "author");
        let supersedes = optional_string(args, "supersedes").filter(|old| !old.is_empty());
        let amends = optional_string(args, "amends").filter(|old| !old.is_empty());
        let (root, created) = root_for_write(surface)?;
        let item = ops::NewNote {
            id: id.clone(),
            kind,
            summary,
            body,
            author,
            tags: tags.map(TagsIn::List),
            supersedes: supersedes.clone(),
            amends: amends.clone(),
        };
        let added = ops::add_notes(&root, vec![item], false).map_err(|err| {
            let mut msg = agent_message(err, surface);
            if msg.starts_with("invalid note id:") {
                if let Some(slug) = grammar::suggested_id(&id) {
                    msg.push_str(&format!(" Try {slug}."));
                }
            }
            InvokeErr::Note(msg)
        })?;
        let mut warnings = added[0].warnings.clone();
        if let Some(warn) = unknown_keys_warning(
            name,
            args,
            &[
                "id",
                "kind",
                "summary",
                "body",
                "author",
                "tags",
                "supersedes",
                "amends",
                "notes",
            ],
        ) {
            warnings.push(warn);
        }
        let mut pairs = vec![("id", json::s(&id))];
        if let Some(old) = supersedes {
            pairs.push(("superseded", json::s(&old)));
        }
        if let Some(target) = amends {
            pairs.push(("amended", json::s(&target)));
        }
        pairs.push(("written", written_of(&added)));
        if !warnings.is_empty() {
            pairs.push((
                "warnings",
                json::arr(warnings.iter().map(|w| json::s(w)).collect()),
            ));
        }
        push_created(&mut pairs, created);
        return Ok(json::obj(pairs));
    }
    if name == prog::tool("supersede") {
        let old = require_present_str(name, args, "old")?;
        let new = require_present_str(name, args, "new")?;
        let root = tool_root(surface)?;
        let (old, new, stamp) = ops::supersede_note_stamped(&root, &old, &new).map_err(|err| {
            // Usually the relatum_new for the replacement failed first.
            if err.message == format!("no such note: {new}") {
                return InvokeErr::Note(format!(
                    "no such note: {new}. Write the replacement first with {tool} (summary at most \
                     {max} characters), then call {supersede} again.",
                    tool = prog::shown("new"),
                    max = grammar::SUMMARY_MAX,
                    supersede = prog::shown("supersede"),
                ));
            }
            note(err, surface)
        })?;
        return Ok(json::obj(vec![
            ("old", json::s(&old)),
            ("new", json::s(&new)),
            ("written", written(&[(&old, &stamp)])),
        ]));
    }
    if name == prog::tool("edit") {
        let id = require_present_str(name, args, "id")?;
        let author = require_present_str(name, args, "author")?;
        check_optional_str(name, args, "summary")?;
        check_optional_str(name, args, "body")?;
        check_optional_str(name, args, "amends")?;
        let change = ops::NoteEdit {
            summary: optional_string(args, "summary"),
            body: optional_string(args, "body"),
            tags: optional_tags(name, args)?,
            amends: optional_string(args, "amends"),
        };
        let root = tool_root(surface)?;
        let edited = ops::edit_note_detailed(&root, &id, &author, change, None)
            .map_err(|err| note(err, surface))?;
        let mut written_notes: Vec<(&str, &str)> = vec![(&id, &edited.stamp)];
        if let Some((target_id, target_stamp)) = &edited.amended {
            written_notes.push((target_id, target_stamp));
        }
        let mut pairs = vec![("id", json::s(&id)), ("updated", json::s(&edited.updated))];
        if let Some((target_id, _)) = &edited.amended {
            pairs.push(("amended", json::s(target_id)));
        }
        pairs.push(("written", written(&written_notes)));
        if let Some(warn) = unknown_keys_warning(
            name,
            args,
            &["id", "author", "summary", "body", "tags", "amends"],
        ) {
            pairs.push(("warnings", json::arr(vec![json::s(&warn)])));
        }
        return Ok(json::obj(pairs));
    }
    if name == prog::tool("check") {
        check_optional_bool(name, args, "full")?;
        check_optional_str(name, args, "scope")?;
        let full = bool_or(args, "full", false);
        let offset = optional_int(name, args, "offset")?.unwrap_or(0);
        let limit = optional_int(name, args, "limit")?.unwrap_or(crate::lint::PAGE as i64);
        if offset < 0 || limit < 1 {
            return Err(InvokeErr::Note(
                "offset must be 0 or more and limit at least 1".to_string(),
            ));
        }
        let scope = string_or(args, "scope", "").trim_matches('/').to_string();
        let root = tool_root(surface)?;
        if !scope.is_empty() {
            check_scope(&root, &scope, surface)?;
        }
        let lint = crate::lint::lint(&root, &scope).map_err(|err| note(err, surface))?;
        if full {
            return Ok(crate::lint::page(&lint, offset as usize, limit as usize));
        }
        return Ok(crate::lint::summary(&lint, &|suffix: &str| {
            named(surface, suffix)
        }));
    }
    if name == prog::tool("append") {
        let id = require_present_str(name, args, "id")?;
        let heading = require_present_str(name, args, "heading")?;
        let body = require_present_str(name, args, "body")?;
        check_optional_str(name, args, "summary")?;
        let summary = optional_string(args, "summary");
        let (root, created_store) = root_for_write(surface)?;
        let done = crate::log::append_entry(&root, &id, &heading, &body, summary.as_deref(), None)
            .map_err(|err| note(err, surface))?;
        let mut pairs = vec![
            ("id", json::s(&id)),
            ("heading", json::s(&done.heading)),
            ("sections", Value::Number(done.sections.to_string())),
            ("updated", json::s(&done.updated)),
            ("written", written(&[(&id, &done.stamp)])),
        ];
        if done.created {
            pairs.push(("created", json::bool_val(true)));
        }
        if let Some(warn) = unknown_keys_warning(name, args, &["id", "heading", "body", "summary"])
        {
            pairs.push(("warnings", json::arr(vec![json::s(&warn)])));
        }
        push_created(&mut pairs, created_store);
        return Ok(json::obj(pairs));
    }
    Err(InvokeErr::Note(format!("Unknown tool: {name}")))
}

/// `relatum_new` with `notes`: every note is checked, then all are written,
/// or none are.
fn new_batch(
    name: &str,
    args: &Value,
    items: &Value,
    surface: &Surface,
) -> Result<Value, InvokeErr> {
    let Value::Array(items) = items else {
        return Err(type_error(name, "notes", Want::NoteList, items));
    };
    if let Some(key) = batch::FIELDS
        .iter()
        .find(|key| lookup(args, key).is_some_and(|value| !matches!(value, Value::Null)))
    {
        return Err(InvokeErr::Validation {
            fields: vec![(*key).to_string()],
            text: format!(
                "{INVALID}{key} is set beside notes. Put every note, with its {key}, in notes, \
                 or leave notes out to write one note."
            ),
        });
    }
    if items.is_empty() {
        return Err(InvokeErr::Note(format!(
            "notes is empty. Pass at least one note, or call {name} with id, kind, summary, and body."
        )));
    }
    let notes = batch::notes_from_json(items).map_err(|err| InvokeErr::Validation {
        fields: vec![err.field.clone()],
        text: match err.example {
            Some(example) => format!(
                "{INVALID}{}. Call {name} again with {} like {example}.",
                err.text, err.field
            ),
            None => format!("{INVALID}{}. Nothing was written.", err.text),
        },
    })?;
    let (root, created) = root_for_write(surface)?;
    let added = ops::add_notes(&root, notes, true).map_err(|err| {
        InvokeErr::Note(format!(
            "{} Nothing was written.",
            agent_message(err, surface)
        ))
    })?;
    let ids = added.iter().map(|item| json::s(&item.id)).collect();
    let superseded: Vec<Value> = added
        .iter()
        .filter_map(|item| {
            item.superseded
                .as_ref()
                .map(|old| json::obj(vec![("old", json::s(old)), ("new", json::s(&item.id))]))
        })
        .collect();
    let amended: Vec<Value> = added
        .iter()
        .filter_map(|item| {
            item.amended
                .as_ref()
                .map(|old| json::obj(vec![("old", json::s(old)), ("new", json::s(&item.id))]))
        })
        .collect();
    let mut warnings: Vec<Value> = added
        .iter()
        .flat_map(|item| {
            item.warnings
                .iter()
                .map(|warn| json::s(&format!("{}: {warn}", item.id)))
        })
        .collect();
    if let Some(warn) = unknown_keys_warning(name, args, &["notes"]) {
        warnings.push(json::s(&warn));
    }
    let mut result = vec![("ids", json::arr(ids))];
    if !superseded.is_empty() {
        result.push(("superseded", json::arr(superseded)));
    }
    if !amended.is_empty() {
        result.push(("amended", json::arr(amended)));
    }
    result.push(("written", written_of(&added)));
    if !warnings.is_empty() {
        result.push(("warnings", json::arr(warnings)));
    }
    push_created(&mut result, created);
    Ok(json::obj(result))
}

/// `written` on a write reply: `{ref, stamp}` for each note file the call
/// wrote, in the order written. The stamp is of the text written.
fn written(notes: &[(&str, &str)]) -> Value {
    json::arr(
        notes
            .iter()
            .map(|(id, stamp)| {
                json::obj(vec![
                    ("ref", json::s(&stamp::note_ref(id))),
                    ("stamp", json::s(stamp)),
                ])
            })
            .collect(),
    )
}

/// `written` for `add_notes`: the new notes, then the notes they marked
/// superseded or amended (deduplicated per note id, keeping the final stamp).
fn written_of(added: &[ops::Added]) -> Value {
    let mut notes: Vec<(&str, &str)> = added
        .iter()
        .map(|item| (item.id.as_str(), item.stamp.as_str()))
        .collect();
    for item in added {
        if let (Some(old), Some(stamp)) = (&item.superseded, &item.superseded_stamp) {
            push_written(&mut notes, old, stamp);
        }
        if let (Some(target), Some(stamp)) = (&item.amended, &item.amended_stamp) {
            push_written(&mut notes, target, stamp);
        }
    }
    written(&notes)
}

fn push_written<'a>(notes: &mut Vec<(&'a str, &'a str)>, id: &'a str, stamp: &'a str) {
    if let Some(entry) = notes.iter_mut().find(|(seen, _)| *seen == id) {
        entry.1 = stamp;
    } else {
        notes.push((id, stamp));
    }
}

/// One note of a `get` reply. `stamp` is the stamp of the note returned
/// (the end of the chain). With `expected` (from `expect` or `id@stamp`)
/// and a different stamp, the note also carries `expected` and
/// `changed_since_brief: true`.
fn fetched(
    requested: &str,
    resolved: &ops::Resolved,
    last: Option<usize>,
    expected: Option<&crate::sigillum_core::Stamp>,
    section_hit: Option<&(String, String, Vec<String>)>,
) -> Value {
    let note = &resolved.note;
    let is_log = note.get_str("kind") == Some(grammar::LOG_KIND);
    let (body, log_sections) = if let Some((_, slice, _)) = section_hit {
        (slice.clone(), 0)
    } else if is_log {
        let total = crate::log::section_starts(&note.body).len();
        match last {
            Some(n) => crate::log::last_sections(&note.body, n),
            None => (note.body.trim_end_matches('\n').to_string(), total),
        }
    } else {
        (note.body.trim_end_matches('\n').to_string(), 0)
    };
    let body = match crate::amend::banner(&resolved.amended_by) {
        Some(notice) if body.is_empty() => notice,
        Some(notice) => format!("{notice}\n\n{body}"),
        None => body,
    };
    let mut pairs = vec![
        ("requested_id", json::s(requested)),
        ("id", json::s(&resolved.final_id)),
        ("kind", json::s(note.get_str("kind").unwrap_or(""))),
        ("summary", json::s(note.summary())),
        (
            "status",
            json::s(note.get_str("status").unwrap_or("active")),
        ),
        ("body", json::s(&body)),
        (
            "chain",
            json::arr(resolved.chain.iter().map(|id| json::s(id)).collect()),
        ),
    ];
    if let Some((slug, _, all_slugs)) = section_hit {
        pairs.push(("section", json::s(slug)));
        pairs.push((
            "available_sections",
            json::arr(all_slugs.iter().map(|s| json::s(s)).collect()),
        ));
    } else if is_log {
        // How many sections the log has; body holds the last `last` of them.
        pairs.push(("sections", Value::Number(log_sections.to_string())));
    }
    if let Some(author) = note.get_str("author") {
        if !author.is_empty() {
            pairs.push(("author", json::s(author)));
        }
    }
    if let Some(crate::meta::MetaVal::List(tags)) = note.get("tags") {
        if !tags.is_empty() {
            pairs.push((
                "tags",
                json::arr(tags.iter().map(|tag| json::s(tag)).collect()),
            ));
        }
    }
    if let Some(use_for) = note.list_field("use_for") {
        pairs.push((
            "use_for",
            json::arr(use_for.iter().map(|s| json::s(s)).collect()),
        ));
    }
    if let Some(do_not) = note.list_field("do_not_use_for") {
        pairs.push((
            "do_not_use_for",
            json::arr(do_not.iter().map(|s| json::s(s)).collect()),
        ));
    }
    if let Some(route_to) = note.list_field("route_to") {
        pairs.push((
            "route_to",
            json::arr(route_to.iter().map(|s| json::s(s)).collect()),
        ));
    }
    if note.is_immutable() {
        pairs.push(("immutable", json::bool_val(true)));
    }
    let amends = crate::amend::ids_of(note, "amends");
    if !amends.is_empty() {
        pairs.push((
            "amends",
            json::arr(amends.iter().map(|s| json::s(s)).collect()),
        ));
    }
    if !resolved.amended_by.is_empty() {
        pairs.push((
            "amended_by",
            json::arr(
                resolved
                    .amended_by
                    .iter()
                    .map(|item| {
                        json::obj(vec![
                            ("id", json::s(&item.id)),
                            ("summary", json::s(&item.summary)),
                        ])
                    })
                    .collect(),
            ),
        ));
    }
    let stamp = resolved.stamp();
    if let Some(expected) = expected {
        let expected = expected.to_string();
        if expected != stamp {
            pairs.push(("expected", json::s(&expected)));
            pairs.push(("changed_since_brief", json::bool_val(true)));
        }
    }
    pairs.insert(2, ("stamp", json::s(&stamp)));
    json::obj(pairs)
}
/// `superseded` on a fetched note: the notes it replaced, oldest first.
fn replaced_list(replaced: &[ops::Replaced]) -> Value {
    json::arr(
        replaced
            .iter()
            .map(|old| {
                json::obj(vec![
                    ("id", json::s(&old.id)),
                    ("superseded_by", json::s(&old.superseded_by)),
                    ("summary", json::s(old.note.summary())),
                    ("body", json::s(old.note.body.trim_end_matches('\n'))),
                ])
            })
            .collect(),
    )
}

fn note(err: NoteError, surface: &Surface) -> InvokeErr {
    InvokeErr::Note(agent_message(err, surface))
}

/// The store for a write. With none, the first write creates it where
/// relatum_init would (C5); the second value is its path, to say so once.
fn root_for_write(surface: &Surface) -> Result<(PathBuf, Option<String>), InvokeErr> {
    store::root_for_write().map_err(|err| note(err, surface))
}

fn push_created(pairs: &mut Vec<(&str, Value)>, created: Option<String>) {
    if let Some(shown) = created {
        pairs.push(("created_store", json::s(&store::created_text(&shown))));
    }
}

/// The store, or an error that says what to do: the first relatum_new
/// creates one (C5); relatum_init when it is on.
fn tool_root(surface: &Surface) -> Result<PathBuf, InvokeErr> {
    match store::locate().map_err(|err| note(err, surface))? {
        Some(root) => Ok(root),
        None => {
            let here = std::env::current_dir()
                .map(|dir| canonical_dir(dir).display().to_string())
                .unwrap_or_else(|_| ".".to_string());
            let init = named(surface, "init")
                .map(|init| format!(", or {init} creates it empty"))
                .unwrap_or_default();
            let env = if prog::behind_harness() {
                String::new()
            } else {
                " To use a store elsewhere, set SWARMNOTES_DIR to its path in this server's MCP config.".to_string()
            };
            Err(InvokeErr::Note(format!(
                "no {DIR_NAME}/ found in {here} or any parent, so there are no notes yet. \
                 {new} with your first note creates the store there{init}.{env}",
                new = prog::shown("new"),
            )))
        }
    }
}

/// A scope exists once a note is written under it. Say so instead of only
/// "no such scope", so a child listing its own fresh scope knows what to do.
fn check_scope(root: &Path, scope: &str, _surface: &Surface) -> Result<(), InvokeErr> {
    let scope = scope.trim_matches('/');
    if store::scope_exists(root, scope) {
        let parts: Vec<&str> = scope.split('/').collect();
        if let Some(why) = crate::exclude::Filter::load(root).why_excluded(root, &parts, true) {
            return Err(InvokeErr::Note(format!(
                "scope {scope} is excluded from notes ({why}); nothing in it is a note"
            )));
        }
        return Ok(());
    }
    let next = if grammar::valid_id(scope) {
        format!(
            "Nothing is written there yet; {new} with an id like {scope}/<slug> creates it.",
            new = prog::shown("new")
        )
    } else {
        format!(
            "{ls} with no scope lists every note.",
            ls = prog::shown("ls")
        )
    };
    Err(InvokeErr::Note(format!("no such scope: {scope}. {next}")))
}

/// Error text for a tool result. An invalid id also says what a valid one
/// looks like. Tools that are off in this session are not named.
fn agent_message(err: NoteError, surface: &Surface) -> String {
    // A batch error names its item first; explain the rest as usual.
    if let Some((head, rest)) = err.message.split_once("]: ") {
        if head.starts_with("notes[") && head[6..].bytes().all(|b| b.is_ascii_digit()) {
            let inner = agent_message(NoteError::new(rest), surface);
            let end = if inner.ends_with('.') { "" } else { "." };
            return format!("{head}]: {inner}{end}");
        }
    }
    let (edit, supersede) = (named(surface, "edit"), named(surface, "supersede"));
    if let Some(rest) = err.message.strip_prefix("note already exists: ") {
        let id = rest.trim_end_matches(" (pick another id)");
        let mut ways = Vec::new();
        if let Some(edit) = &edit {
            ways.push(format!("{edit} for a small fix by its author"));
        }
        if let Some(supersede) = &supersede {
            ways.push(format!(
                "write the replacement under a new id and call {supersede} with old={id}"
            ));
        }
        if ways.is_empty() {
            return format!("note already exists: {id}. Pick another id.");
        }
        return format!(
            "note already exists: {id}. Pick another id. To change {id}: {}.",
            ways.join(", or ")
        );
    }
    if err.message.contains("; only its author edits it in place") {
        let replace = supersede
            .map(|supersede| {
                format!(", or write a replacement under a new id and call {supersede} with old set to this note")
            })
            .unwrap_or_default();
        return format!("{}. Write a finding with your view{replace}.", err.message);
    }
    if err.message.starts_with("invalid note id:") {
        return format!(
            "{}. Ids are lowercase segments joined by /, each matching {}, e.g. net/retry-decision.",
            err.message,
            grammar::SEGMENT
        );
    }
    err.message
}
fn tool_ok(value: Value) -> Value {
    json::obj(vec![
        (
            "content",
            json::arr(vec![json::obj(vec![
                // Compact: this text is what most hosts put in the model's context.
                ("text", json::s(&json::write_compact(&value))),
                ("type", json::s("text")),
            ])]),
        ),
        ("isError", json::bool_val(false)),
        ("structuredContent", json::obj(vec![("result", value)])),
    ])
}

fn tool_error(text: &str) -> Value {
    json::obj(vec![
        (
            "content",
            json::arr(vec![json::obj(vec![
                ("text", json::s(text)),
                ("type", json::s("text")),
            ])]),
        ),
        ("isError", json::bool_val(true)),
    ])
}

fn rpc_ok(id: &Value, result: Value) -> String {
    json::write_compact(&json::obj(vec![
        ("jsonrpc", json::s("2.0")),
        ("id", id.clone()),
        ("result", result),
    ]))
}

fn rpc_error(id: &Value, code: i64, message: &str, data: Option<Value>) -> String {
    let mut pairs = vec![
        ("code", Value::Number(code.to_string())),
        ("message", json::s(message)),
    ];
    if let Some(data) = data {
        pairs.push(("data", data));
    }
    json::write_compact(&json::obj(vec![
        ("jsonrpc", json::s("2.0")),
        ("id", id.clone()),
        ("error", json::obj(pairs)),
    ]))
}

fn eprint_line(text: &str) {
    // Python's logging StreamHandler writes through a text-mode stderr, which
    // uses CRLF on Windows. Match that so the log bytes are the same.
    let nl = if cfg!(windows) { "\r\n" } else { "\n" };
    let _ = std::io::stderr().write_all(format!("{text}{nl}").as_bytes());
}

fn log_fail(name: &str, text: &str) {
    eprint_line(&format!("Tool {} failed: {}", py_repr(name), py_repr(text)));
}

fn log_rejected(name: &str, fields: &[String]) {
    eprint_line(&format!(
        "Tool {} rejected arguments: {}",
        py_repr(name),
        py_list(fields)
    ));
}
