//! Field extraction from one parsed transcript record.
//!
//! Pure functions over `serde_json::Value`; `scanner` owns the file walk and
//! the database writes.

use serde_json::Value;

fn target_field(name: &str) -> Option<&'static str> {
    match name {
        "Read" | "Edit" | "Write" => Some("file_path"),
        "Glob" | "Grep" => Some("pattern"),
        "Bash" => Some("command"),
        "WebFetch" => Some("url"),
        "WebSearch" => Some("query"),
        "Task" => Some("subagent_type"),
        "Skill" => Some("skill"),
        _ => None,
    }
}

fn truncate_500(s: &str) -> String {
    // Python `s[:500]` slices by Unicode chars (Python 3 strings). Match
    // that, not byte-slice — emoji-heavy bash commands would diverge.
    s.chars().take(500).collect()
}

fn target_for(name: &str, input: &Value) -> Option<String> {
    let field = target_field(name)?;
    let v = input.get(field)?.as_str()?;
    Some(truncate_500(v))
}

pub(crate) fn usage_int(rec: &Value, key: &str) -> i64 {
    rec.get("message")
        .and_then(|m| m.get("usage"))
        .and_then(|u| u.get(key))
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
}

pub(crate) fn cache_create_int(rec: &Value, key: &str) -> i64 {
    rec.get("message")
        .and_then(|m| m.get("usage"))
        .and_then(|u| u.get("cache_creation"))
        .and_then(|c| c.get(key))
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
}

fn char_count(s: &str) -> i64 {
    // Python `len(str)` counts Unicode codepoints. Rust `s.len()` is bytes.
    // Match Python so prompt_chars is comparable across the two scanners.
    s.chars().count() as i64
}

pub(crate) fn prompt_text(rec: &Value) -> (Option<String>, Option<i64>) {
    if rec.get("type").and_then(|t| t.as_str()) != Some("user") {
        return (None, None);
    }
    let content = match rec.get("message").and_then(|m| m.get("content")) {
        Some(c) => c,
        None => return (None, None),
    };
    if let Some(s) = content.as_str() {
        // Python: `return content, len(content)` — empty string yields ("", 0).
        return (Some(s.to_string()), Some(char_count(s)));
    }
    if let Some(arr) = content.as_array() {
        // Python:
        //   parts = [b.get("text","") for b in content if b.type == "text"]
        //   text  = "".join(parts) if parts else None
        //   return text, (len(text) if text else None)
        // i.e. (None, None) when no text blocks; ("", None) when blocks join
        // to empty; (joined, len(joined)) otherwise. The `("", None)` case
        // is reproduced by tracking `had_text_block` separately.
        let mut had_text_block = false;
        let mut joined = String::new();
        for b in arr {
            if b.get("type").and_then(|t| t.as_str()) == Some("text") {
                had_text_block = true;
                if let Some(t) = b.get("text").and_then(|v| v.as_str()) {
                    joined.push_str(t);
                }
            }
        }
        if !had_text_block {
            return (None, None);
        }
        let chars = if joined.is_empty() {
            None
        } else {
            Some(char_count(&joined))
        };
        return (Some(joined), chars);
    }
    (None, None)
}

/// `(tool_name, target, use_id, result_tokens, is_error)` — minimal carrier
/// between the JSONL extraction step and the row-build step.
pub(crate) type ToolTuple = (String, Option<String>, Option<String>, Option<i64>, i64);

pub(crate) fn extract_tools(rec: &Value) -> Vec<ToolTuple> {
    let mut out = Vec::new();
    let arr = match rec
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_array())
    {
        Some(a) => a,
        None => return out,
    };
    for block in arr {
        if block.get("type").and_then(|t| t.as_str()) != Some("tool_use") {
            continue;
        }
        let name = block
            .get("name")
            .and_then(|n| n.as_str())
            .unwrap_or("unknown")
            .to_string();
        let empty = Value::Object(serde_json::Map::new());
        let input = block.get("input").unwrap_or(&empty);
        let target = target_for(&name, input);
        let use_id = block.get("id").and_then(|v| v.as_str()).map(String::from);
        out.push((name, target, use_id, None, 0));
    }
    out
}

pub(crate) fn extract_results(rec: &Value) -> Vec<ToolTuple> {
    let mut out = Vec::new();
    let arr = match rec
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_array())
    {
        Some(a) => a,
        None => return out,
    };
    for block in arr {
        if block.get("type").and_then(|t| t.as_str()) != Some("tool_result") {
            continue;
        }
        let body = block.get("content");
        let chars: i64 = match body {
            Some(v) if v.is_string() => v.as_str().map(char_count).unwrap_or(0),
            Some(v) if v.is_array() => v
                .as_array()
                .unwrap()
                .iter()
                .map(|p| {
                    p.get("text")
                        .and_then(|t| t.as_str())
                        .map(char_count)
                        .unwrap_or(0)
                })
                .sum(),
            _ => 0,
        };
        let tu = block
            .get("tool_use_id")
            .and_then(|v| v.as_str())
            .map(String::from);
        let is_error = if block
            .get("is_error")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            1
        } else {
            0
        };
        out.push((
            "_tool_result".to_string(),
            tu.clone(),
            tu,
            Some(chars / 4),
            is_error,
        ));
    }
    out
}
