//! Compact-by-default output shaping backed by `crate::velum::compact`.
//!
//! Keeps default CLI and MCP payloads inside inline host context budgets
//! (`<= 3584` bytes for list/search/text outputs, `<= 4096` bytes for `get`)
//! while leaving small responses byte-for-byte unchanged and allowing full
//! unclipped output via `verbose: true` / `--verbose`.

use crate::json::{self, Value};
use crate::velum::compact::{self, CompactConfig};
use crate::velum::json::JsonValue;

/// Default compact ceiling (3.5 KiB) for list, search, and CLI text outputs.
pub const DEFAULT_LIST_MAX_BYTES: usize = 3584;
/// Default compact ceiling (4 KiB) for `get` responses.
pub const DEFAULT_GET_MAX_BYTES: usize = 4096;

/// Hint attached to truncated MCP payloads.
pub const MCP_VERBOSE_HINT: &str = "Pass verbose: true for full output.";
/// Hint attached to truncated CLI payloads.
pub const CLI_VERBOSE_HINT: &str = "Pass --verbose for full output.";

/// Convert Relatum's `crate::json::Value` into `velum::json::JsonValue`.
pub fn to_velum_json(value: &Value) -> JsonValue {
    match value {
        Value::Null => JsonValue::Null,
        Value::Bool(b) => JsonValue::Bool(*b),
        Value::Number(raw) => {
            if let Ok(i) = raw.parse::<i64>() {
                JsonValue::Int(i)
            } else if let Ok(f) = raw.parse::<f64>() {
                JsonValue::Float(f)
            } else {
                JsonValue::Str(raw.clone())
            }
        }
        Value::String(s) => JsonValue::Str(s.clone()),
        Value::Array(items) => JsonValue::Array(items.iter().map(to_velum_json).collect()),
        Value::Object(pairs) => JsonValue::Object(
            pairs
                .iter()
                .map(|(k, v)| (k.clone(), to_velum_json(v)))
                .collect(),
        ),
    }
}

/// Convert `velum::json::JsonValue` back into Relatum's `crate::json::Value`.
pub fn from_velum_json(value: JsonValue) -> Value {
    match value {
        JsonValue::Null => Value::Null,
        JsonValue::Bool(b) => Value::Bool(b),
        JsonValue::Int(i) => Value::Number(i.to_string()),
        JsonValue::Float(f) => Value::Number(format!("{f}")),
        JsonValue::Str(s) => Value::String(s),
        JsonValue::Array(items) => Value::Array(items.into_iter().map(from_velum_json).collect()),
        JsonValue::Object(pairs) => Value::Object(
            pairs
                .into_iter()
                .map(|(k, v)| (k, from_velum_json(v)))
                .collect(),
        ),
    }
}

/// Shape plain CLI text output to fit within `max_bytes` unless `verbose` is set.
pub fn shape_text(text: &str, max_bytes: usize, verbose: bool, hint: &str) -> String {
    if verbose || text.len() <= max_bytes {
        return text.to_string();
    }
    let body_budget = max_bytes.saturating_sub(1);
    let config = CompactConfig::compact(body_budget).with_hint(hint);
    let mut shaped = compact::shape_text(text, &config).text;
    if !shaped.is_empty() && !shaped.ends_with('\n') && shaped.len() < max_bytes {
        shaped.push('\n');
    }
    shaped
}

/// Shape a JSON list envelope (`items_key` + `base_fields`) strictly within
/// `max_bytes` unless `verbose` is set. Responses already within `max_bytes`
/// are returned unchanged with zero added metadata fields.
pub fn shape_json_list(
    base_fields: Vec<(&str, Value)>,
    items_key: &str,
    items: Vec<Value>,
    max_bytes: usize,
    verbose: bool,
    hint: &str,
) -> Value {
    let mut full_pairs: Vec<(String, Value)> = Vec::with_capacity(base_fields.len() + 1);
    let mut inserted_items = false;
    // Place `items_key` first when base_fields has no leading discriminator like `query`.
    let has_leading_query = base_fields.first().is_some_and(|(k, _)| *k == "query");
    if !has_leading_query {
        full_pairs.push((items_key.to_string(), Value::Array(items.clone())));
        inserted_items = true;
    }
    for (k, v) in &base_fields {
        full_pairs.push(((*k).to_string(), v.clone()));
    }
    if !inserted_items {
        full_pairs.insert(1, (items_key.to_string(), Value::Array(items.clone())));
    }
    let full = Value::Object(full_pairs);
    if verbose || json::write_compact(&full).len() <= max_bytes {
        return full;
    }

    let v_base: Vec<(&str, JsonValue)> = base_fields
        .iter()
        .map(|(k, v)| (*k, to_velum_json(v)))
        .collect();
    let v_items: Vec<JsonValue> = items.iter().map(to_velum_json).collect();
    let config = CompactConfig::compact(max_bytes).with_hint(hint);
    let shaped = compact::shape_json_items(v_base, items_key, v_items, &config);
    from_velum_json(shaped.value)
}

/// Shape a `relatum_get` JSON response to stay strictly `<= max_bytes` unless
/// `verbose` is set. Preserves small responses unchanged; when oversized,
/// trims long note `body` fields UTF-8-safely first before falling back to
/// `velum::compact::shape_json_object` so single huge notes retain metadata
/// and a body prefix rather than disappearing from `notes`.
pub fn shape_json_get(mut value: Value, max_bytes: usize, verbose: bool, hint: &str) -> Value {
    if verbose || json::write_compact(&value).len() <= max_bytes {
        return value;
    }

    let mut omitted_bytes = 0usize;
    if let Value::Object(pairs) = &mut value {
        let note_count = pairs
            .iter()
            .find(|(k, _)| k == "notes")
            .and_then(|(_, v)| v.as_array())
            .map(<[Value]>::len)
            .unwrap_or(0);
        if note_count > 0 {
            // Reserve space for envelope metadata, escaping overhead, and per-note headers.
            let target_body_bytes = max_bytes
                .saturating_sub(512)
                .checked_div(note_count)
                .unwrap_or(256)
                .max(64);
            if let Some((_, Value::Array(notes))) = pairs.iter_mut().find(|(k, _)| k == "notes") {
                for note in notes.iter_mut() {
                    if let Value::Object(fields) = note {
                        let mut cut = false;
                        if let Some((_, Value::String(body))) =
                            fields.iter_mut().find(|(k, _)| k == "body")
                        {
                            if body.len() > target_body_bytes {
                                let kept = compact::truncate_utf8(body, target_body_bytes);
                                omitted_bytes += body.len().saturating_sub(kept.len());
                                *body = format!("{kept}...");
                                cut = true;
                            }
                        }
                        if cut && !fields.iter().any(|(k, _)| k == "truncated") {
                            fields.push(("truncated".to_string(), Value::Bool(true)));
                        }
                    }
                }
            }
            if omitted_bytes > 0 {
                set_obj_key(
                    pairs,
                    "truncated_count",
                    Value::Number(omitted_bytes.to_string()),
                );
                set_obj_key(pairs, "verbose_hint", json::s(hint));
            }
        }
    }

    if json::write_compact(&value).len() <= max_bytes {
        return value;
    }

    let config = CompactConfig::compact(max_bytes).with_hint(hint);
    let shaped = compact::shape_json_object(to_velum_json(&value), &config);
    from_velum_json(shaped.value)
}

/// Shape `search::format_json` output using `shape_json_list` so `--json`
/// respects the compact default budget unless `verbose` is set.
pub fn shape_search_json(raw: Value, max_bytes: usize, verbose: bool, hint: &str) -> Value {
    let Value::Object(pairs) = raw else {
        return raw;
    };
    let mut base = Vec::new();
    let mut items = Vec::new();
    for (k, v) in pairs {
        if k == "matches" {
            if let Value::Array(arr) = v {
                items = arr;
            }
        } else if k == "query" {
            base.push(("query", v));
        } else if k == "more" {
            base.push(("more", v));
        }
    }
    shape_json_list(base, "matches", items, max_bytes, verbose, hint)
}

fn set_obj_key(pairs: &mut Vec<(String, Value)>, key: &str, val: Value) {
    if let Some((_, slot)) = pairs.iter_mut().find(|(k, _)| k == key) {
        *slot = val;
    } else {
        pairs.push((key.to_string(), val));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_outputs_are_untouched_and_large_outputs_are_bounded() {
        let small = shape_json_list(
            vec![],
            "notes",
            vec![json::obj(vec![("id", json::s("a/b"))])],
            DEFAULT_LIST_MAX_BYTES,
            false,
            MCP_VERBOSE_HINT,
        );
        assert_eq!(json::write_compact(&small), r#"{"notes":[{"id":"a/b"}]}"#);
        assert!(small.get("truncated_count").is_none());

        let many: Vec<Value> = (0..120)
            .map(|i| {
                json::obj(vec![
                    ("id", json::s(&format!("scope/note-{i:03}"))),
                    ("kind", json::s("finding")),
                    (
                        "summary",
                        json::s("Detailed summary text with \"quotes\" and\nnewlines."),
                    ),
                ])
            })
            .collect();
        let compact = shape_json_list(
            vec![],
            "notes",
            many.clone(),
            DEFAULT_LIST_MAX_BYTES,
            false,
            MCP_VERBOSE_HINT,
        );
        let compact_ser = json::write_compact(&compact);
        assert!(
            compact_ser.len() <= DEFAULT_LIST_MAX_BYTES,
            "len={}",
            compact_ser.len()
        );
        assert!(compact.get("truncated_count").is_some());
        assert_eq!(
            compact.get("verbose_hint").and_then(Value::as_str),
            Some(MCP_VERBOSE_HINT)
        );

        let full = shape_json_list(
            vec![],
            "notes",
            many,
            DEFAULT_LIST_MAX_BYTES,
            true,
            MCP_VERBOSE_HINT,
        );
        assert_eq!(
            full.get("notes").and_then(Value::as_array).unwrap().len(),
            120
        );
        assert!(full.get("truncated_count").is_none());
    }

    #[test]
    fn get_shaper_trims_huge_utf8_body_and_respects_hard_ceiling() {
        let huge_body = "🦀\n\"escaped\" body text ".repeat(400);
        let payload = json::obj(vec![
            (
                "notes",
                json::arr(vec![json::obj(vec![
                    ("id", json::s("m1/huge")),
                    ("kind", json::s("context")),
                    ("summary", json::s("Huge note")),
                    ("body", json::s(&huge_body)),
                ])]),
            ),
            ("errors", json::arr(vec![])),
        ]);
        let shaped = shape_json_get(payload.clone(), 2048, false, MCP_VERBOSE_HINT);
        let ser = json::write_compact(&shaped);
        assert!(ser.len() <= 2048, "len={}", ser.len());
        assert!(shaped.get("truncated_count").is_some());
        assert_eq!(
            shaped.get("verbose_hint").and_then(Value::as_str),
            Some(MCP_VERBOSE_HINT)
        );

        let verbose = shape_json_get(payload, 2048, true, MCP_VERBOSE_HINT);
        assert!(json::write_compact(&verbose).len() > 2048);
        assert!(verbose.get("truncated_count").is_none());
    }
}
