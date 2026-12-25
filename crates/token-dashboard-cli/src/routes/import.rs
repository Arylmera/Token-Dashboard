//! Merge an uploaded dashboard database into the local one.

use axum::{extract::State, http::StatusCode, response::Json};
use serde::Serialize;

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

        let result = (|| -> Result<ImportResponse, String> {
            let conn =
                rusqlite::Connection::open(path.as_ref()).map_err(|e| format!("open: {e}"))?;
            // ATTACH path is interpolated, not bound — sqlite forbids `?`.
            // Quote-escape any single quote in the temp path.
            let attach_path = tmp.to_string_lossy().replace('\'', "''");
            conn.execute(&format!("ATTACH DATABASE '{attach_path}' AS src"), [])
                .map_err(|e| format!("attach: {e}"))?;

            let detach = || {
                let _ = conn.execute("DETACH DATABASE src", []);
            };
            let inner = (|| -> Result<ImportResponse, String> {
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
                    "CREATE TEMP TABLE _td_new_msgs AS \
                     SELECT s.uuid AS uuid FROM src.messages s \
                     WHERE NOT EXISTS (SELECT 1 FROM messages m WHERE m.uuid = s.uuid)",
                    [],
                )
                .map_err(|e| format!("stage new msgs: {e}"))?;
                let msg_added: i64 = conn
                    .query_row("SELECT COUNT(*) FROM _td_new_msgs", [], |r| r.get(0))
                    .map_err(|e| format!("count msgs: {e}"))?;

                // Build column intersection for messages.
                let messages_cols = pragma_columns(&conn, "messages")?;
                let src_messages_cols = pragma_columns_attached(&conn, "src", "messages")?;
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

                let tc_cols = pragma_columns(&conn, "tool_calls")?;
                let src_tc_cols = pragma_columns_attached(&conn, "src", "tool_calls")?;
                let shared_tc: Vec<String> = tc_cols
                    .iter()
                    .filter(|c| src_tc_cols.contains(*c) && c.as_str() != "id")
                    .cloned()
                    .collect();
                let tc_col_list = shared_tc.join(", ");
                conn.execute(
                    &format!(
                        "INSERT INTO tool_calls ({tc_col_list}) \
                         SELECT {tc_col_list} FROM src.tool_calls \
                         WHERE message_uuid IN (SELECT uuid FROM _td_new_msgs)"
                    ),
                    [],
                )
                .map_err(|e| format!("insert tool_calls: {e}"))?;
                let tc_added: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM src.tool_calls \
                         WHERE message_uuid IN (SELECT uuid FROM _td_new_msgs)",
                        [],
                        |r| r.get(0),
                    )
                    .map_err(|e| format!("count tool_calls: {e}"))?;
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
            })();

            detach();
            inner
        })();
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
