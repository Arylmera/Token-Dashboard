//! Port of `tests/test_scanner_rescan.py`.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use rusqlite::Connection;
use serde_json::{json, Value};
use tempfile::TempDir;
use token_dashboard_core::{init_db, scan_dir};

struct Fixture {
    _tmp: TempDir,
    db: PathBuf,
    proj_root: PathBuf,
    proj_dir: PathBuf,
}

fn setup() -> Fixture {
    let tmp = TempDir::new().unwrap();
    let db = tmp.path().join("t.db");
    let proj_root = tmp.path().join("projects");
    let proj_dir = proj_root.join("C--work-sample");
    fs::create_dir_all(&proj_dir).unwrap();
    init_db(&db).unwrap();
    Fixture {
        _tmp: tmp,
        db,
        proj_root,
        proj_dir,
    }
}

fn jsonl_path(fx: &Fixture) -> PathBuf {
    fx.proj_dir.join("s1.jsonl")
}

fn assistant_with_tool_use(uuid: &str, msg_id: &str, ts: &str, output_tokens: i64) -> Value {
    json!({
        "type": "assistant",
        "uuid": uuid,
        "parentUuid": "u1",
        "sessionId": "s1",
        "timestamp": ts,
        "isSidechain": false,
        "message": {
            "id": msg_id,
            "model": "claude-opus-4-7",
            "content": [
                {"type": "tool_use", "id": "tu1", "name": "Read",
                 "input": {"file_path": "foo.py"}}
            ],
            "usage": {"input_tokens": 10, "output_tokens": output_tokens}
        }
    })
}

fn user_record() -> Value {
    json!({
        "type": "user", "uuid": "u1", "sessionId": "s1",
        "timestamp": "2026-04-10T00:00:00Z", "isSidechain": false,
        "message": {"role": "user", "content": "hi"}
    })
}

fn write_jsonl(path: &PathBuf, recs: &[Value]) {
    let mut f = fs::File::create(path).unwrap();
    for r in recs {
        writeln!(f, "{}", serde_json::to_string(r).unwrap()).unwrap();
    }
}

fn count_tool_reads(db: &PathBuf) -> i64 {
    let c = Connection::open(db).unwrap();
    c.query_row(
        "SELECT COUNT(*) FROM tool_calls WHERE tool_name='Read'",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

/// Bump a file's mtime forward without changing content. Cross-platform
/// equivalent of Python's `os.utime(path, (future, future))`.
fn bump_mtime_forward(path: &PathBuf, secs: u64) {
    let when = SystemTime::now() + Duration::from_secs(secs);
    filetime::set_file_mtime(path, filetime::FileTime::from_system_time(when)).expect("set mtime");
}

#[test]
fn partial_line_at_eof_is_not_skipped_on_next_scan() {
    let fx = setup();
    let path = jsonl_path(&fx);

    let rec_a = assistant_with_tool_use("a1", "msg_A", "2026-04-10T00:00:01Z", 10);
    let partial_b = serde_json::to_string(&assistant_with_tool_use(
        "a2",
        "msg_B",
        "2026-04-10T00:00:02Z",
        20,
    ))
    .unwrap();
    let half = partial_b.len() / 2;

    {
        let mut f = fs::File::create(&path).unwrap();
        writeln!(f, "{}", serde_json::to_string(&user_record()).unwrap()).unwrap();
        writeln!(f, "{}", serde_json::to_string(&rec_a).unwrap()).unwrap();
        // Partial line — no trailing newline.
        f.write_all(&partial_b.as_bytes()[..half]).unwrap();
    }

    scan_dir(&fx.proj_root, &fx.db).unwrap();

    let mut uuids_after_1: Vec<String> = {
        let c = Connection::open(&fx.db).unwrap();
        let mut stmt = c.prepare("SELECT uuid FROM messages").unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    uuids_after_1.sort();
    assert_eq!(
        uuids_after_1,
        vec!["a1".to_string(), "u1".to_string()],
        "partial line must be skipped on first scan (JSON decode fails)"
    );

    // Scan 2: complete record B's line, then append a new record C.
    let rec_c = assistant_with_tool_use("a3", "msg_C", "2026-04-10T00:00:03Z", 30);
    {
        let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(&partial_b.as_bytes()[half..]).unwrap();
        writeln!(f).unwrap();
        writeln!(f, "{}", serde_json::to_string(&rec_c).unwrap()).unwrap();
    }
    bump_mtime_forward(&path, 10);

    scan_dir(&fx.proj_root, &fx.db).unwrap();

    let mut uuids_after_2: Vec<String> = {
        let c = Connection::open(&fx.db).unwrap();
        let mut stmt = c.prepare("SELECT uuid FROM messages").unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    uuids_after_2.sort();
    assert_eq!(
        uuids_after_2,
        vec![
            "a1".to_string(),
            "a2".to_string(),
            "a3".to_string(),
            "u1".to_string()
        ],
        "record whose line was partial on scan 1 must be loaded on scan 2"
    );
}

#[test]
fn rescan_with_same_content_does_not_duplicate_tool_calls() {
    let fx = setup();
    write_jsonl(
        &jsonl_path(&fx),
        &[
            user_record(),
            assistant_with_tool_use("a1", "msg_X", "2026-04-10T00:00:01Z", 42),
        ],
    );

    scan_dir(&fx.proj_root, &fx.db).unwrap();
    assert_eq!(
        count_tool_reads(&fx.db),
        1,
        "first scan inserts one tool_call"
    );

    // Forget the offset: the next scan replays the file from byte 0.
    let c = Connection::open(&fx.db).unwrap();
    assert_eq!(c.execute("DELETE FROM files", []).unwrap(), 1);

    scan_dir(&fx.proj_root, &fx.db).unwrap();
    assert_eq!(
        count_tool_reads(&fx.db),
        1,
        "rescan must not duplicate tool_calls — INSERT needs to clear per-message first"
    );
}

/// `scripts/reread-history.py` clears the marks of the transcripts on disk.
/// The history of a transcript that is gone stays, row by row.
#[test]
fn a_reread_keeps_the_rows_of_a_missing_transcript() {
    let fx = setup();
    let gone = fx.proj_dir.join("gone.jsonl");
    let mut old = assistant_with_tool_use("g1", "msg-g", "2026-04-09T00:00:00Z", 70);
    old["sessionId"] = json!("gone");
    write_jsonl(&gone, &[old]);
    write_jsonl(
        &jsonl_path(&fx),
        &[
            user_record(),
            assistant_with_tool_use("a1", "msg-a", "2026-04-10T00:00:01Z", 5),
            assistant_with_tool_use("a2", "msg-a", "2026-04-10T00:00:02Z", 30),
        ],
    );
    scan_dir(&fx.proj_root, &fx.db).unwrap();
    let dump = || -> Vec<String> {
        let c = Connection::open(&fx.db).unwrap();
        let mut rows = Vec::new();
        for sql in [
            "SELECT json_array(uuid, session_id, timestamp, message_id, output_tokens, tool_calls_json) \
             FROM messages ORDER BY uuid",
            "SELECT json_array(message_uuid, session_id, tool_name, target, use_id, timestamp) \
             FROM tool_calls ORDER BY message_uuid, use_id",
            "SELECT json_array(hour, session_id, type, n, output_tokens) \
             FROM usage_hourly ORDER BY hour, session_id, type",
        ] {
            let mut stmt = c.prepare(sql).unwrap();
            let found = stmt.query_map([], |r| r.get(0)).unwrap();
            rows.extend(found.map(Result::unwrap));
        }
        rows
    };
    let before = dump();
    assert_eq!(before.iter().filter(|r| r.contains("\"gone\"")).count(), 3);

    fs::remove_file(&gone).unwrap();
    Connection::open(&fx.db)
        .unwrap()
        .execute(
            "UPDATE files SET bytes_read = 0 WHERE path LIKE '%s1.jsonl'",
            [],
        )
        .unwrap();
    init_db(&fx.db).unwrap();
    let stats = scan_dir(&fx.proj_root, &fx.db).unwrap();
    assert_eq!(stats.messages, 3, "the transcript on disk was read again");
    assert_eq!(dump(), before);
}

/// Two files can hold the same answer, one of them only its first line (a copy
/// or a restored backup). The last line in time stays, whatever is read last.
#[test]
fn a_partial_copy_does_not_replace_the_last_line() {
    for full_is_gone in [false, true] {
        let fx = setup();
        let full = jsonl_path(&fx);
        let mut second = assistant_with_tool_use("a2", "msg-a", "2026-04-10T00:00:02Z", 500);
        second["message"]["content"][0]["id"] = json!("tu2");
        let first = assistant_with_tool_use("a1", "msg-a", "2026-04-10T00:00:01Z", 5);
        write_jsonl(&full, &[first.clone(), second]);
        scan_dir(&fx.proj_root, &fx.db).unwrap();
        let copy = fx.proj_root.join("zcopy");
        fs::create_dir_all(&copy).unwrap();
        write_jsonl(&copy.join("s1.jsonl"), &[first]);
        if full_is_gone {
            fs::remove_file(&full).unwrap();
        }
        let conn = Connection::open(&fx.db).unwrap();
        // As stored by 5.1.14, which lost the call of the first line.
        conn.execute("DELETE FROM tool_calls WHERE use_id = 'tu1'", [])
            .unwrap();
        conn.execute("DELETE FROM files", []).unwrap();
        scan_dir(&fx.proj_root, &fx.db).unwrap();
        let got: (i64, String, i64, String, i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), uuid, output_tokens, project_slug, \
                        json_array_length(tool_calls_json), \
                        (SELECT COUNT(*) FROM tool_calls WHERE message_uuid = 'a2' \
                           AND project_slug = messages.project_slug) FROM messages",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            got,
            (1, "a2".into(), 500, "C--work-sample".into(), 2, 2),
            "full_is_gone={full_is_gone}"
        );
    }
}

/// A forked session repeats the lines of its parent, with the same uuids and
/// another session id. Its calls count once, however often the files are read.
#[test]
fn a_forked_transcript_does_not_double_the_calls() {
    let fx = setup();
    for session in ["s1", "s2"] {
        let lines: Vec<Value> = (1..=3)
            .map(|i| {
                let ts = format!("2026-04-10T00:00:0{i}Z");
                let mut line = assistant_with_tool_use(&format!("a{i}"), "msg-a", &ts, i * 10);
                line["sessionId"] = json!(session);
                line["message"]["content"][0]["id"] = json!(format!("tu{i}"));
                line
            })
            .collect();
        write_jsonl(&fx.proj_dir.join(format!("{session}.jsonl")), &lines);
    }
    for _ in 0..3 {
        scan_dir(&fx.proj_root, &fx.db).unwrap();
        let c = Connection::open(&fx.db).unwrap();
        let got: (i64, i64, i64, i64) = c
            .query_row(
                "SELECT COUNT(*), SUM(output_tokens), SUM(json_array_length(tool_calls_json)), \
                        (SELECT COUNT(*) FROM tool_calls) FROM messages",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(got, (1, 30, 3, 3));
        c.execute("DELETE FROM files", []).unwrap();
    }
}
