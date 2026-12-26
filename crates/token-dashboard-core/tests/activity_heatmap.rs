//! Verifies that `queries::activity_heatmap` aggregates user-turn counts by
//! local weekday/hour over the trailing window, counting only `type='user'`
//! messages and excluding anything older than the window. Timestamps are
//! seeded relative to `now` so the test is independent of the wall clock,
//! and assertions avoid pinning specific weekday/hour buckets (which shift
//! with the machine timezone) — they check totals and the type/window
//! filters instead.

use rusqlite::Connection;
use tempfile::TempDir;
use token_dashboard_core::init_db;
use token_dashboard_core::queries::{self, activity_heatmap, hourly_breakdown};

fn seed(c: &Connection, uuid: &str, mtype: &str, ts_expr: &str) {
    // ts_expr is a SQL datetime() expression so timestamps stay relative to
    // the test's "now" and always land inside (or outside) the window.
    c.execute(
        &format!(
            "INSERT INTO messages (uuid, session_id, project_slug, type, timestamp, \
              prompt_text) \
             VALUES (?1, 's1', 'p1', ?2, {ts_expr}, IIF(?2 = 'user', 'hi', NULL))"
        ),
        rusqlite::params![uuid, mtype],
    )
    .unwrap();
}

#[test]
fn counts_only_recent_user_turns() {
    let tmp = TempDir::new().unwrap();
    let db = tmp.path().join("td.db");
    init_db(&db).unwrap();
    let c = Connection::open(&db).unwrap();

    // Three user turns inside the 7-day window, at two distinct moments.
    seed(&c, "u1", "user", "datetime('now','-2 days')");
    seed(&c, "u2", "user", "datetime('now','-2 days')");
    seed(&c, "u3", "user", "datetime('now','-5 days')");
    // Assistant message inside the window — must be ignored (not a turn).
    seed(&c, "a1", "assistant", "datetime('now','-1 days')");
    // A tool result is a user row without prompt text — not a turn either.
    seed(&c, "r1", "user", "datetime('now','-1 days')");
    c.execute(
        "UPDATE messages SET prompt_text = NULL WHERE uuid = 'r1'",
        [],
    )
    .unwrap();
    // User turn outside the window — must be excluded.
    seed(&c, "old", "user", "datetime('now','-10 days')");

    let cells = activity_heatmap(&db, 7, None).unwrap();
    let total: i64 = cells.iter().map(|c| c.turns).sum();
    assert_eq!(total, 3, "only the 3 in-window user turns count");

    for cell in &cells {
        assert!(
            (0..=6).contains(&cell.dow),
            "dow in 0..=6, got {}",
            cell.dow
        );
        assert!(
            (0..=23).contains(&cell.hour),
            "hour in 0..=23, got {}",
            cell.hour
        );
        assert!(cell.turns > 0, "no zero-count rows emitted");
    }
}

/// Stored stamps have a `T` where SQLite's datetime() has a space: compared
/// as text, the whole first day used to pass.
#[test]
fn the_window_starts_at_its_time_not_at_midnight() {
    let tmp = TempDir::new().unwrap();
    let db = tmp.path().join("td.db");
    init_db(&db).unwrap();
    let c = Connection::open(&db).unwrap();
    let at = |shift: &str| format!("strftime('%Y-%m-%dT%H:%M:%fZ','now','-1 days','{shift}')");
    // In the last minute of a UTC day both are on the same date.
    for (uuid, shift) in [("out", "-30 seconds"), ("in", "+30 seconds")] {
        for (t, role) in [("u", "user"), ("a", "assistant")] {
            seed(&c, &format!("{uuid}-{t}"), role, &at(shift));
        }
    }
    let cells = activity_heatmap(&db, 1, None).unwrap();
    assert_eq!(cells.iter().map(|c| c.turns).sum::<i64>(), 1);
    let old = hourly_breakdown(&db, 24, None).unwrap();
    assert!(old.iter().all(|h| h.hour_ago < 24), "{old:?}");
}

#[test]
fn local_midnight_is_the_start_of_the_local_day() {
    let since = queries::local_midnight().unwrap();
    let (clock, hours): (String, f64) = Connection::open_in_memory()
        .unwrap()
        .query_row(
            "SELECT strftime('%H:%M:%f', ?1, 'localtime'), (julianday('now') - julianday(?1)) * 24",
            [&since],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(clock, "00:00:00.000");
    assert!((0.0..25.1).contains(&hours), "{since}");
}

#[test]
fn empty_db_yields_no_cells() {
    let tmp = TempDir::new().unwrap();
    let db = tmp.path().join("td.db");
    init_db(&db).unwrap();
    let cells = activity_heatmap(&db, 7, None).unwrap();
    assert!(cells.is_empty());
}
