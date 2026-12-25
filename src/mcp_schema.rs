//! Tool list payload. Field order is fixed (tests/fixtures/mcp/ records it).

use crate::grammar::SUMMARY_MAX;
use crate::json::{self, Value};
use crate::prog;

pub fn instructions(on: &dyn Fn(&str) -> bool) -> String {
    let init = if on("init") {
        format!(
            "\n{init} creates an empty store; the first {new} also creates one.",
            init = prog::shown("init"),
            new = prog::shown("new")
        )
    } else {
        format!(
            "\nThe first {new} creates the store.",
            new = prog::shown("new")
        )
    };
    let env = if prog::behind_harness() {
        String::new()
    } else {
        "\nIf the working directory is not the project, the host must set\nSWARMNOTES_DIR to the .swarmnotes path."
            .to_string()
    };
    format!(
        "\
{name_title} keeps notes every agent can cite by id: rules and decisions,
handoffs, findings. They are markdown files under .swarmnotes/; an id is the
path without .md. A brief names ids instead of pasting text:

Task: <what to do>
Read first: <note IDs>
Your scope: <directory under .swarmnotes/>
Done when: <checkable end condition>

{get} follows superseded_by. {ls} hides superseded notes unless
include_superseded is true.{init}{env}
{when}",
        name_title = title_name(),
        get = prog::shown("get"),
        ls = prog::shown("ls"),
        when = when_to_use(on),
    )
}

/// The paragraph of the instructions that says when notes beat grep or
/// asking (1.4.0; Examen had none).
pub fn when_to_use(on: &dyn Fn(&str) -> bool) -> String {
    let log = if on("append") {
        format!(
            "\nA running record (a lane's decisions, appended all day) is a kind: log note:\n{append} adds a dated section, {get} with last: 2 reads the end.",
            append = prog::shown("append"),
            get = prog::shown("get"),
        )
    } else {
        String::new()
    };
    format!(
        "\
Reach for notes before grep or asking another agent. After a context
refresh, {ls} your scope with include_bodies, or {get} your
handoff note. Before you stop, write one ({new}; supersedes
replaces the last). Put what other agents call in an api note (e.g.
<scope>/api); read theirs the same way. One {new} call with notes
writes several notes.{log}
",
        ls = prog::shown("ls"),
        get = prog::shown("get"),
        new = prog::shown("new"),
    )
}

fn title_name() -> String {
    let mut chars = prog::NAME.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// The tool list. `on` says which tools are on in this session, so no
/// description points at a tool that is off.
pub fn tools(on: &dyn Fn(&str) -> bool) -> Value {
    let named = |suffix: &str| on(suffix).then(|| prog::shown(suffix));
    let (new_tool, get_tool) = (prog::shown("new"), prog::shown("get"));
    let new = format!(
        "\
Write a rule or decision every agent must follow, cited by id instead of\n\
pasted into every brief; or a handoff, api note, finding, or attempt.\n\
\n\
kind: decision, constraint, convention (rules), context, format, finding,\n\
attempt, or log (running record{append}).\n\
summary: one line (<= {max} chars). body: under ~300 words.\n\
supersedes replaces an id; amends marks an older note amended_by this one.\n\
notes writes a batch. First note creates the store.\n",
        append = named("append")
            .map(|append| format!(" via {append}"))
            .unwrap_or_default(),
        max = SUMMARY_MAX,
    );
    let edit_head = "\
Fix a note you wrote, in place: new summary, body or tags; updated becomes\n\
today. Only the note's author may edit it.";
    let edit = match named("supersede") {
        Some(supersede) => format!(
            "{edit_head} To replace a note, or change\nsomeone else's, write a new note and call {supersede} with old set to it.\n"
        ),
        None => format!("{edit_head}\n"),
    };
    let supersede = format!(
        "\
Replace a note: mark old as replaced by new (a fresh handoff or api note, a\n\
changed decision). Write new with {new_tool} first ({new_tool} with supersedes\n\
does both). Later reads of old follow to new; listings hide old unless\n\
include_superseded.\n"
    );
    let get = "\
Read notes by id (ids list or single id): Read first notes, handoffs, api notes.\n\
Follows superseded_by and shows amended by notices at top. For a log, last: 2\n\
returns only its last two sections (sections is the count); #section anchors\n\
return available_sections. Returns notes, errors for failed ids, and each stamp.\n\
Pin as id@stamp or expect: a changed note sets changed_since_brief: true.\n";
    let ls = format!(
        "\
What notes exist: id, kind, summary and status, for one scope (a folder such\n\
as m5/editor) or the whole store. Use it before grep or asking: after a context\n\
refresh, list your scope to find your handoff; before using another agent's\n\
code, list its scope for an api note. include_bodies saves a {get_tool} per note\n\
and adds each note's stamp.\n\
kind and tag filter; superseded notes are left out unless include_superseded.\n\
A log also shows last_section.\n"
    );
    let init = format!(
        "\
Create an empty store (.swarmnotes with _shared/report-format) in the working\n\
directory or at SWARMNOTES_DIR. Rarely needed: the first {new_tool} creates it.\n"
    );
    let append = format!(
        "\
Add to a log: a running record such as a lane's decisions or progress,\n\
appended many times a day. Adds a section headed with the date and time (UTC)\n\
and your heading; no length limit. Read the end back with {get_tool} and last: 2.\n\
Creates the log (and store, if needed) on its first entry.\n"
    );
    json::arr(vec![
        tool("init", &init, init_schema(), false),
        tool("ls", &ls, ls_schema(), true),
        tool("get", get, get_schema(), true),
        tool("new", &new, new_schema(), false),
        tool("edit", &edit, edit_schema(), false),
        tool("supersede", &supersede, supersede_schema(), false),
        tool("check", CHECK, check_schema(), true),
        tool("append", &append, append_schema(), false),
    ])
}

/// One tool entry. `read_only` marks a tool that changes nothing
/// (`annotations.readOnlyHint`), so a host can hand it to a reviewer.
fn tool(suffix: &str, description: &str, input: Value, read_only: bool) -> Value {
    let name = prog::tool(suffix);
    let mut pairs = Vec::new();
    if read_only {
        pairs.push((
            "annotations",
            json::obj(vec![("readOnlyHint", json::bool_val(true))]),
        ));
    }
    pairs.push(("description", json::s(description)));
    pairs.push(("inputSchema", input));
    pairs.push(("name", json::s(&name)));
    pairs.push(("outputSchema", output_schema(&name)));
    json::obj(pairs)
}
fn output_schema(name: &str) -> Value {
    json::obj(vec![
        (
            "properties",
            json::obj(vec![(
                "result",
                json::obj(vec![
                    ("additionalProperties", json::bool_val(true)),
                    ("title", json::s("Result")),
                    ("type", json::s("object")),
                ]),
            )]),
        ),
        ("required", json::arr(vec![json::s("result")])),
        ("type", json::s("object")),
        ("title", json::s(&format!("{name}Output"))),
    ])
}

fn schema(name: &str, properties: Value, required: &[&str]) -> Value {
    let mut pairs = vec![("properties", properties)];
    if !required.is_empty() {
        pairs.push((
            "required",
            json::arr(required.iter().map(|item| json::s(item)).collect()),
        ));
    }
    pairs.push(("type", json::s("object")));
    pairs.push(("title", json::s(&format!("{name}Arguments"))));
    json::obj(pairs)
}

fn str_prop(title: &str, default: Option<&str>) -> Value {
    let mut pairs = Vec::new();
    if let Some(default) = default {
        pairs.push(("default", json::s(default)));
    }
    pairs.push(("title", json::s(title)));
    pairs.push(("type", json::s("string")));
    json::obj(pairs)
}

fn optional_str(title: &str) -> Value {
    json::obj(vec![
        (
            "anyOf",
            json::arr(vec![
                json::obj(vec![("type", json::s("string"))]),
                json::obj(vec![("type", json::s("null"))]),
            ]),
        ),
        ("default", Value::Null),
        ("title", json::s(title)),
    ])
}

fn bool_prop(title: &str) -> Value {
    json::obj(vec![
        ("default", json::bool_val(false)),
        ("title", json::s(title)),
        ("type", json::s("boolean")),
    ])
}

fn root_props() -> Vec<(&'static str, Value)> {
    vec![
        (
            "project_root",
            described(
                optional_str("Project Root"),
                "Optional project or repository path; resolves nearest git root and refuses $HOME or filesystem roots unless allow_home_root is true.",
            ),
        ),
        (
            "allow_home_root",
            described(
                bool_prop("Allow Home Root"),
                "Explicitly permit $HOME or a filesystem root as project_root.",
            ),
        ),
    ]
}

fn verbose_prop() -> (&'static str, Value) {
    (
        "verbose",
        described(
            bool_prop("Verbose"),
            "Return full unclipped output instead of the compact inline budget.",
        ),
    )
}

fn init_schema() -> Value {
    let mut props = vec![("path", str_prop("Path", Some(".")))];
    props.extend(root_props());
    schema(&prog::tool("init"), json::obj(props), &[])
}

fn ls_schema() -> Value {
    let mut props = vec![
        ("scope", str_prop("Scope", Some(""))),
        ("kind", optional_str("Kind")),
        ("include_superseded", bool_prop("Include Superseded")),
        ("tag", optional_str("Tag")),
        (
            "limit",
            described(
                optional_typed("Limit", "integer"),
                "Return at most this many notes. When notes are left out, the result has more (how many).",
            ),
        ),
        (
            "since",
            described(
                optional_str("Since"),
                "Only notes written or changed at or after this time: a date such as 2026-11-05 \
                 (from local midnight, the calendar updated uses) or a time such as \
                 2026-11-05T14:30:00Z or 2026-11-05T14:30:00+11:00 (no zone means local). \
                 Pass a modified value from an earlier details listing to see what is new.",
            ),
        ),
        (
            "details",
            described(
                bool_prop("Details"),
                "Also return author, updated, and modified (file time, UTC) per note.",
            ),
        ),
        (
            "include_bodies",
            described(
                bool_prop("Include Bodies"),
                &format!(
                    "Also return each body, cut at {one} characters ({all} in all); truncated: true \
                     marks a cut, and {get} returns the whole note.",
                    get = prog::tool("get"),
                    one = crate::ops::LS_BODY_MAX,
                    all = crate::ops::LS_BODIES_TOTAL,
                ),
            ),
        ),
    ];
    props.push(verbose_prop());
    props.extend(root_props());
    schema(&prog::tool("ls"), json::obj(props), &[])
}

/// A property schema with a description, for arguments an LLM fills.
fn described(property: Value, description: &str) -> Value {
    let Value::Object(mut pairs) = property else {
        return property;
    };
    pairs.insert(0, ("description".to_string(), json::s(description)));
    Value::Object(pairs)
}

fn optional_typed(title: &str, type_name: &str) -> Value {
    json::obj(vec![
        (
            "anyOf",
            json::arr(vec![
                json::obj(vec![("type", json::s(type_name))]),
                json::obj(vec![("type", json::s("null"))]),
            ]),
        ),
        ("default", Value::Null),
        ("title", json::s(title)),
    ])
}

fn get_schema() -> Value {
    let mut props = vec![
        (
            "ids",
            described(
                json::obj(vec![
                    (
                        "anyOf",
                        json::arr(vec![
                            json::obj(vec![
                                ("items", json::obj(vec![("type", json::s("string"))])),
                                ("type", json::s("array")),
                            ]),
                            json::obj(vec![("type", json::s("string"))]),
                            json::obj(vec![("type", json::s("null"))]),
                        ]),
                    ),
                    ("default", Value::Null),
                    ("title", json::s("Ids")),
                ]),
                "List of note ids to read (e.g. [\"net/retry\"]), or a single id string.",
            ),
        ),
        (
            "id",
            described(
                optional_str("Id"),
                "Single note id to read, alternative to ids.",
            ),
        ),
        (
            "include_superseded",
            described(
                bool_prop("Include Superseded"),
                "Also return superseded: the notes each live note replaced (id, superseded_by, \
                 summary, body), oldest first. For handoffs written as deltas.",
            ),
        ),
        (
            "last",
            described(
                optional_typed("Last", "integer"),
                "For a log: return only its last N sections. Other notes come back whole.",
            ),
        ),
        (
            "expect",
            described(
                optional_str("Expect"),
                "With one id: the stamp your brief gave for it (sha256-c1:...). If the note \
                 returned (after following superseded_by) has another stamp, it carries \
                 changed_since_brief: true and expected. Same as writing the id as id@stamp.",
            ),
        ),
    ];
    props.push(verbose_prop());
    props.extend(root_props());
    schema(&prog::tool("get"), json::obj(props), &[])
}

/// A summary argument: its limit is in the schema and the description.
fn summary_prop(property: Value, description: &str) -> Value {
    let Value::Object(mut pairs) = described(property, description) else {
        unreachable!("described keeps an object")
    };
    pairs.insert(
        1,
        (
            "maxLength".to_string(),
            Value::Number(SUMMARY_MAX.to_string()),
        ),
    );
    Value::Object(pairs)
}

fn new_schema() -> Value {
    let mut properties = note_properties();
    properties.push((
        "supersedes",
        described(
            optional_str("Supersedes"),
            "Id of a live note this one replaces; it is marked superseded in the same call.",
        ),
    ));
    properties.push((
        "amends",
        described(
            optional_str("Amends"),
            "Id of an older note this one amends; adds amended_by on that note in the same call.",
        ),
    ));
    properties.push((
        "tier",
        described(
            optional_typed("Tier", "integer"),
            "DomainPack tier: 1 (Docs), 2 (Core Engineering), 3 (Languages/Infra), or 4 (Repo/Org Overlays).",
        ),
    ));
    properties.push((
        "template",
        described(
            optional_str("Template"),
            "Built-in immutable DomainPack template: rattle-verification or core-engineering.",
        ),
    ));
    properties.push((
        "notes",
        described(
            json::obj(vec![
                (
                    "anyOf",
                    json::arr(vec![
                        json::obj(vec![("items", note_item()), ("type", json::s("array"))]),
                        json::obj(vec![("type", json::s("null"))]),
                    ]),
                ),
                ("default", Value::Null),
                ("title", json::s("Notes")),
            ]),
            "Several notes, each with the fields above, instead of one. All are checked first; \
             one bad note writes none.",
        ),
    ));
    properties.extend(root_props());
    // No required list: a call sends one note's fields, template, or notes.
    schema(&prog::tool("new"), json::obj(properties), &[])
}

/// The top-level fields of one note.
fn note_properties() -> Vec<(&'static str, Value)> {
    vec![
        ("id", str_prop("Id", None)),
        ("kind", str_prop("Kind", None)),
        (
            "summary",
            summary_prop(
                str_prop("Summary", None),
                &format!("One line, at most {SUMMARY_MAX} characters; shown in listings."),
            ),
        ),
        ("body", str_prop("Body", None)),
        ("author", optional_str("Author")),
        (
            "tags",
            json::obj(vec![
                (
                    "anyOf",
                    json::arr(vec![
                        json::obj(vec![
                            ("items", json::obj(vec![("type", json::s("string"))])),
                            ("type", json::s("array")),
                        ]),
                        json::obj(vec![("type", json::s("null"))]),
                    ]),
                ),
                ("default", Value::Null),
                ("title", json::s("Tags")),
            ]),
        ),
    ]
}

/// One item of notes, kept short: the descriptions are on the top-level
/// fields it repeats.
fn note_item() -> Value {
    let string = || json::obj(vec![("type", json::s("string"))]);
    json::obj(vec![
        (
            "properties",
            json::obj(vec![
                ("id", string()),
                ("kind", string()),
                (
                    "summary",
                    json::obj(vec![
                        ("maxLength", Value::Number(SUMMARY_MAX.to_string())),
                        ("type", json::s("string")),
                    ]),
                ),
                ("body", string()),
                ("author", string()),
                (
                    "tags",
                    json::obj(vec![("items", string()), ("type", json::s("array"))]),
                ),
                ("supersedes", string()),
                ("amends", string()),
                ("tier", json::obj(vec![("type", json::s("integer"))])),
                ("immutable", json::obj(vec![("type", json::s("boolean"))])),
            ]),
        ),
        (
            "required",
            json::arr(["id", "kind", "summary", "body"].map(json::s).to_vec()),
        ),
        ("type", json::s("object")),
    ])
}

fn edit_schema() -> Value {
    let tags = json::obj(vec![
        (
            "anyOf",
            json::arr(vec![
                json::obj(vec![
                    ("items", json::obj(vec![("type", json::s("string"))])),
                    ("type", json::s("array")),
                ]),
                json::obj(vec![("type", json::s("null"))]),
            ]),
        ),
        ("default", Value::Null),
        ("title", json::s("Tags")),
    ]);
    let mut props = vec![
        (
            "id",
            described(str_prop("Id", None), "The note to correct."),
        ),
        (
            "author",
            described(
                str_prop("Author", None),
                "Who is editing; must be the note's author.",
            ),
        ),
        (
            "summary",
            summary_prop(
                optional_str("Summary"),
                &format!("New one-line summary, at most {SUMMARY_MAX} characters."),
            ),
        ),
        (
            "body",
            described(optional_str("Body"), "New body; replaces the whole body."),
        ),
        (
            "tags",
            described(tags, "New tag slugs; [] removes the tags."),
        ),
        (
            "amends",
            described(
                optional_str("Amends"),
                "Id of an older note this one amends; adds amended_by on that note in the same call.",
            ),
        ),
    ];
    props.extend(root_props());
    schema(&prog::tool("edit"), json::obj(props), &["id", "author"])
}

fn supersede_schema() -> Value {
    let mut props = vec![
        ("old", str_prop("Old", None)),
        ("new", str_prop("New", None)),
    ];
    props.extend(root_props());
    schema(&prog::tool("supersede"), json::obj(props), &["old", "new"])
}

fn check_schema() -> Value {
    let mut props = vec![
        (
            "full",
            described(
                bool_prop("Full"),
                "Every problem line instead of the summary, a page at a time.",
            ),
        ),
        (
            "scope",
            described(
                str_prop("Scope", Some("")),
                "Check one folder only (e.g. m6/fx).",
            ),
        ),
        (
            "offset",
            described(
                optional_typed("Offset", "integer"),
                "With full: the next_offset of the last page.",
            ),
        ),
        (
            "limit",
            described(
                optional_typed("Limit", "integer"),
                "With full: lines per page (default 100).",
            ),
        ),
    ];
    props.extend(root_props());
    schema(&prog::tool("check"), json::obj(props), &[])
}

fn append_schema() -> Value {
    let mut props = vec![
        ("id", described(str_prop("Id", None), "The log note.")),
        (
            "heading",
            described(
                str_prop("Heading", None),
                "One line naming this entry; the date and time are added for you.",
            ),
        ),
        (
            "body",
            described(
                str_prop("Body", None),
                "The entry. Use ### for headings inside it.",
            ),
        ),
        (
            "summary",
            summary_prop(
                optional_str("Summary"),
                "Optional one-line summary when the first append creates the log.",
            ),
        ),
    ];
    props.extend(root_props());
    schema(
        &prog::tool("append"),
        json::obj(props),
        &["id", "heading", "body"],
    )
}

const CHECK: &str = "\
Find note files that are broken or are not notes (no header, unknown keys,\n\
wrong kind). Returns a short summary: counts by problem and by folder, a few\n\
examples, what to do about each, and .relatumignore lines for working folders.\n\
full: true pages through every line. Run it after editing note files by hand.\n";
