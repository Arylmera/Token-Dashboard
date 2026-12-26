//! JSONL transcript walker + parser.
//!
//! Direct port of `token_dashboard/scanner.py`. Semantics that *must* hold:
//!
//! - `(session_id, message_id)` is the dedup key, not `uuid` (CLAUDE.md).
//! - High-water mark is the byte offset of the *last fully-parsed* line, so
//!   a partial line mid-flush is retried on the next scan.
//! - `INSERT OR REPLACE` on `messages` by `uuid`; a `tool_calls` row is cleared
//!   by `(message_uuid, use_id)` before reinsert so rescans are idempotent.
//! - An answer is written one content block per line: the kept line inherits
//!   the tool calls of the lines it replaces.
//! - A file is ingested in transactions of [`BATCH_ROWS`] records, each
//!   committing its rows together with the offset they reach.
//! - A file that cannot be read is skipped and reported in
//!   [`ScanStats::unread`]; its mark stays. A database error stops the scan.

use std::collections::{BTreeSet, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{
    named_params, params, Connection, OptionalExtension, Transaction, TransactionBehavior,
};
use serde_json::Value;
use walkdir::WalkDir;

use crate::record::{cache_create_int, extract_results, extract_tools, prompt_text, usage_int};

/// Records per transaction. One commit per statement capped catch-up at ~330
/// records/s and grew the WAL to gigabytes; one per file would hold the write
/// lock for seconds on a 300 MB transcript, stalling settings writes.
const BATCH_ROWS: u64 = 2_000;

const INSERT_MSG: &str = r#"
INSERT OR REPLACE INTO messages (
  uuid, parent_uuid, session_id, project_slug, cwd, git_branch, cc_version, entrypoint,
  type, is_sidechain, agent_id, timestamp, model, stop_reason, prompt_id, message_id,
  input_tokens, output_tokens, cache_read_tokens, cache_create_5m_tokens, cache_create_1h_tokens,
  prompt_text, prompt_chars, tool_calls_json
) VALUES (
  :uuid, :parent_uuid, :session_id, :project_slug, :cwd, :git_branch, :cc_version, :entrypoint,
  :type, :is_sidechain, :agent_id, :timestamp, :model, :stop_reason, :prompt_id, :message_id,
  :input_tokens, :output_tokens, :cache_read_tokens, :cache_create_5m_tokens, :cache_create_1h_tokens,
  :prompt_text, :prompt_chars, :tool_calls_json
)
"#;

const INSERT_TOOL: &str = r#"
INSERT INTO tool_calls (
  message_uuid, session_id, project_slug, tool_name, target, use_id, result_tokens, is_error, timestamp
) VALUES (
  :message_uuid, :session_id, :project_slug, :tool_name, :target, :use_id, :result_tokens, :is_error, :timestamp
)
"#;

const DELETE_UNNAMED_TOOLS: &str = "DELETE FROM tool_calls WHERE message_uuid=? AND use_id IS NULL";
const DELETE_TOOL: &str = "DELETE FROM tool_calls WHERE message_uuid=? AND use_id=?";

/// The stored line of an answer that is later than the given one.
const LATER_LINE: &str = "SELECT uuid, project_slug FROM messages \
    WHERE session_id = ?1 AND message_id = ?2 AND uuid != ?3 \
      AND (timestamp, output_tokens) > (?4, ?5) \
    ORDER BY timestamp DESC, output_tokens DESC LIMIT 1";

const SUMMARIZE_TOOLS: &str = r#"
UPDATE messages SET tool_calls_json = (
  SELECT json_group_array(json_object('name', tool_name, 'target', target)) FROM (
    SELECT tool_name, target FROM tool_calls
     WHERE message_uuid = ?1 AND tool_name != '_tool_result' ORDER BY timestamp, id)
) WHERE uuid = ?1 AND EXISTS (SELECT 1 FROM tool_calls WHERE message_uuid = ?1)
"#;

#[derive(Debug, Clone, Default)]
pub struct ScanStats {
    pub messages: u64,
    pub tools: u64,
    pub files: u64,
    pub sessions: Vec<String>,
    pub projects: Vec<String>,
    pub days: Vec<String>,
    pub models: Vec<String>,
    pub min_ts: Option<String>,
    pub max_ts: Option<String>,
    /// Transcripts and folders that this scan could not read. Their marks are
    /// as they were, so the next scan tries them again.
    pub unread: Vec<Unread>,
}

/// A transcript or folder that a scan skipped.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Unread {
    pub path: PathBuf,
    pub error: String,
}

/// Why a file was not read to its end.
enum ReadError {
    /// The file: the scan goes on with the others.
    File(std::io::Error),
    /// The database: every other file would fail too.
    Db(rusqlite::Error),
}

impl From<std::io::Error> for ReadError {
    fn from(e: std::io::Error) -> Self {
        ReadError::File(e)
    }
}

impl From<rusqlite::Error> for ReadError {
    fn from(e: rusqlite::Error) -> Self {
        ReadError::Db(e)
    }
}

#[derive(Debug, Default)]
struct FileScan {
    messages: u64,
    tools: u64,
    end_offset: u64,
    sessions: BTreeSet<String>,
    models: BTreeSet<String>,
    days: BTreeSet<String>,
    min_ts: Option<String>,
    max_ts: Option<String>,
    /// Stopped at the row cap: the file has more to read past `end_offset`.
    more: bool,
}

fn ingest_record(
    conn: &Connection,
    rec: &Value,
    project_slug: &str,
) -> rusqlite::Result<Option<IngestSummary>> {
    let uuid = match rec.get("uuid").and_then(|v| v.as_str()) {
        Some(s) => s.to_string(),
        None => return Ok(None),
    };
    let r#type = match rec.get("type").and_then(|v| v.as_str()) {
        Some(s) => s.to_string(),
        None => return Ok(None),
    };
    let session_id = match rec.get("sessionId").and_then(|v| v.as_str()) {
        Some(s) => s.to_string(),
        None => return Ok(None),
    };
    let timestamp = match rec.get("timestamp").and_then(|v| v.as_str()) {
        Some(s) => s.to_string(),
        None => return Ok(None),
    };

    let parent_uuid = rec
        .get("parentUuid")
        .and_then(|v| v.as_str())
        .map(String::from);
    let cwd = rec.get("cwd").and_then(|v| v.as_str()).map(String::from);
    let git_branch = rec
        .get("gitBranch")
        .and_then(|v| v.as_str())
        .map(String::from);
    let cc_version = rec
        .get("version")
        .and_then(|v| v.as_str())
        .map(String::from);
    let entrypoint = rec
        .get("entrypoint")
        .and_then(|v| v.as_str())
        .map(String::from);
    let is_sidechain = if rec
        .get("isSidechain")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        1
    } else {
        0
    };
    let agent_id = rec
        .get("agentId")
        .and_then(|v| v.as_str())
        .map(String::from);
    let model = rec
        .get("message")
        .and_then(|m| m.get("model"))
        .and_then(|v| v.as_str())
        .map(String::from);
    let stop_reason = rec
        .get("message")
        .and_then(|m| m.get("stop_reason"))
        .and_then(|v| v.as_str())
        .map(String::from);
    let prompt_id = rec
        .get("promptId")
        .and_then(|v| v.as_str())
        .map(String::from);
    let message_id = rec
        .get("message")
        .and_then(|m| m.get("id"))
        .and_then(|v| v.as_str())
        .map(String::from);

    let (text, chars) = prompt_text(rec);

    let input_tokens = usage_int(rec, "input_tokens");
    let output_tokens = usage_int(rec, "output_tokens");
    let cache_read_tokens = usage_int(rec, "cache_read_input_tokens");
    let cache_create_5m_tokens = cache_create_int(rec, "ephemeral_5m_input_tokens");
    let cache_create_1h_tokens = cache_create_int(rec, "ephemeral_1h_input_tokens");

    let mut tools = extract_tools(rec);
    tools.extend(extract_results(rec));

    let tool_calls_json = if tools.is_empty() {
        None
    } else {
        let summary: Vec<Value> = tools
            .iter()
            .filter(|t| t.0 != "_tool_result")
            .map(|t| {
                let mut o = serde_json::Map::new();
                o.insert("name".into(), Value::String(t.0.clone()));
                o.insert(
                    "target".into(),
                    match &t.1 {
                        Some(s) => Value::String(s.clone()),
                        None => Value::Null,
                    },
                );
                Value::Object(o)
            })
            .collect();
        Some(serde_json::to_string(&summary).unwrap_or_else(|_| "[]".into()))
    };

    // A line that is read again, or from a partial copy of the file, can be
    // older than the stored one. That one stays, with the calls of this line.
    if let Some(mid) = message_id.as_deref() {
        let last: Option<(String, String)> = conn
            .prepare_cached(LATER_LINE)?
            .query_row(
                params![session_id, mid, uuid, timestamp, output_tokens],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((last, last_project)) = last {
            evict_prior_snapshots(conn, &session_id, mid, &last)?;
            let tool_count = tools.len() as u64;
            for (tool_name, target, use_id, result_tokens, is_error) in tools {
                let known = use_id.is_none()
                    || conn
                        .prepare_cached(
                            "SELECT EXISTS (SELECT 1 FROM tool_calls \
                             WHERE message_uuid = ? AND use_id = ?)",
                        )?
                        .query_row(params![last, use_id], |r| r.get(0))?;
                if known {
                    continue;
                }
                conn.prepare_cached(INSERT_TOOL)?.execute(named_params! {
                    ":message_uuid": last,
                    ":session_id": session_id,
                    ":project_slug": last_project,
                    ":tool_name": tool_name,
                    ":target": target,
                    ":use_id": use_id,
                    ":result_tokens": result_tokens,
                    ":is_error": is_error,
                    ":timestamp": timestamp,
                })?;
            }
            summarize_tools(conn, &last)?;
            return Ok(Some(IngestSummary {
                session_id,
                timestamp,
                model,
                tool_count,
            }));
        }
        evict_prior_snapshots(conn, &session_id, mid, &uuid)?;
    }

    // `prepare_cached` throughout: preparing the insert also compiles every
    // trigger on `messages`, far more work than running it.
    conn.prepare_cached(INSERT_MSG)?.execute(named_params! {
        ":uuid": uuid,
        ":parent_uuid": parent_uuid,
        ":session_id": session_id,
        ":project_slug": project_slug,
        ":cwd": cwd,
        ":git_branch": git_branch,
        ":cc_version": cc_version,
        ":entrypoint": entrypoint,
        ":type": r#type,
        ":is_sidechain": is_sidechain,
        ":agent_id": agent_id,
        ":timestamp": timestamp,
        ":model": model,
        ":stop_reason": stop_reason,
        ":prompt_id": prompt_id,
        ":message_id": message_id,
        ":input_tokens": input_tokens,
        ":output_tokens": output_tokens,
        ":cache_read_tokens": cache_read_tokens,
        ":cache_create_5m_tokens": cache_create_5m_tokens,
        ":cache_create_1h_tokens": cache_create_1h_tokens,
        ":prompt_text": text,
        ":prompt_chars": chars,
        ":tool_calls_json": tool_calls_json,
    })?;

    // tool_calls has no natural unique key; clear the prior rows of this line
    // so full rescans stay idempotent instead of duplicating rows. The calls
    // of the answer's other lines have other use ids and stay.
    conn.prepare_cached(DELETE_UNNAMED_TOOLS)?
        .execute([&uuid])?;

    let tool_count = tools.len() as u64;
    let mut insert_tool = conn.prepare_cached(INSERT_TOOL)?;
    for (tool_name, target, use_id, result_tokens, is_error) in tools {
        if use_id.is_some() {
            conn.prepare_cached(DELETE_TOOL)?
                .execute(params![uuid, use_id])?;
        }
        insert_tool.execute(named_params! {
            ":message_uuid": uuid,
            ":session_id": session_id,
            ":project_slug": project_slug,
            ":tool_name": tool_name,
            ":target": target,
            ":use_id": use_id,
            ":result_tokens": result_tokens,
            ":is_error": is_error,
            ":timestamp": timestamp,
        })?;
    }
    if message_id.is_some() {
        // This line named only its own calls; list those of the whole answer.
        let stored: i64 = conn
            .prepare_cached("SELECT COUNT(*) FROM tool_calls WHERE message_uuid = ?")?
            .query_row([&uuid], |r| r.get(0))?;
        if stored > tool_count as i64 {
            summarize_tools(conn, &uuid)?;
        }
    }

    Ok(Some(IngestSummary {
        session_id,
        timestamp,
        model,
        tool_count,
    }))
}

struct IngestSummary {
    session_id: String,
    timestamp: String,
    model: Option<String>,
    tool_count: u64,
}

/// List the calls of a whole answer in the column that the session page reads.
pub fn summarize_tools(conn: &Connection, uuid: &str) -> rusqlite::Result<()> {
    conn.prepare_cached(SUMMARIZE_TOOLS)?.execute([uuid])?;
    Ok(())
}

/// Replace the other lines of the same `(session_id, message_id)`.
///
/// Claude Code writes several JSONL lines per assistant response (one per
/// content block, or partial → final) with identical `message.id` but distinct
/// top-level uuids. Only the final tally matches billing, so earlier lines must
/// be replaced, not summed. Their tool calls are not repeated in the last line:
/// they move to it.
pub fn evict_prior_snapshots(
    conn: &Connection,
    session_id: &str,
    message_id: &str,
    keep_uuid: &str,
) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare_cached(
        "SELECT uuid FROM messages WHERE session_id=? AND message_id=? AND uuid!=?",
    )?;
    let uuids: Vec<String> = stmt
        .query_map([session_id, message_id, keep_uuid], |r| {
            r.get::<_, String>(0)
        })?
        .collect::<rusqlite::Result<_>>()?;
    for uuid in &uuids {
        conn.prepare_cached(DELETE_UNNAMED_TOOLS)?.execute([uuid])?;
        // A forked session repeats lines, so the last one can have the calls.
        conn.prepare_cached(
            "DELETE FROM tool_calls WHERE message_uuid=? AND use_id IN \
             (SELECT use_id FROM tool_calls WHERE message_uuid=?)",
        )?
        .execute([keep_uuid, uuid])?;
        conn.prepare_cached("UPDATE tool_calls SET message_uuid=? WHERE message_uuid=?")?
            .execute([keep_uuid, uuid])?;
        conn.prepare_cached("DELETE FROM messages WHERE uuid=?")?
            .execute([uuid])?;
    }
    Ok(())
}

/// Ingest new lines from a JSONL file starting at `start_byte`.
///
/// Returns counts plus `end_offset` — the byte offset just past the last
/// fully-parsed line. Callers persist `end_offset` as the file's
/// high-water mark so a line partially flushed at EOF gets re-read once
/// it completes.
pub fn scan_file(
    path: &Path,
    project_slug: &str,
    conn: &Connection,
    start_byte: u64,
) -> rusqlite::Result<FileScanPublic> {
    match scan_chunk(path, project_slug, conn, start_byte, u64::MAX) {
        Ok(sub) => Ok(sub.into()),
        Err(ReadError::Db(e)) => Err(e),
        Err(ReadError::File(e)) => Err(rusqlite::Error::ToSqlConversionFailure(Box::new(e))),
    }
}

/// [`scan_file`], stopping after `max_rows` ingested records with `more` set.
fn scan_chunk(
    path: &Path,
    project_slug: &str,
    conn: &Connection,
    start_byte: u64,
    max_rows: u64,
) -> Result<FileScan, ReadError> {
    let mut sub = FileScan {
        end_offset: start_byte,
        ..Default::default()
    };

    let mut reader = BufReader::new(File::open(path)?);
    if start_byte > 0 {
        reader.seek(SeekFrom::Start(start_byte))?;
    }
    let mut pos = start_byte;
    let mut buf = Vec::new();
    loop {
        if sub.messages >= max_rows {
            sub.more = true;
            break;
        }
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break; // EOF
        }
        if !buf.ends_with(b"\n") {
            // Partial line — Claude Code is mid-flush. Leave the
            // high-water mark behind the line start so we re-read it
            // once the write completes.
            break;
        }
        let line_end = pos + n as u64;
        let line = String::from_utf8_lossy(&buf);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            sub.end_offset = line_end;
            pos = line_end;
            continue;
        }
        let rec: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => {
                sub.end_offset = line_end;
                pos = line_end;
                continue;
            }
        };
        if !rec.is_object() || rec.get("uuid").is_none() || rec.get("type").is_none() {
            sub.end_offset = line_end;
            pos = line_end;
            continue;
        }
        match ingest_record(conn, &rec, project_slug)? {
            Some(summary) => {
                sub.messages += 1;
                sub.tools += summary.tool_count;
                sub.sessions.insert(summary.session_id.clone());
                if let Some(m) = summary.model {
                    sub.models.insert(m);
                }
                let ts = summary.timestamp;
                if ts.len() >= 10 {
                    sub.days.insert(ts[..10].to_string());
                }
                if sub.min_ts.as_deref().is_none_or(|m| ts.as_str() < m) {
                    sub.min_ts = Some(ts.clone());
                }
                if sub.max_ts.as_deref().is_none_or(|m| ts.as_str() > m) {
                    sub.max_ts = Some(ts);
                }
            }
            None => { /* missing required field — skip silently */ }
        }
        sub.end_offset = line_end;
        pos = line_end;
    }
    Ok(sub)
}

#[derive(Debug, Default)]
pub struct FileScanPublic {
    pub messages: u64,
    pub tools: u64,
    pub end_offset: u64,
    pub sessions: Vec<String>,
    pub models: Vec<String>,
    pub days: Vec<String>,
    pub min_ts: Option<String>,
    pub max_ts: Option<String>,
}

impl From<FileScan> for FileScanPublic {
    fn from(s: FileScan) -> Self {
        FileScanPublic {
            messages: s.messages,
            tools: s.tools,
            end_offset: s.end_offset,
            sessions: s.sessions.into_iter().collect(),
            models: s.models.into_iter().collect(),
            days: s.days.into_iter().collect(),
            min_ts: s.min_ts,
            max_ts: s.max_ts,
        }
    }
}

fn project_slug(file_path: &Path, projects_root: &Path) -> Option<String> {
    let rel = file_path.strip_prefix(projects_root).ok()?;
    let first = rel.components().next()?;
    Some(first.as_os_str().to_string_lossy().into_owned())
}

pub(crate) fn now_secs_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// `(mtime, size)` from one stat call: a full walk makes one per transcript.
fn file_stamp(path: &Path) -> std::io::Result<(f64, u64)> {
    let m = std::fs::metadata(path)?;
    let mtime = m.modified()?.duration_since(UNIX_EPOCH);
    Ok((mtime.map_or(0.0, |d| d.as_secs_f64()), m.len()))
}

/// Connection tuned for bulk ingest. The indexes on `messages` are keyed by
/// random ids, so every checkpoint rewrites pages from all over the file and
/// fsyncs; SQLite's default of one per 4 MB of WAL dominated a catch-up.
fn open_writer(db: &Path) -> rusqlite::Result<Connection> {
    let conn = crate::db::open(db)?;
    conn.execute_batch("PRAGMA wal_autocheckpoint=16384; PRAGMA cache_size=-262144;")?;
    Ok(conn)
}

pub fn scan_dir<P: AsRef<Path>, Q: AsRef<Path>>(
    projects_root: P,
    db_path: Q,
) -> rusqlite::Result<ScanStats> {
    let root = projects_root.as_ref().to_path_buf();
    let mut totals = TotalsAcc::default();
    if !root.is_dir() {
        return Ok(totals.finalize());
    }
    let conn = open_writer(db_path.as_ref())?;
    scan_tree(&conn, &root, &root, &mut totals)?;
    finish(&conn, totals)
}

/// Every transcript below `folder`.
fn scan_tree(
    conn: &Connection,
    root: &Path,
    folder: &Path,
    totals: &mut TotalsAcc,
) -> rusqlite::Result<()> {
    for entry in WalkDir::new(folder) {
        match entry {
            Ok(e) => {
                if e.file_type().is_file() && e.path().extension().is_some_and(|x| x == "jsonl") {
                    scan_or_skip(conn, root, e.path(), totals)?;
                }
            }
            Err(e) => {
                let path = e.path().unwrap_or(folder).to_path_buf();
                totals.skip(path, e.into());
            }
        }
    }
    Ok(())
}

/// Like [`scan_dir`], but only for `paths` (the files a filesystem watcher
/// saw change). Walking every transcript costs ~1s on a large history even
/// when nothing changed, and the watcher fires while Claude is working.
/// Paths outside `projects_root`, missing, or not `.jsonl` are ignored. A
/// folder, which a scan reports when it cannot list it, is walked.
pub fn scan_paths<P: AsRef<Path>, Q: AsRef<Path>>(
    projects_root: P,
    db_path: Q,
    paths: &[PathBuf],
) -> rusqlite::Result<ScanStats> {
    let root = projects_root.as_ref();
    // Watchers may report symlink-resolved paths (macOS FSEvents gives
    // /private/var/... for /var/...). Map those back under `root` so the
    // `files` key matches what the full walk stores.
    let canon_root = root.canonicalize().ok();
    let conn = open_writer(db_path.as_ref())?;
    let mut totals = TotalsAcc::default();
    // Two spellings of one path are the same file after the mapping.
    let mut seen = HashSet::new();
    for path in paths {
        let path = if path.starts_with(root) {
            path.clone()
        } else if let Some(rel) = canon_root.as_ref().and_then(|c| path.strip_prefix(c).ok()) {
            root.join(rel)
        } else {
            continue;
        };
        if !seen.insert(path.clone()) {
            continue;
        }
        match std::fs::metadata(&path) {
            Ok(m) if m.is_dir() => scan_tree(&conn, root, &path, &mut totals)?,
            Ok(m) if m.is_file() && path.extension().is_some_and(|x| x == "jsonl") => {
                scan_or_skip(&conn, root, &path, &mut totals)?;
            }
            Ok(_) => {}
            Err(e) => totals.skip(path, e),
        }
    }
    finish(&conn, totals)
}

/// [`scan_one`], but a file that cannot be read does not stop the scan.
fn scan_or_skip(
    conn: &Connection,
    root: &Path,
    path: &Path,
    totals: &mut TotalsAcc,
) -> rusqlite::Result<()> {
    match scan_one(conn, root, path, totals) {
        Err(ReadError::Db(e)) => Err(e),
        Err(ReadError::File(e)) => {
            totals.skip(path.to_path_buf(), e);
            Ok(())
        }
        Ok(()) => Ok(()),
    }
}

/// Ingest whatever `path` gained since its recorded offset.
fn scan_one(
    conn: &Connection,
    root: &Path,
    path: &Path,
    totals: &mut TotalsAcc,
) -> Result<(), ReadError> {
    let (mtime, size) = file_stamp(path)?;

    let path_s = path.to_string_lossy().into_owned();
    let read: Option<i64> = conn
        .prepare_cached("SELECT bytes_read FROM files WHERE path=?")?
        .query_row([&path_s], |r| r.get(0))
        .optional()?;

    // Transcripts are append-only, so the size alone says whether there is
    // anything new. The mtime doesn't: backup and sync tools rewrite it in
    // bulk, and trusting it replayed gigabytes of ingested history.
    let mut offset = match read {
        Some(b) if b as u64 == size => return Ok(()),
        Some(b) if size > b as u64 => b as u64,
        // Never seen, or shorter than what was read: start over.
        _ => 0,
    };

    let slug = match project_slug(path, root) {
        Some(s) => s,
        None => return Ok(()),
    };
    loop {
        // Immediate: a deferred transaction that reads first and then writes
        // fails with SQLITE_BUSY at once instead of waiting busy_timeout.
        let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
        let sub = scan_chunk(path, &slug, &tx, offset, BATCH_ROWS)?;
        // Persist the byte offset of the last fully-parsed line (not
        // st_size) so a partial line mid-flush is retried on the next
        // scan instead of being skipped over.
        tx.prepare_cached(
            "INSERT OR REPLACE INTO files (path, mtime, bytes_read, scanned_at) \
             VALUES (?, ?, ?, ?)",
        )?
        .execute(rusqlite::params![
            path_s,
            mtime,
            sub.end_offset as i64,
            now_secs_f64()
        ])?;
        tx.commit()?;
        offset = sub.end_offset;
        let more = sub.more;
        totals.absorb(sub, &slug);
        if !more {
            totals.files += 1;
            return Ok(());
        }
    }
}

fn finish(conn: &Connection, totals: TotalsAcc) -> rusqlite::Result<ScanStats> {
    // Backfill auto-tags for any session in `messages` that hasn't been
    // logged yet. SQL-side filter means the first scan stamps every
    // historic git project; subsequent scans skip the already-tagged
    // sessions in a single query. Best-effort — a failure here shouldn't
    // poison the scan stats.
    // Only new rows can bring an untagged session, so a scan that ingested
    // nothing skips the query (~0.2s on a large history).
    if totals.messages > 0 {
        if let Err(e) = crate::auto_tags::backfill_all(conn) {
            eprintln!("auto-tag: {e}");
        }
    }

    // Refresh query-planner statistics when new rows landed. Stale/absent
    // stats make SQLite drive the tag aggregate from `messages` (a full
    // scan) instead of the small `session_tags` table. `analysis_limit`
    // caps sampling so this stays cheap on large tables; best-effort —
    // never fail a scan over planner stats.
    if totals.messages > 0 {
        if let Err(e) = conn.execute_batch("PRAGMA analysis_limit=400; PRAGMA optimize;") {
            eprintln!("optimize: {e}");
        }
    }

    Ok(totals.finalize())
}

#[derive(Default)]
struct TotalsAcc {
    messages: u64,
    tools: u64,
    files: u64,
    sessions: BTreeSet<String>,
    projects: BTreeSet<String>,
    days: BTreeSet<String>,
    models: BTreeSet<String>,
    min_ts: Option<String>,
    max_ts: Option<String>,
    unread: Vec<Unread>,
}

impl TotalsAcc {
    fn skip(&mut self, path: PathBuf, error: std::io::Error) {
        // Deleted since it was listed: nothing is left to read.
        if error.kind() != std::io::ErrorKind::NotFound {
            self.unread.push(Unread {
                path,
                error: error.to_string(),
            });
        }
    }

    fn absorb(&mut self, sub: FileScan, slug: &str) {
        self.messages += sub.messages;
        self.tools += sub.tools;
        // Only mark this project as changed if the file produced new rows.
        if sub.sessions.is_empty() {
            return;
        }
        self.projects.insert(slug.to_string());
        self.sessions.extend(sub.sessions);
        self.days.extend(sub.days);
        self.models.extend(sub.models);
        // `None` sorts below every `Some`, so max works as is and min needs
        // the empty side dropped.
        self.min_ts = [self.min_ts.take(), sub.min_ts].into_iter().flatten().min();
        self.max_ts = self.max_ts.take().max(sub.max_ts);
    }

    fn finalize(self) -> ScanStats {
        ScanStats {
            messages: self.messages,
            tools: self.tools,
            files: self.files,
            sessions: self.sessions.into_iter().collect(),
            projects: self.projects.into_iter().collect(),
            days: self.days.into_iter().collect(),
            models: self.models.into_iter().collect(),
            min_ts: self.min_ts,
            max_ts: self.max_ts,
            unread: self.unread,
        }
    }
}
