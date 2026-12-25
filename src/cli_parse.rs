//! Argument parsing with argparse's rules and error texts for this CLI's
//! grammar (tests/help_text.rs records them).

use crate::pystr::py_repr;
use crate::root_resolve::StoreContext;
use std::path::PathBuf;

pub const COMMANDS: &[&str] = &["init", "new", "ls", "get", "supersede", "check"];
/// Commands added after the six original ones.
pub const EXTRA_COMMANDS: &[&str] = &["mcp", "append", "ready", "edit", "search", "lint"];

/// Parsed arguments for `relatum new` (boxed inside `Command` to keep enum size lean).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewArgs {
    pub id: String,
    pub kind: String,
    pub summary: String,
    pub author: Option<String>,
    pub tags: Option<String>,
    pub body: Option<String>,
    /// `--supersedes OLD`: mark OLD superseded by this note, same call.
    pub supersedes: Option<String>,
    /// `--amends OLD`: mark OLD amended by this note, same call.
    pub amends: Option<String>,
    /// `--tier 1|2|3|4`: additive DomainPack tier.
    pub tier: Option<u8>,
    /// `--template NAME`: instantiate a built-in immutable DomainPack template.
    pub template: Option<String>,
    /// `--batch FILE` (`-` is stdin): a JSON array of notes, written
    /// all or none. The other arguments are then empty.
    pub batch: Option<String>,
    pub ctx: StoreContext,
}

/// Parsed arguments for `relatum edit` (boxed inside `Command` to keep enum size lean).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditArgs {
    pub id: String,
    pub author: String,
    pub summary: Option<String>,
    pub body: Option<String>,
    pub tags: Option<String>,
    pub amends: Option<String>,
    pub sig: Option<String>,
    pub signers: Option<String>,
    pub namespace: Option<String>,
    pub ctx: StoreContext,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Init {
        path: String,
        ctx: StoreContext,
    },
    New(Box<NewArgs>),
    Ls {
        scope: String,
        kind: Option<String>,
        tag: Option<String>,
        all: bool,
        /// `--limit N`; values below 1 arrive as `Some(0)` and are refused.
        limit: Option<usize>,
        since: Option<String>,
        details: bool,
        /// `--bodies`: print each note's body too.
        bodies: bool,
        verbose: bool,
        ctx: StoreContext,
    },
    Get {
        ids: Vec<String>,
        /// `--last N`: for a log, only its last N sections.
        last: Option<usize>,
        /// `--expect STAMP`: the stamp the caller was briefed with (one id
        /// only; checked here). An id may also be written `ID@STAMP`.
        expect: Option<String>,
        /// `--stamp`: print each note's stamp.
        stamp: bool,
        verbose: bool,
        ctx: StoreContext,
    },
    Supersede {
        old: String,
        new: String,
        sig: Option<String>,
        signers: Option<String>,
        namespace: Option<String>,
        ctx: StoreContext,
    },
    Check {
        summary: bool,
        json: bool,
        ctx: StoreContext,
    },
    /// Add a dated section to a log note.
    Append {
        id: String,
        heading: String,
        body: Option<String>,
        sig: Option<String>,
        signers: Option<String>,
        namespace: Option<String>,
        ctx: StoreContext,
    },
    /// Edit a live note in place (CLI parity with `relatum_edit`).
    Edit(Box<EditArgs>),
    /// Search notes by text across ids, summaries, tags, routing keys, and bodies.
    Search {
        query: String,
        scope: String,
        kind: Option<String>,
        tag: Option<String>,
        all: bool,
        limit: Option<usize>,
        json: bool,
        verbose: bool,
        ctx: StoreContext,
    },
    /// One line: can the store be used (C1 readiness).
    Ready {
        json: bool,
        ctx: StoreContext,
    },
    /// Start the stdio MCP server. Same process as the `relatum-mcp` binary.
    Mcp,
}

#[derive(Debug)]
pub enum Parsed {
    Help(Option<String>),
    Run(Command),
    /// `child` is the subcommand whose usage to print. None uses the top-level usage.
    Fail {
        child: Option<String>,
        message: String,
    },
}

struct Flag {
    name: &'static str,
    takes: bool,
    required: bool,
}

pub fn parse(args: &[String]) -> Parsed {
    let mut index = 0;
    let mut ended = false;
    let mut command: Option<String> = None;
    let mut early_unknown = Vec::new();
    let mut child_args = Vec::new();
    while index < args.len() {
        let token = &args[index];
        if !ended && token == "--" {
            ended = true;
            index += 1;
            continue;
        }
        if !ended && is_help(token) && command.is_none() {
            return Parsed::Help(None);
        }
        if command.is_none() {
            if !ended && is_option(token) {
                early_unknown.push(token.clone());
            } else {
                command = Some(token.clone());
            }
        } else {
            child_args.push(token.clone());
        }
        index += 1;
    }
    let Some(command) = command else {
        return Parsed::Fail {
            child: None,
            message: "the following arguments are required: cmd".to_string(),
        };
    };
    // `mcp`, `append` and `ready` are not in COMMANDS. The usage line and the
    // invalid-choice list stay the six original commands; the help names the
    // others in a closing line.
    if !EXTRA_COMMANDS.contains(&command.as_str()) && !COMMANDS.contains(&command.as_str()) {
        return Parsed::Fail {
            child: None,
            message: format!(
                "argument cmd: invalid choice: {} (choose from {})",
                py_repr(&command),
                COMMANDS
                    .iter()
                    .map(|name| py_repr(name))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        };
    }
    if !early_unknown.is_empty() {
        return Parsed::Fail {
            child: None,
            message: format!("unrecognized arguments: {}", early_unknown.join(" ")),
        };
    }
    match parse_child(&command, &child_args) {
        Ok(cmd) => Parsed::Run(cmd),
        Err(ChildFail::Help) => Parsed::Help(Some(command)),
        Err(ChildFail::Message(message)) => Parsed::Fail {
            child: Some(command),
            message,
        },
        Err(ChildFail::Unrecognized(extra)) => Parsed::Fail {
            child: None,
            message: format!("unrecognized arguments: {}", extra.join(" ")),
        },
    }
}

enum ChildFail {
    Help,
    Message(String),
    Unrecognized(Vec<String>),
}

fn parse_child(cmd: &str, args: &[String]) -> Result<Command, ChildFail> {
    let flags = flags_for(cmd);
    let mut values: Vec<(&str, String)> = Vec::new();
    let mut positionals = Vec::new();
    let mut unknown = Vec::new();
    let mut index = 0;
    let mut ended = false;
    while index < args.len() {
        let token = &args[index];
        if !ended && token == "--" {
            ended = true;
            index += 1;
            continue;
        }
        if !ended && is_help(token) {
            return Err(ChildFail::Help);
        }
        if !ended && is_option(token) {
            let (name, inline) = split_inline(token);
            let Some(flag) = flags.iter().find(|flag| flag.name == name) else {
                unknown.push(token.clone());
                index += 1;
                continue;
            };
            if !flag.takes {
                if let Some(explicit) = inline {
                    return Err(ChildFail::Message(format!(
                        "argument {name}: ignored explicit argument {}",
                        py_repr(&explicit)
                    )));
                }
                set_value(&mut values, flag.name, String::new());
                index += 1;
                continue;
            }
            let value = if let Some(explicit) = inline {
                index += 1;
                explicit
            } else {
                index += 1;
                if index >= args.len() {
                    return Err(ChildFail::Message(format!(
                        "argument {name}: expected one argument"
                    )));
                }
                let value = args[index].clone();
                index += 1;
                value
            };
            set_value(&mut values, flag.name, value);
            continue;
        }
        positionals.push(token.clone());
        index += 1;
    }

    let mut missing = Vec::new();
    let batch = cmd == "new" && values.iter().any(|(name, _)| *name == "--batch");
    let has_template = cmd == "new" && values.iter().any(|(name, _)| *name == "--template");
    if batch {
        // A batch file carries every note's fields; nothing else may be given
        // except store/root routing flags.
        let mut clash: Vec<String> = positionals
            .iter()
            .take(1)
            .map(|_| "id".to_string())
            .collect();
        clash.extend(
            values
                .iter()
                .filter(|(name, _)| {
                    !matches!(
                        *name,
                        "--batch" | "--project-root" | "--allow-home-root" | "--store"
                    )
                })
                .map(|(name, _)| (*name).to_string()),
        );
        if !clash.is_empty() {
            return Err(ChildFail::Message(format!(
                "argument --batch: not allowed with {} (put them in the batch file)",
                clash.join(", ")
            )));
        }
    }
    match cmd {
        "init" => {}
        "new" => {
            if positionals.is_empty() && !batch && !has_template {
                missing.push("id".to_string());
            }
        }
        "ls" => {}
        "get" => {
            if positionals.is_empty() {
                missing.push("ids".to_string());
            }
        }
        "append" | "edit" => {
            if positionals.is_empty() {
                missing.push("id".to_string());
            }
        }
        "search" => {
            if positionals.is_empty() {
                missing.push("query".to_string());
            }
        }
        "supersede" => {
            if positionals.is_empty() {
                missing.push("old".to_string());
                missing.push("new".to_string());
            } else if positionals.len() == 1 {
                missing.push("new".to_string());
            }
        }
        "check" | "lint" | "mcp" | "ready" => {}
        _ => {}
    }
    for flag in flags {
        if flag.required
            && !batch
            && !has_template
            && values.iter().all(|(name, _)| *name != flag.name)
        {
            missing.push(flag.name.to_string());
        }
    }
    if !missing.is_empty() {
        return Err(ChildFail::Message(format!(
            "the following arguments are required: {}",
            missing.join(", ")
        )));
    }

    let max_pos = match cmd {
        "init" | "ls" => 1,
        "new" | "append" | "edit" => 1,
        "get" | "search" => usize::MAX,
        "supersede" => 2,
        _ => 0,
    };
    let mut extra = unknown;
    if positionals.len() > max_pos {
        extra.extend(positionals.drain(max_pos..));
    }
    if !extra.is_empty() {
        return Err(ChildFail::Unrecognized(extra));
    }

    let opt = |name: &str| -> Option<String> {
        values
            .iter()
            .rev()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.clone())
    };
    let store_override = match opt("--store") {
        None => None,
        Some(s) if s.trim().is_empty() => {
            return Err(ChildFail::Message(
                "argument --store: path must not be empty".to_string(),
            ));
        }
        Some(s) => Some(PathBuf::from(s.trim())),
    };
    let project_root = match opt("--project-root") {
        None => None,
        Some(s) if s.trim().is_empty() => {
            return Err(ChildFail::Message(
                "argument --project-root: path must not be empty".to_string(),
            ));
        }
        Some(s) => Some(PathBuf::from(s.trim())),
    };
    let ctx = StoreContext {
        store_override,
        project_root,
        allow_home_root: opt("--allow-home-root").is_some(),
    };
    Ok(match cmd {
        "init" => Command::Init {
            path: positionals
                .first()
                .cloned()
                .unwrap_or_else(|| ".".to_string()),
            ctx,
        },
        "new" => Command::New(Box::new(NewArgs {
            id: if batch || positionals.is_empty() {
                String::new()
            } else {
                positionals.remove(0)
            },
            kind: opt("--kind").unwrap_or_default(),
            summary: opt("--summary").unwrap_or_default(),
            author: opt("--author"),
            tags: opt("--tags"),
            body: opt("--body"),
            supersedes: opt("--supersedes"),
            amends: opt("--amends"),
            tier: match opt("--tier") {
                None => None,
                Some(raw) => match crate::cleanroom::Tier::parse_str(&raw) {
                    Ok(t) => Some(t.as_u8()),
                    Err(msg) => return Err(ChildFail::Message(format!("argument --tier: {msg}"))),
                },
            },
            template: opt("--template"),
            batch: opt("--batch"),
            ctx,
        })),
        "ls" => Command::Ls {
            scope: positionals.first().cloned().unwrap_or_default(),
            kind: opt("--kind"),
            tag: opt("--tag"),
            all: opt("--all").is_some(),
            limit: match opt("--limit") {
                None => None,
                Some(text) => match text.trim().parse::<i64>() {
                    Ok(n) => Some(usize::try_from(n).unwrap_or(0)),
                    Err(_) => {
                        return Err(ChildFail::Message(format!(
                            "argument --limit: invalid int value: {}",
                            py_repr(&text)
                        )))
                    }
                },
            },
            since: opt("--since"),
            details: opt("--details").is_some(),
            bodies: opt("--bodies").is_some(),
            verbose: opt("--verbose").is_some(),
            ctx,
        },
        "get" => Command::Get {
            expect: match opt("--expect") {
                None => None,
                Some(text) => Some(checked_expect(&text, &positionals)?),
            },
            stamp: opt("--stamp").is_some(),
            ids: positionals,
            last: match opt("--last") {
                None => None,
                Some(text) => match text.trim().parse::<usize>() {
                    Ok(n) if n >= 1 => Some(n),
                    _ => {
                        return Err(ChildFail::Message(format!(
                            "argument --last: expected a number of sections, 1 or more, not {}",
                            py_repr(&text)
                        )))
                    }
                },
            },
            verbose: opt("--verbose").is_some(),
            ctx,
        },
        "append" => Command::Append {
            id: positionals.remove(0),
            heading: opt("--heading").unwrap_or_default(),
            body: opt("--body"),
            sig: opt("--sig"),
            signers: opt("--signers"),
            namespace: opt("--namespace"),
            ctx,
        },
        "edit" => Command::Edit(Box::new(EditArgs {
            id: positionals.remove(0),
            author: opt("--author").unwrap_or_default(),
            summary: opt("--summary"),
            body: opt("--body"),
            tags: opt("--tags"),
            amends: opt("--amends"),
            sig: opt("--sig"),
            signers: opt("--signers"),
            namespace: opt("--namespace"),
            ctx,
        })),
        "search" => Command::Search {
            query: positionals.join(" "),
            scope: opt("--scope").unwrap_or_default(),
            kind: opt("--kind"),
            tag: opt("--tag"),
            all: opt("--all").is_some(),
            limit: match opt("--limit") {
                None => None,
                Some(text) => match text.trim().parse::<i64>() {
                    Ok(n) => Some(usize::try_from(n).unwrap_or(0)),
                    Err(_) => {
                        return Err(ChildFail::Message(format!(
                            "argument --limit: invalid int value: {}",
                            py_repr(&text)
                        )))
                    }
                },
            },
            json: opt("--json").is_some(),
            verbose: opt("--verbose").is_some(),
            ctx,
        },
        "ready" => Command::Ready {
            json: opt("--json").is_some(),
            ctx,
        },
        "check" | "lint" => Command::Check {
            summary: opt("--summary").is_some(),
            json: opt("--json").is_some(),
            ctx,
        },
        "supersede" => Command::Supersede {
            old: positionals.remove(0),
            new: positionals.remove(0),
            sig: opt("--sig"),
            signers: opt("--signers"),
            namespace: opt("--namespace"),
            ctx,
        },
        _ => Command::Mcp,
    })
}

fn root_flags() -> Vec<Flag> {
    vec![
        Flag {
            name: "--project-root",
            takes: true,
            required: false,
        },
        Flag {
            name: "--allow-home-root",
            takes: false,
            required: false,
        },
        Flag {
            name: "--store",
            takes: true,
            required: false,
        },
    ]
}

fn flags_for(cmd: &str) -> Vec<Flag> {
    let mut flags = match cmd {
        "new" => vec![
            Flag {
                name: "--kind",
                takes: true,
                required: true,
            },
            Flag {
                name: "--summary",
                takes: true,
                required: true,
            },
            Flag {
                name: "--author",
                takes: true,
                required: false,
            },
            Flag {
                name: "--tags",
                takes: true,
                required: false,
            },
            Flag {
                name: "--body",
                takes: true,
                required: false,
            },
            Flag {
                name: "--supersedes",
                takes: true,
                required: false,
            },
            Flag {
                name: "--amends",
                takes: true,
                required: false,
            },
            Flag {
                name: "--tier",
                takes: true,
                required: false,
            },
            Flag {
                name: "--template",
                takes: true,
                required: false,
            },
            Flag {
                name: "--batch",
                takes: true,
                required: false,
            },
        ],
        "ls" => vec![
            Flag {
                name: "--kind",
                takes: true,
                required: false,
            },
            Flag {
                name: "--tag",
                takes: true,
                required: false,
            },
            Flag {
                name: "--all",
                takes: false,
                required: false,
            },
            Flag {
                name: "--limit",
                takes: true,
                required: false,
            },
            Flag {
                name: "--since",
                takes: true,
                required: false,
            },
            Flag {
                name: "--details",
                takes: false,
                required: false,
            },
            Flag {
                name: "--bodies",
                takes: false,
                required: false,
            },
            Flag {
                name: "--verbose",
                takes: false,
                required: false,
            },
        ],
        "get" => vec![
            Flag {
                name: "--last",
                takes: true,
                required: false,
            },
            Flag {
                name: "--expect",
                takes: true,
                required: false,
            },
            Flag {
                name: "--stamp",
                takes: false,
                required: false,
            },
            Flag {
                name: "--verbose",
                takes: false,
                required: false,
            },
        ],
        "check" | "lint" => vec![
            Flag {
                name: "--summary",
                takes: false,
                required: false,
            },
            Flag {
                name: "--json",
                takes: false,
                required: false,
            },
        ],
        "append" => vec![
            Flag {
                name: "--heading",
                takes: true,
                required: true,
            },
            Flag {
                name: "--body",
                takes: true,
                required: false,
            },
            Flag {
                name: "--sig",
                takes: true,
                required: false,
            },
            Flag {
                name: "--signers",
                takes: true,
                required: false,
            },
            Flag {
                name: "--namespace",
                takes: true,
                required: false,
            },
        ],
        "edit" => vec![
            Flag {
                name: "--author",
                takes: true,
                required: true,
            },
            Flag {
                name: "--summary",
                takes: true,
                required: false,
            },
            Flag {
                name: "--body",
                takes: true,
                required: false,
            },
            Flag {
                name: "--tags",
                takes: true,
                required: false,
            },
            Flag {
                name: "--amends",
                takes: true,
                required: false,
            },
            Flag {
                name: "--sig",
                takes: true,
                required: false,
            },
            Flag {
                name: "--signers",
                takes: true,
                required: false,
            },
            Flag {
                name: "--namespace",
                takes: true,
                required: false,
            },
        ],
        "search" => vec![
            Flag {
                name: "--scope",
                takes: true,
                required: false,
            },
            Flag {
                name: "--kind",
                takes: true,
                required: false,
            },
            Flag {
                name: "--tag",
                takes: true,
                required: false,
            },
            Flag {
                name: "--all",
                takes: false,
                required: false,
            },
            Flag {
                name: "--limit",
                takes: true,
                required: false,
            },
            Flag {
                name: "--json",
                takes: false,
                required: false,
            },
            Flag {
                name: "--verbose",
                takes: false,
                required: false,
            },
        ],
        "supersede" => vec![
            Flag {
                name: "--sig",
                takes: true,
                required: false,
            },
            Flag {
                name: "--signers",
                takes: true,
                required: false,
            },
            Flag {
                name: "--namespace",
                takes: true,
                required: false,
            },
        ],
        "ready" => vec![Flag {
            name: "--json",
            takes: false,
            required: false,
        }],
        _ => Vec::new(),
    };
    if cmd != "mcp" {
        flags.extend(root_flags());
    }
    flags
}

/// `get --expect STAMP`: a `sha256-c1` stamp, for exactly one id, and the
/// same stamp as that id's `@STAMP` if it has one. Returns the stamp in
/// its written form (lower-case hex).
fn checked_expect(text: &str, ids: &[String]) -> Result<String, ChildFail> {
    let fail = |message: String| ChildFail::Message(format!("argument --expect: {message}"));
    let stamp = crate::stamp::parse_expect(text).map_err(fail)?;
    if ids.len() != 1 {
        return Err(fail(format!(
            "applies to one id, and {} were given; pin several as ID@STAMP",
            ids.len()
        )));
    }
    if let (_, Some(pinned)) = crate::stamp::split_pinned(&ids[0]) {
        if crate::stamp::parse_expect(pinned).is_ok_and(|pinned| pinned != stamp) {
            return Err(fail(format!(
                "{} pins a different stamp; give the stamp once",
                ids[0]
            )));
        }
    }
    Ok(stamp.to_string())
}

fn set_value(values: &mut Vec<(&str, String)>, name: &'static str, value: String) {
    if let Some((_, slot)) = values.iter_mut().find(|(key, _)| *key == name) {
        *slot = value;
    } else {
        values.push((name, value));
    }
}

fn is_help(token: &str) -> bool {
    token == "-h" || token == "--help"
}

fn is_option(token: &str) -> bool {
    token.starts_with('-') && token != "-"
}

fn split_inline(token: &str) -> (&str, Option<String>) {
    if let Some((name, value)) = token.split_once('=') {
        if name.starts_with("--") && name != "--" {
            return (name, Some(value.to_string()));
        }
    }
    (token, None)
}
