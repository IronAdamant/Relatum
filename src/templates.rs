//! Built-in immutable DomainPack templates for `relatum new --template <name>`
//! and MCP `relatum_new { template: ... }`.
//!
//! Each built-in pack is universal (`tier: 2` Core Engineering), locked
//! (`immutable: true`), structured with demand-paged H2 (`## `) sections for
//! `<id>#<slug>` retrieval, and verified cleanroom-safe with zero repo-local
//! paths or word-budget warnings.

use crate::cleanroom::Tier;
use crate::error::{NoteError, NoteResult};
use crate::ops::{NewNote, TagsIn};

/// Definition of a built-in DomainPack template shipped inside the binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DomainPackTemplate {
    pub name: &'static str,
    pub default_id: &'static str,
    pub kind: &'static str,
    pub tier: u8,
    pub immutable: bool,
    pub summary: &'static str,
    pub author: &'static str,
    pub tags: &'static [&'static str],
    pub body: &'static str,
}

/// Optional caller overrides when instantiating a built-in template.
#[derive(Debug, Default)]
pub struct TemplateOverrides {
    pub id: Option<String>,
    pub kind: Option<String>,
    pub summary: Option<String>,
    pub body: Option<String>,
    pub author: Option<String>,
    pub tags: Option<TagsIn>,
    pub tier: Option<u8>,
    pub supersedes: Option<String>,
    pub amends: Option<String>,
}

const RATTLE_VERIFICATION_BODY: &str = "\
## spec-before-impl

Write or lock the specification/contract (`specs/`, `#[requires]`, `#[ensures]`,
invariants) *before* writing implementation code. Implementation diffs without a
pre-existing or separately ratified spec commit fail review.

## auto-tactics-first

Invoke automated verification backends (typecheckers, linters, sanitizers, SMT
auto-tactics, property/mutation runners) before writing manual proof lemmas or
custom workarounds.

## never-weaken-contract

Never delete, loosen, or add escape hatches to a specification, postcondition,
or assertion to make a build pass. If a contract is genuinely wrong, halt and
escalate to the operator with primary-source proof (and require an out-of-band
signed unlock).

## fix-code-not-proof

When a verification goal or test fails, treat the implementation (`src/`) as
guilty until proven otherwise. Modifying a proof harness, test fixture, or
solver config to silence a failure is a blocking `P0` defect.";

const CORE_ENGINEERING_BODY: &str = "\
## measure-before-cap

Never invent or shrink any numeric limit, budget, cache size, thread/pool count,
or buffer cap relative to upstream without a live measured ceiling (preserving
genuine hardware/protocol/DoS/SLO bounds backed by primary measurement or spec)
so arbitrary caps never mask underlying stalls or leaks.

## explicit-first-resolution

Resolve interfaces, bindings, schemas, symbols, layouts, and configs via
explicit declarations, formal grammars/ASTs, typed schemas, or machine-readable
manifests first; treat heuristics strictly as an explicitly justified last
resort and fail closed on unknown inputs.

## chestertons-fence

Before removing or refactoring any existing lock guard, bounds check, struct
pad, or defensive check in brownfield code, reconstruct its provenance via
`git --no-optional-locks log -S` and `git --no-optional-locks blame`.

## anti-goodhart-semantic-splitting

Omit arbitrary numeric surface quotas (word ceilings, mandatory lesson counts,
artificial column-golfing quotas) in linters/specs; split oversized modules
semantically by cohesion rather than minifying or golfing identifiers.";

/// All built-in immutable DomainPack templates.
pub const BUILTIN_TEMPLATES: &[DomainPackTemplate] = &[
    DomainPackTemplate {
        name: "rattle-verification",
        default_id: "_shared/rattle-verification-laws",
        kind: "constraint",
        tier: Tier::CoreEngineering as u8,
        immutable: true,
        summary: "Rattle anti-gaming verification laws: spec-before-impl, auto-tactics-first, never-weaken-contract, fix-code-not-proof.",
        author: "relatum",
        tags: &["rattle", "verification", "domain-pack"],
        body: RATTLE_VERIFICATION_BODY,
    },
    DomainPackTemplate {
        name: "core-engineering",
        default_id: "_shared/core-engineering-laws",
        kind: "constraint",
        tier: Tier::CoreEngineering as u8,
        immutable: true,
        summary: "Universal core engineering laws: measure-before-cap, explicit-first-resolution, chestertons-fence, anti-goodhart-semantic-splitting.",
        author: "relatum",
        tags: &["engineering", "laws", "domain-pack"],
        body: CORE_ENGINEERING_BODY,
    },
];

/// Look up a built-in template by canonical name.
pub fn find(name: &str) -> Option<&'static DomainPackTemplate> {
    let key = name.trim();
    BUILTIN_TEMPLATES.iter().find(|tpl| tpl.name == key)
}

/// Comma-separated list of built-in template names for error and help text.
pub fn names_joined() -> String {
    BUILTIN_TEMPLATES
        .iter()
        .map(|tpl| tpl.name)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Build a `NewNote` from a built-in DomainPack template plus optional overrides.
pub fn instantiate(name: &str, overrides: TemplateOverrides) -> NoteResult<NewNote> {
    let tpl = find(name).ok_or_else(|| {
        NoteError::new(format!(
            "unknown template '{}'; available templates: {}",
            name.trim(),
            names_joined()
        ))
    })?;
    let tier = match overrides.tier {
        Some(t) => {
            Tier::from_u8(t)
                .ok_or_else(|| NoteError::new(crate::cleanroom::invalid_tier_message()))?;
            t
        }
        None => tpl.tier,
    };
    let id = overrides
        .id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| tpl.default_id.to_string());
    let kind = overrides
        .kind
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| tpl.kind.to_string());
    let summary = overrides
        .summary
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| tpl.summary.to_string());
    let body = overrides
        .body
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| tpl.body.to_string());
    let author = overrides
        .author
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| tpl.author.to_string());
    let tags = overrides
        .tags
        .unwrap_or_else(|| TagsIn::List(tpl.tags.iter().map(|t| (*t).to_string()).collect()));

    Ok(NewNote {
        id,
        kind,
        summary,
        body,
        author: Some(author),
        tags: Some(tags),
        supersedes: overrides.supersedes.filter(|s| !s.trim().is_empty()),
        amends: overrides.amends.filter(|s| !s.trim().is_empty()),
        tier: Some(tier),
        immutable: tpl.immutable,
    })
}

/// Convert CLI `NewArgs` (single note or `--template`) into an `ops::NewNote`.
pub fn from_cli_new(
    args: crate::cli_parse::NewArgs,
    stdin: &str,
    stdin_is_tty: bool,
) -> NoteResult<NewNote> {
    match args.template {
        Some(tpl) => instantiate(
            &tpl,
            TemplateOverrides {
                id: (!args.id.is_empty()).then_some(args.id),
                kind: (!args.kind.is_empty()).then_some(args.kind),
                summary: (!args.summary.is_empty()).then_some(args.summary),
                body: args.body,
                author: args.author,
                tags: args.tags.map(TagsIn::Csv),
                tier: args.tier,
                supersedes: args.supersedes,
                amends: args.amends,
            },
        ),
        None => Ok(NewNote {
            id: args.id,
            kind: args.kind,
            summary: args.summary,
            body: args.body.unwrap_or_else(|| {
                if stdin_is_tty {
                    String::new()
                } else {
                    stdin.to_string()
                }
            }),
            author: args.author,
            tags: args.tags.map(TagsIn::Csv),
            supersedes: args.supersedes.filter(|old| !old.is_empty()),
            amends: args.amends.filter(|old| !old.is_empty()),
            tier: args.tier,
            immutable: false,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanroom::check_note_tier_and_cleanroom;
    use crate::grammar::{SUMMARY_MAX, WORD_BUDGET};
    use crate::lint_rules::MAX_PROSE_LINE_CHARS;
    use crate::meta::{self, MetaVal, Note};
    use crate::section;
    use std::path::Path;

    #[test]
    fn builtin_templates_have_exact_sections_and_zero_lint_issues() {
        let expected: &[(&str, &str, &[&str])] = &[
            (
                "rattle-verification",
                "_shared/rattle-verification-laws",
                &[
                    "spec-before-impl",
                    "auto-tactics-first",
                    "never-weaken-contract",
                    "fix-code-not-proof",
                ],
            ),
            (
                "core-engineering",
                "_shared/core-engineering-laws",
                &[
                    "measure-before-cap",
                    "explicit-first-resolution",
                    "chestertons-fence",
                    "anti-goodhart-semantic-splitting",
                ],
            ),
        ];

        let root = Path::new("/workspace/specula-app/.swarmnotes");
        for &(name, want_id, want_slugs) in expected {
            let tpl = find(name).expect("template exists");
            assert_eq!(tpl.default_id, want_id);
            assert_eq!(tpl.tier, 2);
            assert!(tpl.immutable);
            assert!(tpl.summary.chars().count() <= SUMMARY_MAX);
            assert!(crate::grammar::py_words(tpl.body) <= WORD_BUDGET);
            for line in tpl.body.lines() {
                assert!(line.chars().count() <= MAX_PROSE_LINE_CHARS, "{line}");
            }

            let slugs: Vec<String> = section::parse_sections(tpl.body)
                .into_iter()
                .map(|s| s.slug)
                .collect();
            assert_eq!(slugs, want_slugs, "{name}");

            let note = Note {
                fields: vec![
                    ("kind".into(), MetaVal::Str(tpl.kind.into())),
                    ("summary".into(), MetaVal::Str(tpl.summary.into())),
                    ("author".into(), MetaVal::Str(tpl.author.into())),
                    ("updated".into(), MetaVal::Str("2026-12-25".into())),
                    ("tier".into(), MetaVal::Str(tpl.tier.to_string())),
                    ("immutable".into(), MetaVal::Str("true".into())),
                ],
                body: tpl.body.to_string(),
                header: None,
            };
            let rendered = meta::render(&note);
            let mut leaks = Vec::new();
            check_note_tier_and_cleanroom(root, &note, &rendered, &mut |_, cls, msg| {
                leaks.push(format!("{cls}: {msg}"));
            });
            assert!(leaks.is_empty(), "{name}: {leaks:?}");
        }
        assert!(instantiate("nonexistent", TemplateOverrides::default()).is_err());
    }
}
