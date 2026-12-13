//! Store-wide note search for CLI `relatum search`.
//!
//! Searches note IDs, summaries, tags, routing metadata (`use_for`,
//! `do_not_use_for`, `route_to`), and bodies across both repo-tracked
//! `_shared/` and `$SWARMNOTES_DIR` stores without creating any files (`#153`).

use crate::error::{NoteError, NoteResult};
use crate::grammar::{self, KINDS};
use crate::json::{self, Value};
use crate::lint_rules::body_line_offset;
use crate::meta::{self, MetaVal};
use crate::section;
use crate::store;
use std::path::Path;

#[derive(Debug, Clone, Default)]
pub struct SearchQuery {
    pub query: String,
    pub scope: String,
    pub kind: Option<String>,
    pub tag: Option<String>,
    pub include_superseded: bool,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchMatch {
    pub id: String,
    pub kind: String,
    pub summary: String,
    pub status: String,
    pub section: Option<String>,
    pub line: Option<usize>,
    pub snippet: String,
    rank: u8,
}

#[derive(Debug, Clone)]
pub struct SearchResult {
    pub matches: Vec<SearchMatch>,
    pub more: usize,
}

/// Search notes under `root` matching all whitespace-separated query terms
/// (case-insensitive), ranking exact phrase / metadata hits ahead of body hits.
pub fn search_notes(root: &Path, query: &SearchQuery) -> NoteResult<SearchResult> {
    let trimmed = query.query.trim();
    if trimmed.is_empty() {
        return Err(NoteError::new("empty search query"));
    }
    if let Some(kind) = query.kind.as_deref() {
        if !KINDS.contains(&kind) {
            return Err(NoteError::new(format!(
                "kind must be one of: {}",
                grammar::joined(KINDS)
            )));
        }
    }
    if let Some(tag) = query.tag.as_deref() {
        if !grammar::valid_tag(tag) {
            return Err(NoteError::new(format!("invalid tag: {tag}")));
        }
    }
    if query.limit == Some(0) {
        return Err(NoteError::new("limit must be at least 1"));
    }

    let phrase = trimmed.to_lowercase();
    let terms: Vec<String> = phrase.split_whitespace().map(str::to_string).collect();
    let found = store::walk_notes(root, query.scope.trim_matches('/'), false)?;
    let paths: Vec<&Path> = found.iter().map(|entry| entry.path.as_path()).collect();
    let texts = meta::read_note_texts(&paths);

    let mut matches = Vec::new();
    for (entry, text) in found.iter().zip(texts) {
        let Ok(text) = text else { continue };
        let note = meta::parse(&text);
        let status = note.get_str("status").unwrap_or("active").to_string();
        if status == "superseded" && !query.include_superseded {
            continue;
        }
        if let Some(kind) = query.kind.as_deref() {
            if note.get_str("kind") != Some(kind) {
                continue;
            }
        }
        if let Some(tag) = query.tag.as_deref() {
            match note.get("tags") {
                Some(MetaVal::List(tags)) if tags.iter().any(|item| item == tag) => {}
                _ => continue,
            }
        }

        let summary = note.summary().to_string();
        let meta_hay = metadata_haystack(&entry.id, &summary, &note);
        let body_lc = note.body.to_lowercase();
        let all_in_meta = terms.iter().all(|t| meta_hay.contains(t.as_str()));
        let all_combined = all_in_meta
            || terms
                .iter()
                .all(|t| meta_hay.contains(t.as_str()) || body_lc.contains(t.as_str()));
        if !all_combined {
            continue;
        }

        let (line, section_slug, snippet, body_phrase_hit) =
            best_body_hit(&text, &note.body, &phrase, &terms, &summary);
        let rank = if meta_hay.contains(&phrase) {
            0
        } else if all_in_meta {
            1
        } else if body_phrase_hit {
            2
        } else {
            3
        };

        matches.push(SearchMatch {
            id: entry.id.clone(),
            kind: note.get_str("kind").unwrap_or("?").to_string(),
            summary,
            status,
            section: section_slug,
            line,
            snippet,
            rank,
        });
    }

    matches.sort_by(|a, b| a.rank.cmp(&b.rank).then_with(|| a.id.cmp(&b.id)));
    let mut more = 0;
    if let Some(limit) = query.limit {
        more = matches.len().saturating_sub(limit);
        matches.truncate(limit);
    }
    Ok(SearchResult { matches, more })
}

fn metadata_haystack(id: &str, summary: &str, note: &meta::Note) -> String {
    let mut parts = vec![id.to_lowercase(), summary.to_lowercase()];
    if let Some(MetaVal::List(tags)) = note.get("tags") {
        for tag in tags {
            parts.push(tag.to_lowercase());
        }
    }
    for key in ["use_for", "do_not_use_for", "route_to"] {
        if let Some(vals) = note.list_field(key) {
            for val in vals {
                parts.push(val.to_lowercase());
            }
        }
    }
    parts.join("\n")
}

fn best_body_hit(
    full_text: &str,
    body: &str,
    phrase: &str,
    terms: &[String],
    summary: &str,
) -> (Option<usize>, Option<String>, String, bool) {
    let offset = body_line_offset(full_text);
    let mut best: Option<(usize, usize, String, bool)> = None;
    for (idx, raw_line) in body.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let lc = line.to_lowercase();
        let phrase_hit = lc.contains(phrase);
        let hit_count = terms.iter().filter(|t| lc.contains(t.as_str())).count();
        if hit_count == 0 {
            continue;
        }
        let better = match &best {
            None => true,
            Some((_, prev_hits, _, prev_phrase)) => {
                (phrase_hit && !*prev_phrase)
                    || (phrase_hit == *prev_phrase && hit_count > *prev_hits)
            }
        };
        if better {
            best = Some((idx + 1, hit_count, meta::clip(line, 120), phrase_hit));
        }
    }
    match best {
        Some((body_line, _, snippet, phrase_hit)) => {
            let slug = section::slug_at_line(body, body_line);
            (Some(offset + body_line), slug, snippet, phrase_hit)
        }
        None => (None, None, meta::clip(summary, 120), false),
    }
}

pub fn format_text(result: &SearchResult) -> String {
    let mut out = String::new();
    for item in &result.matches {
        let anchor = item
            .section
            .as_deref()
            .map(|slug| format!("#{slug}"))
            .unwrap_or_default();
        out.push_str(&format!(
            "{}{anchor}  ({})  {}\n",
            item.id, item.kind, item.summary
        ));
        if let Some(line) = item.line {
            out.push_str(&format!("  line {line}: {}\n", item.snippet));
        }
    }
    if result.more > 0 {
        out.push_str(&format!(
            "... {} more (raise --limit or narrow --scope)\n",
            result.more
        ));
    }
    out
}

pub fn format_json(query: &str, result: &SearchResult) -> Value {
    let items: Vec<Value> = result
        .matches
        .iter()
        .map(|item| {
            let mut pairs = vec![
                ("id", json::s(&item.id)),
                ("kind", json::s(&item.kind)),
                ("summary", json::s(&item.summary)),
                ("status", json::s(&item.status)),
            ];
            if let Some(sec) = &item.section {
                pairs.push(("section", json::s(sec)));
            }
            if let Some(line) = item.line {
                pairs.push(("line", Value::Number(line.to_string())));
            }
            pairs.push(("snippet", json::s(&item.snippet)));
            json::obj(pairs)
        })
        .collect();
    let mut top = vec![("query", json::s(query)), ("matches", json::arr(items))];
    if result.more > 0 {
        top.push(("more", Value::Number(result.more.to_string())));
    }
    json::obj(top)
}
