//! Merge an uploaded dashboard database into the local one.

use std::path::Path;

use axum::{extract::State, http::StatusCode, response::Json};
use serde::Serialize;
use token_dashboard_core::scanner::{evict_prior_snapshots, summarize_tools};

use crate::errors::ApiError;
use crate::state::AppState;
use crate::util::{pragma_columns, pragma_columns_attached, MAX_UPLOAD_BYTES};

#[derive(Serialize)]
pub(crate) struct ImportResponse {
    pub(crate) ok: bool,
    pub(crate) messages_added: i64,
    pub(crate) tool_calls_imported: i64,
    pub(crate) tags_added: i64,
}

pub(crate) async fn import_db(
    State(s): State<AppState>,
    body: axum::body::Bytes,
) -> Result<Json<ImportResponse>, ApiError> {
    if body.is_empty() {
        return Err(ApiError::bad_request("empty body"));
    }
    if body.len() > MAX_UPLOAD_BYTES {
        return Err(ApiError {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            msg: format!("upload too large (max {MAX_UPLOAD_BYTES} bytes)"),
        });
    }
    if !body.starts_with(b"SQLite format 3\0") {
        return Err(ApiError::bad_request("not a SQLite database"));
    }

    let path = s.db_path.clone();
    let bytes = body.to_vec();
    let resp = tokio::task::spawn_blocking(move || -> Result<ImportResponse, String> {
        // Stage the upload to a tempfile so sqlite can ATTACH it.
        let tmp = {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let mut p = std::env::temp_dir();
            p.push(format!("td-import-{nanos}.db"));
            p
        };
        std::fs::write(&tmp, &bytes).map_err(|e| format!("io: {e}"))?;

        let result = import_file(path.as_ref(), &tmp);
        let _ = std::fs::remove_file(&tmp);
        result
    })
    .await
    .map_err(|e| ApiError::internal(format!("join: {e}")))?;

    let resp = match resp {
        Ok(r) => r,
        Err(msg) => return Err(ApiError::bad_request(msg)),
    };
    let _ = s.events.send(serde_json::json!({"type": "scan_complete"}));
    Ok(Json(resp))
}

/// Attach the database file at `src`, merge it into the one at `db`, detach.
fn import_file(db: &Path, src: &Path) -> Result<ImportResponse, String> {
    let conn = rusqlite::Connection::open(db).map_err(|e| format!("open: {e}"))?;
    // ATTACH path is interpolated, not bound — sqlite forbids `?`.
    // Quote-escape any single quote in the temp path.
    let attach_path = src.to_string_lossy().replace('\'', "''");
    conn.execute(&format!("ATTACH DATABASE '{attach_path}' AS src"), [])
        .map_err(|e| format!("attach: {e}"))?;

    let merged = merge_attached(&conn);
    let _ = conn.execute("DETACH DATABASE src", []);
    merged
}

/// Copy what the database attached as `src` has and this one lacks: messages,
/// the tool calls of those new messages, and session tags.
fn merge_attached(conn: &rusqlite::Connection) -> Result<ImportResponse, String> {
    let mut stmt = conn
        .prepare("SELECT name FROM src.sqlite_master WHERE type='table'")
        .map_err(|e| format!("src tables: {e}"))?;
    let src_tables: std::collections::HashSet<String> = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| format!("src tables: {e}"))?
        .filter_map(|r| r.ok())
        .collect();
    drop(stmt);
    for required in ["messages", "tool_calls"] {
        if !src_tables.contains(required) {
            return Err(format!("source DB missing required table: {required}"));
        }
    }

    conn.execute("BEGIN", [])
        .map_err(|e| format!("begin: {e}"))?;

    // Stage the set of message uuids that don't exist locally yet.
    // We scope the tool_calls insert to this set so messages already
    // present (from a prior import or a local scan) keep their
    // existing tool_calls untouched.
    conn.execute(
        // `keep`: the line of the same answer that counts instead of this one.
        "CREATE TEMP TABLE _td_new_msgs AS \
         SELECT s.uuid AS uuid, NULL AS keep FROM src.messages s \
         WHERE NOT EXISTS (SELECT 1 FROM messages m WHERE m.uuid = s.uuid)",
        [],
    )
    .map_err(|e| format!("stage new msgs: {e}"))?;
    conn.execute("CREATE INDEX temp._td_new_uuid ON _td_new_msgs(uuid)", [])
        .map_err(|e| format!("index new msgs: {e}"))?;

    // Build column intersection for messages.
    let messages_cols = pragma_columns(conn, "messages")?;
    let src_messages_cols = pragma_columns_attached(conn, "src", "messages")?;
    let shared: Vec<String> = messages_cols
        .iter()
        .filter(|c| src_messages_cols.contains(*c))
        .cloned()
        .collect();
    let col_list = shared.join(", ");
    conn.execute(
        &format!(
            "INSERT OR IGNORE INTO messages ({col_list}) \
             SELECT {col_list} FROM src.messages"
        ),
        [],
    )
    .map_err(|e| format!("insert messages: {e}"))?;
    let kept = keep_last_lines(conn).map_err(|e| format!("replace earlier lines: {e}"))?;
    let msg_added: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM _td_new_msgs WHERE keep IS NULL",
            [],
            |r| r.get(0),
        )
        .map_err(|e| format!("count msgs: {e}"))?;

    let tc_cols = pragma_columns(conn, "tool_calls")?;
    let src_tc_cols = pragma_columns_attached(conn, "src", "tool_calls")?;
    let shared_tc: Vec<String> = tc_cols
        .iter()
        .filter(|c| src_tc_cols.contains(*c) && c.as_str() != "id")
        .cloned()
        .collect();
    let tc_col_list = shared_tc.join(", ");
    let values = shared_tc
        .iter()
        .map(|c| match c.as_str() {
            "message_uuid" => "COALESCE(n.keep, t.message_uuid)".to_string(),
            c => format!("t.{c}"),
        })
        .collect::<Vec<_>>()
        .join(", ");
    // Databases of old versions have no use ids.
    let use_id = if shared_tc.iter().any(|c| c == "use_id") {
        "t.use_id"
    } else {
        "NULL"
    };
    // The line that stays can have the call already, from its own database. As
    // in the scanner, a call without an id does not move to it.
    let tc_added = conn
        .execute(
            &format!(
                "INSERT INTO tool_calls ({tc_col_list}) \
                 SELECT {values} FROM src.tool_calls t JOIN _td_new_msgs n ON n.uuid = t.message_uuid \
                 WHERE (n.keep IS NULL OR {use_id} IS NOT NULL) \
                   AND NOT EXISTS (SELECT 1 FROM tool_calls o \
                   WHERE o.message_uuid = COALESCE(n.keep, t.message_uuid) \
                     AND o.tool_name = t.tool_name AND o.target IS t.target \
                     AND o.use_id IS {use_id} AND o.timestamp = t.timestamp)"
            ),
            [],
        )
        .map_err(|e| format!("insert tool_calls: {e}"))? as i64;
    for uuid in &kept {
        summarize_tools(conn, uuid).map_err(|e| format!("list tool calls: {e}"))?;
    }
    conn.execute("DROP TABLE _td_new_msgs", [])
        .map_err(|e| format!("drop temp: {e}"))?;

    let mut tags_added: i64 = 0;
    if src_tables.contains("session_tags") {
        tags_added = conn
            .query_row(
                "SELECT COUNT(*) FROM src.session_tags s \
                 WHERE NOT EXISTS (SELECT 1 FROM session_tags t \
                  WHERE t.session_id = s.session_id AND t.tag = s.tag)",
                [],
                |r| r.get(0),
            )
            .map_err(|e| format!("count tags: {e}"))?;
        conn.execute(
            "INSERT OR IGNORE INTO session_tags (session_id, tag, created_at) \
             SELECT session_id, tag, created_at FROM src.session_tags",
            [],
        )
        .map_err(|e| format!("insert tags: {e}"))?;
    }

    conn.execute("COMMIT", [])
        .map_err(|e| format!("commit: {e}"))?;

    Ok(ImportResponse {
        ok: true,
        messages_added: msg_added,
        tool_calls_imported: tc_added,
        tags_added,
    })
}

/// An answer is counted once: its last line wins, as in the scanner. Exports
/// taken before and after that line hold different ones. Gives the lines that
/// replaced others.
fn keep_last_lines(conn: &rusqlite::Connection) -> rusqlite::Result<Vec<String>> {
    let mut lines = conn.prepare(
        "SELECT DISTINCT m.session_id, m.message_id FROM _td_new_msgs n \
         JOIN messages m ON m.uuid = n.uuid \
         WHERE EXISTS (SELECT 1 FROM messages o WHERE o.session_id = m.session_id \
                         AND o.message_id = m.message_id AND o.uuid <> m.uuid)",
    )?;
    let answers: Vec<(String, String)> = lines
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    if answers.is_empty() {
        return Ok(Vec::new());
    }
    let mut kept = Vec::with_capacity(answers.len());
    // On a tie the line that was here before stays.
    let mut last = conn.prepare(
        "SELECT uuid FROM messages m WHERE session_id = ?1 AND message_id = ?2 \
         ORDER BY timestamp DESC, output_tokens DESC, \
                  EXISTS (SELECT 1 FROM _td_new_msgs n WHERE n.uuid = m.uuid) LIMIT 1",
    )?;
    let mut replaced = conn.prepare(
        "UPDATE _td_new_msgs SET keep = ?3 WHERE uuid <> ?3 AND uuid IN \
         (SELECT uuid FROM messages WHERE session_id = ?1 AND message_id = ?2)",
    )?;
    for (session, answer) in &answers {
        let keep: String = last.query_row([session, answer], |r| r.get(0))?;
        replaced.execute([session, answer, &keep])?;
        evict_prior_snapshots(conn, session, answer, &keep)?;
        kept.push(keep);
    }
    Ok(kept)
}
