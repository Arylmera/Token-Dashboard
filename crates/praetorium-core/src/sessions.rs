use serde::Serialize;
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMeta {
    pub id: String,
    pub mtime_ms: u64,
    pub title: String,
    pub size_bytes: u64,
    pub location: String,    // real cwd (from transcript) or decoded folder name
    pub project_dir: String, // absolute path of the containing project folder
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Turn {
    pub role: String,
    pub text: String,
    pub ts: String,
}

/// Flatten a transcript line's message into displayable text, or None if it's
/// not a real conversational turn.
pub fn line_to_turn(line: &str) -> Option<Turn> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let ty = v.get("type")?.as_str()?;
    if ty != "user" && ty != "assistant" {
        return None;
    }
    if v.get("isMeta").and_then(|b| b.as_bool()).unwrap_or(false) {
        return None;
    }
    // Drop synthetic / API-error lines (e.g. rate-limit notices) — not real turns.
    if v.get("isApiErrorMessage")
        .and_then(|b| b.as_bool())
        .unwrap_or(false)
    {
        return None;
    }
    let msg = v.get("message")?;
    if msg.get("model").and_then(|m| m.as_str()) == Some("<synthetic>") {
        return None;
    }
    let role = msg.get("role")?.as_str()?.to_string();
    let ts = v
        .get("timestamp")
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .to_string();
    let content = msg.get("content")?;
    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => {
            let parts: Vec<String> = blocks
                .iter()
                .filter_map(|b| {
                    match b.get("type").and_then(|t| t.as_str()) {
                        Some("text") => b
                            .get("text")
                            .and_then(|t| t.as_str())
                            .map(|s| s.to_string()),
                        Some("tool_use") => {
                            let name = b.get("name").and_then(|n| n.as_str()).unwrap_or("tool");
                            // Subagent spawns render as their own named branch; skip the
                            // redundant "[Agent]" placeholder here.
                            if name == "Agent" || name == "Task" {
                                return None;
                            }
                            let fp = b
                                .get("input")
                                .and_then(|i| i.get("file_path"))
                                .and_then(|s| s.as_str());
                            Some(match fp {
                                Some(p) => format!("[{name} {p}]"),
                                None => format!("[{name}]"),
                            })
                        }
                        _ => None, // drop tool_result bulk
                    }
                })
                .collect();
            parts.join("\n")
        }
        _ => return None,
    };
    let text = text.trim().to_string();
    if text.is_empty() {
        return None;
    }
    if text.contains("local-command-caveat") || text.starts_with("<command-") {
        return None;
    }
    Some(Turn { role, text, ts })
}

/// Parse a session jsonl file into displayable turns (sync, std only).
pub fn read_session_sync(path: &Path) -> Result<Vec<Turn>, String> {
    let raw = std::fs::read_to_string(path).map_err(|e| format!("read failed: {e}"))?;
    Ok(raw.lines().filter_map(line_to_turn).collect())
}

fn line_cwd(line: &str) -> Option<String> {
    let v = serde_json::from_str::<Value>(line.trim()).ok()?;
    Some(v.get("cwd")?.as_str()?.to_string())
}

/// First `"cwd"` string field found scanning transcript lines.
pub fn first_cwd(raw: &str) -> Option<String> {
    raw.lines().find_map(line_cwd)
}

/// Title (start of the first turn) and `cwd` of a transcript. Reads only until
/// both are known: the listing covers every session ever recorded, which is
/// gigabytes on a long history, and both sit in the first lines.
fn title_and_cwd(path: &Path) -> (Option<String>, Option<String>) {
    let (mut title, mut cwd) = (None, None);
    let Ok(file) = std::fs::File::open(path) else {
        return (title, cwd);
    };
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        if title.is_none() {
            title = line_to_turn(&line).map(|t| t.text.chars().take(80).collect());
        }
        if cwd.is_none() {
            cwd = line_cwd(&line);
        }
        if title.is_some() && cwd.is_some() {
            break;
        }
    }
    (title, cwd)
}

/// Best-effort reverse of Claude Code's project-dir encoding. The encoding is
/// lossy (every separator becomes `-`), so this only runs as a fallback when no
/// transcript line carries a `cwd`. Heuristic: a leading single drive letter
/// followed by `--` becomes `X:\`, remaining single `-` become `\`.
pub fn decode_project_name(name: &str) -> String {
    let mut out = String::new();
    let bytes = name.as_bytes();
    // Drive prefix: "C--" => "C:\"
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b'-' && bytes[2] == b'-' {
        out.push(bytes[0] as char);
        out.push(':');
        out.push('\\');
        out.push_str(&name[3..].replace('-', "\\"));
    } else {
        out.push_str(&name.replace('-', "\\"));
    }
    out
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

/// Top-level session logs of one project folder (ignores the subagents/
/// subdir). `fallback` is the location of a session that records no `cwd`.
fn sessions_in(project_dir: &Path, fallback: &str) -> std::io::Result<Vec<SessionMeta>> {
    let project_dir_str = project_dir.to_string_lossy().to_string();
    let mut out = vec![];
    for entry in std::fs::read_dir(project_dir)?.flatten() {
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let (title, cwd) = title_and_cwd(&path);
        out.push(SessionMeta {
            title: title.unwrap_or_else(|| id.clone()),
            id,
            mtime_ms,
            size_bytes: meta.len(),
            location: cwd.unwrap_or_else(|| fallback.to_string()),
            project_dir: project_dir_str.clone(),
        });
    }
    Ok(out)
}

fn newest_first(mut sessions: Vec<SessionMeta>) -> Vec<SessionMeta> {
    sessions.sort_by_key(|s| std::cmp::Reverse(s.mtime_ms));
    sessions
}

/// List the session logs of one project folder, newest first.
pub fn list_sessions(project_dir: &Path) -> Result<Vec<SessionMeta>, String> {
    sessions_in(project_dir, &project_dir.to_string_lossy())
        .map(newest_first)
        .map_err(|e| format!("read dir failed: {e}"))
}

/// Scan ~/.claude/projects/*/ and return every top-level session.
pub fn list_all_sessions() -> Result<Vec<SessionMeta>, String> {
    let mut root = home_dir().ok_or("no home dir")?;
    root.push(".claude");
    root.push("projects");
    let projects = std::fs::read_dir(&root).map_err(|e| format!("read projects failed: {e}"))?;
    let mut out = vec![];
    for proj in projects.flatten() {
        let path = proj.path();
        if !path.is_dir() {
            continue;
        }
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        out.extend(sessions_in(&path, &decode_project_name(name)).unwrap_or_default());
    }
    Ok(newest_first(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_cwd_reads_the_cwd_field_from_the_first_line_that_has_one() {
        let raw =
            "{\"type\":\"summary\"}\n{\"type\":\"user\",\"cwd\":\"C:/work/proj\",\"message\":{}}\n";
        assert_eq!(first_cwd(raw).as_deref(), Some("C:/work/proj"));
    }

    #[test]
    fn first_cwd_is_none_when_absent() {
        assert_eq!(first_cwd("{\"type\":\"user\"}\n"), None);
    }

    #[test]
    fn decode_project_name_turns_dashes_back_into_a_path() {
        assert_eq!(
            decode_project_name("C--Users-guill-git-Terra"),
            "C:\\Users\\guill\\git\\Terra"
        );
    }
}
