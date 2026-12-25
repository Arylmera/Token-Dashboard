//! Guards for the properties that keep launch and catch-up fast on a large
//! history. Each one is about behaviour that silently degrades: results stay
//! correct while the app takes minutes to open.

use std::fs;
use std::io::Write;

use rusqlite::Connection;
use serde_json::json;
use tempfile::TempDir;
use token_dashboard_core::db::{init_db, open};
use token_dashboard_core::{compute_limits, preferences, scan_dir, Pricing};

fn line(uuid: &str, ts: &str) -> String {
    json!({
        "type": "assistant", "uuid": uuid, "sessionId": "s1", "timestamp": ts,
        "message": {"id": uuid, "model": "claude-opus-5-6", "content": [],
                    "usage": {"input_tokens": 1, "output_tokens": 1}}
    })
    .to_string()
}

struct Fx {
    _tmp: TempDir,
    db: std::path::PathBuf,
    root: std::path::PathBuf,
}

fn fixture(lines: &[String]) -> Fx {
    let tmp = TempDir::new().unwrap();
    let db = tmp.path().join("t.db");
    let root = tmp.path().join("projects");
    fs::create_dir_all(root.join("p")).unwrap();
    fs::write(root.join("p").join("s1.jsonl"), lines.join("\n") + "\n").unwrap();
    init_db(&db).unwrap();
    Fx {
        _tmp: tmp,
        db,
        root,
    }
}

fn count(c: &Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}

/// Rows and the file offset land together: a failure mid-file must leave
/// neither, so the next scan replays the file from where it stood. With one
/// commit per statement the rows before the failure stayed behind.
#[test]
fn failed_file_leaves_no_partial_rows() {
    let fx = fixture(&[
        line("a1", "2026-12-01T10:00:00.000Z"),
        line("a2", "2026-12-01T10:01:00.000Z"),
        line("boom", "2026-12-01T10:02:00.000Z"),
    ]);
    let c = open(&fx.db).unwrap();
    c.execute_batch(
        "CREATE TRIGGER fail_boom BEFORE INSERT ON messages WHEN new.uuid = 'boom' \
         BEGIN SELECT RAISE(ABORT, 'boom'); END;",
    )
    .unwrap();

    assert!(scan_dir(&fx.root, &fx.db).is_err());
    assert_eq!(count(&c, "SELECT COUNT(*) FROM messages"), 0);
    assert_eq!(count(&c, "SELECT COUNT(*) FROM files"), 0);

    c.execute_batch("DROP TRIGGER fail_boom").unwrap();
    scan_dir(&fx.root, &fx.db).unwrap();
    assert_eq!(count(&c, "SELECT COUNT(*) FROM messages"), 3);
}

/// A file longer than one batch is ingested whole, once, with exact stats,
/// and its offset ends at EOF so the next scan skips it.
#[test]
fn long_file_spans_batches() {
    let n = 4_500;
    let lines: Vec<String> = (0..n)
        .map(|i| {
            let ts = format!("2026-12-01T10:{:02}:{:02}.000Z", i / 60 % 60, i % 60);
            line(&format!("a{i}"), &ts)
        })
        .collect();
    let fx = fixture(&lines);
    let stats = scan_dir(&fx.root, &fx.db).unwrap();
    assert_eq!((stats.messages, stats.files), (n, 1));
    let c = open(&fx.db).unwrap();
    assert_eq!(count(&c, "SELECT COUNT(*) FROM messages"), n as i64);
    assert_eq!(count(&c, "SELECT SUM(n) FROM usage_hourly"), n as i64);
    let size = fs::metadata(fx.root.join("p").join("s1.jsonl"))
        .unwrap()
        .len();
    assert_eq!(count(&c, "SELECT bytes_read FROM files"), size as i64);
    assert_eq!(scan_dir(&fx.root, &fx.db).unwrap().files, 0);
}

/// Backup and sync tools rewrite mtimes in bulk (2,600 transcripts at once
/// here). Transcripts are append-only, so an unchanged size means nothing new:
/// the file must not be replayed. Growth is still picked up from the offset.
#[test]
fn touched_file_is_not_replayed() {
    let fx = fixture(&[line("a1", "2026-12-01T10:00:00.000Z")]);
    assert_eq!(scan_dir(&fx.root, &fx.db).unwrap().files, 1);
    let path = fx.root.join("p").join("s1.jsonl");
    let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
    f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
        .unwrap();
    assert_eq!(scan_dir(&fx.root, &fx.db).unwrap().files, 0);

    writeln!(f, "{}", line("a2", "2026-12-01T10:01:00.000Z")).unwrap();
    let stats = scan_dir(&fx.root, &fx.db).unwrap();
    assert_eq!((stats.files, stats.messages), (1, 1));
}

/// `CREATE TRIGGER IF NOT EXISTS` keeps whatever body is stored, so a DB from
/// an earlier version must have its rollup triggers replaced at startup.
#[test]
fn outdated_rollup_triggers_are_replaced() {
    let fx = fixture(&[line("a1", "2026-12-01T10:00:00.000Z")]);
    scan_dir(&fx.root, &fx.db).unwrap();
    let c = open(&fx.db).unwrap();
    let sql = "SELECT group_concat(sql, ';') FROM \
               (SELECT sql FROM sqlite_master WHERE type='trigger' ORDER BY name)";
    let current: String = c.query_row(sql, [], |r| r.get(0)).unwrap();
    c.execute_batch(
        "DROP TRIGGER usage_hourly_ad; \
         CREATE TRIGGER usage_hourly_ad AFTER DELETE ON messages BEGIN SELECT 1; END;",
    )
    .unwrap();

    init_db(&fx.db).unwrap();
    let after: String = c.query_row(sql, [], |r| r.get(0)).unwrap();
    assert_eq!(after, current);
    // Replaced, not rebuilt from scratch: the sums are still there and live.
    c.execute("DELETE FROM messages", []).unwrap();
    assert_eq!(count(&c, "SELECT COUNT(*) FROM usage_hourly"), 0);
}

/// Launch queries must be answered from covering indexes. Falling back to
/// `messages` rows (prompt text, tool JSON) reads them from all over a
/// multi-GB file: 40 s for one endpoint when the OS cache is cold.
#[test]
fn launch_queries_use_covering_indexes() {
    let fx = fixture(&[line("a1", "2026-12-01T10:00:00.000Z")]);
    let c = open(&fx.db).unwrap();
    let cases = [
        (
            "model totals",
            "SELECT model, COUNT(*), SUM(input_tokens), SUM(output_tokens), \
             SUM(cache_read_tokens), SUM(cache_create_5m_tokens), SUM(cache_create_1h_tokens) \
             FROM messages WHERE type = 'assistant' AND timestamp >= '2026' GROUP BY model",
            "COVERING INDEX idx_messages_usage",
        ),
        (
            "tool parent",
            "SELECT m.model, m.output_tokens FROM tool_calls tc LEFT JOIN messages m \
             ON m.uuid = tc.message_uuid AND m.type = 'assistant' WHERE tc.timestamp >= '2026'",
            "COVERING INDEX idx_messages_parent",
        ),
        (
            "tool result",
            "SELECT SUM(tr.result_tokens) FROM tool_calls tc LEFT JOIN tool_calls tr \
             ON tr.tool_name = '_tool_result' AND tr.session_id = tc.session_id \
             AND tr.use_id = tc.use_id WHERE tc.timestamp >= '2026'",
            "COVERING INDEX idx_tools_result",
        ),
    ];
    for (name, sql, want) in cases {
        let mut st = c.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let plan: Vec<String> = st
            .query_map([], |r| r.get(3))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert!(plan.iter().any(|p| p.contains(want)), "{name}: {plan:?}");
    }
}

/// The planner has no statistics and prefers `idx_messages_model` for the
/// limits sums (0.8 s per window instead of 7 ms), so the query must name its
/// index. A named index that is gone is an error; an unnamed one goes unnoticed.
#[test]
fn limits_name_their_covering_index() {
    let fx = fixture(&[line("a1", "2026-12-01T10:00:00.000Z")]);
    preferences::set_limits_source(&fx.db, "jsonl").unwrap();
    let pricing = Pricing::embedded();
    let c = open(&fx.db).unwrap();
    // A pending reset skips the cheap MIN(timestamp) lookup: only the sums run.
    c.execute(
        "INSERT OR REPLACE INTO plan (k, v) \
         VALUES ('limits_five_hour_reset_at', '2999-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
    compute_limits(&fx.db, &pricing).unwrap();

    c.execute("DROP INDEX idx_messages_usage", []).unwrap();
    let err = compute_limits(&fx.db, &pricing).unwrap_err().to_string();
    assert!(err.contains("idx_messages_usage"), "{err}");
}
