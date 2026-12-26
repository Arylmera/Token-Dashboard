use std::path::PathBuf;
use std::time::Duration;

use axum::{extract::State, response::Json};
use serde::Serialize;
use token_dashboard_core::{budget_alerts::AlertResult, scan_dir, ScanStats, Unread};

use crate::errors::ApiError;
use crate::state::AppState;

use crate::oauth::maybe_activity_oauth_sync;

#[derive(Serialize)]
pub(crate) struct ScanResponse {
    pub(crate) messages: u64,
    pub(crate) tools: u64,
    pub(crate) files: u64,
    pub(crate) sessions: Vec<String>,
    pub(crate) projects: Vec<String>,
    pub(crate) days: Vec<String>,
    pub(crate) models: Vec<String>,
    pub(crate) min_ts: Option<String>,
    pub(crate) max_ts: Option<String>,
    pub(crate) unread: Vec<Unread>,
}

impl From<ScanStats> for ScanResponse {
    fn from(s: ScanStats) -> Self {
        Self {
            messages: s.messages,
            tools: s.tools,
            files: s.files,
            sessions: s.sessions,
            projects: s.projects,
            days: s.days,
            models: s.models,
            min_ts: s.min_ts,
            max_ts: s.max_ts,
            unread: s.unread,
        }
    }
}

pub(crate) async fn scan(State(s): State<AppState>) -> Result<Json<ScanResponse>, ApiError> {
    let stats = run_scan_and_broadcast(s, None)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(stats.into()))
}

/// Names shown in the message; the rest is a number.
const UNREAD_NAMED: usize = 3;

/// What the page says about the transcripts that a scan skipped.
fn unread_message(unread: &[Unread]) -> Option<String> {
    let mut names: Vec<String> = unread
        .iter()
        .map(|u| format!("{} ({})", u.path.display(), u.error))
        .collect();
    // The order of a scan is not fixed, and a new text is a new message.
    names.sort();
    let (count, plural) = match names.len() {
        0 => return None,
        1 => (1, ""),
        n => (n, "s"),
    };
    names.truncate(UNREAD_NAMED);
    if count > UNREAD_NAMED {
        names.push(format!("and {} more", count - UNREAD_NAMED));
    }
    Some(format!(
        "{count} transcript{plural} could not be read; the next scan tries again: {}",
        names.join(", ")
    ))
}

/// Track whether scanning is healthy and publish the transitions, so a
/// failing scan reaches the user instead of only the log. Scans are
/// unattended: without this the dashboard keeps serving whatever it
/// ingested last, looking merely quiet rather than broken. Only edges
/// are published (`message` set on breakage, `null` on recovery) — a
/// scan that keeps failing every tick shouldn't spam the bus. A scan that
/// skipped transcripts counts as broken here, and its rows are stored.
async fn publish_scan_health(
    s: &AppState,
    outcome: Result<ScanStats, String>,
) -> Result<ScanStats, String> {
    let error = match &outcome {
        Ok(stats) => unread_message(&stats.unread),
        Err(e) => Some(e.clone()),
    };
    let mut last = s.scan_error.lock().await;
    if *last != error {
        if let (Ok(_), Some(e)) = (&outcome, &error) {
            tracing::warn!("{e}");
        }
        let _ = s
            .events
            .send(serde_json::json!({"type": "scan_error", "message": error}));
        *last = error;
    }
    outcome
}

/// Run `scan_dir` once and publish a `scan_complete` SSE event with the
/// rich hint (sessions/projects/days/models) the frontend dispatcher
/// uses to decide which endpoints to refetch. Shared between the
/// `/api/scan` route and the periodic background loop so both code paths
/// emit identical events. `paths` limits the scan to those files (the
/// watcher's changed set) and those the last scan could not read; `None`
/// walks the whole projects directory.
pub(crate) async fn run_scan_and_broadcast(
    s: AppState,
    paths: Option<Vec<PathBuf>>,
) -> Result<ScanStats, String> {
    let db = s.db_path.clone();
    let proj = s.projects_dir.clone();
    let lock = s.scan_lock.clone();
    let outcome = {
        // One scan at a time, whichever path asked for it.
        let mut unread = lock.lock().await;
        let paths = paths.map(|mut p| {
            p.extend(
                unread
                    .iter()
                    .filter(|u| !p.contains(u))
                    .cloned()
                    .collect::<Vec<_>>(),
            );
            p
        });
        let result = tokio::task::spawn_blocking(move || {
            crate::errors::background_priority();
            match paths {
                Some(p) => token_dashboard_core::scan_paths(proj.as_ref(), db.as_ref(), &p),
                None => scan_dir(proj.as_ref(), db.as_ref()),
            }
        })
        .await
        .map_err(|e| format!("join: {e}"))
        .and_then(|r| r.map_err(|e| format!("scan: {e}")));
        if let Ok(stats) = &result {
            *unread = stats.unread.iter().map(|u| u.path.clone()).collect();
        }
        result
    };
    let stats = publish_scan_health(&s, outcome).await?;
    // `scan_complete` makes every open page refetch its reports, so it goes out
    // only when the scan stored rows. An idle scan sends `scan_idle`: nothing to
    // fetch, but the page knows that its figures are still current (the 15s
    // keep-alive of sse.rs is invisible to it). Failure means no listeners.
    if stats.messages > 0 || stats.tools > 0 {
        let _ = s.events.send(serde_json::json!({
            "type": "scan_complete",
            "messages": stats.messages,
            "tools": stats.tools,
            "files": stats.files,
            "sessions": stats.sessions,
            "projects": stats.projects,
            "days": stats.days,
            "models": stats.models,
        }));
    } else {
        let _ = s.events.send(serde_json::json!({"type": "scan_idle"}));
    }
    // A task of its own: `/api/scan` drops this future when its client leaves,
    // and a threshold stored as fired without its event would never alert.
    let _ = tokio::spawn(after_scan(s, stats.clone())).await;
    Ok(stats)
}

/// One event per window with newly crossed thresholds; false when nobody listens.
fn send_alerts(s: &AppState, r: &AlertResult) -> bool {
    let mut events = Vec::new();
    if !r.newly_crossed.is_empty() {
        events.push(serde_json::json!({
            "type": "budget_alert",
            "window": "monthly",
            "mtd_cost_usd": r.mtd_cost_usd,
            "monthly_budget_usd": r.monthly_budget_usd,
            "percent": r.percent,
            "newly_crossed": r.newly_crossed,
            "month": r.month,
        }));
    }
    if !r.newly_crossed_weekly.is_empty() {
        events.push(serde_json::json!({
            "type": "budget_alert",
            "window": "weekly",
            "plan": r.plan,
            "percent": r.weekly_percent,
            "resets_at": r.weekly_resets_at,
            "newly_crossed": r.newly_crossed_weekly,
        }));
    }
    if !r.newly_crossed_5h.is_empty() {
        events.push(serde_json::json!({
            "type": "budget_alert",
            "window": "five_hour",
            "plan": r.plan,
            "percent": r.five_hour_percent,
            "resets_at": r.five_hour_resets_at,
            "newly_crossed": r.newly_crossed_5h,
        }));
    }
    events.into_iter().all(|e| s.events.send(e).is_ok())
}

/// Budget alerts, then the limits refresh, after a scan that succeeded.
async fn after_scan(s: AppState, stats: ScanStats) {
    // Best-effort budget-threshold check. Failure must not abort the scan path.
    // `check` stores a threshold as fired once its event is on the bus, so later
    // calls won't re-fire it within the same window.
    // SQLite work, so it stays off the async workers like the scan itself.
    let state = s.clone();
    let _ = tokio::task::spawn_blocking(move || {
        let db = state.db_path.as_ref();
        let pricing = token_dashboard_core::pricing::effective(db, &state.pricing)?;
        token_dashboard_core::budget_alerts::check(db, &pricing, |r| send_alerts(&state, r))
    })
    .await;
    // When the OAuth limits source is active, piggy-back on the
    // activity signal from the scan to refresh the rate-limit headers
    // — but throttle so a chatty session doesn't burn a Haiku token
    // per message. Runs detached; failures stay quiet (see helper).
    tokio::spawn(maybe_activity_oauth_sync(s, stats));
}

/// Run one scan at startup, before anything can serve `/api/*`.
/// Without it the first frontend load reads a database that stops at
/// the previous run's last scan — the dashboard opens on $0 and only
/// self-corrects on the next scan that ingests rows (which never comes
/// while the user is idle, since `run_scan_and_broadcast` stays silent
/// on an empty delta).
///
/// Waited on rather than spawned, so the initial fetch can't win the
/// race — but only up to `budget`. A warm database finishes in well
/// under a second; a cold one (first launch, months of transcripts) can
/// take minutes, and holding the window back that long is worse than
/// the stale numbers this fixes. On timeout the scan keeps running and
/// its `scan_complete` refreshes the page in place.
pub async fn scan_once(state: AppState, budget: Duration) {
    let task = tokio::spawn(async move {
        if let Err(e) = run_scan_and_broadcast(state, None).await {
            tracing::warn!(error = %e, "startup scan failed");
        }
    });
    // `timeout` drops its own future only — the spawned task runs on.
    if tokio::time::timeout(budget, task).await.is_err() {
        tracing::info!("startup scan exceeded its budget; continuing in background");
    }
}

/// Spawn a tokio task that runs `scan_dir` every `interval` and
/// broadcasts the result so both the embedded backend and any connected
/// frontend stay live without manual refresh. Both binaries (headless
/// cli and tauri shell) call this once at startup.
pub fn spawn_scan_loop(state: AppState, interval: Duration) {
    tokio::spawn(async move {
        // First tick fires immediately — skip it so we don't race the
        // initial frontend load that already triggers a fetch.
        let mut ticker = tokio::time::interval(interval);
        ticker.tick().await;
        loop {
            ticker.tick().await;
            if let Err(e) = run_scan_and_broadcast(state.clone(), None).await {
                tracing::warn!(error = %e, "background scan failed");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use token_dashboard_core::Pricing;

    fn state() -> AppState {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = tmp.path().join("t.db");
        token_dashboard_core::init_db(&db).unwrap();
        AppState::new(db, Pricing::embedded(), tmp.path().to_path_buf())
    }

    /// Only edges reach the bus: first failure, then recovery. A scan
    /// that keeps failing must not republish on every tick.
    #[tokio::test]
    async fn scan_health_publishes_edges_only() {
        let s = state();
        let mut rx = s.events.subscribe();

        let _ = publish_scan_health(&s, Err("scan: disk on fire".into())).await;
        let ev = rx.try_recv().expect("failure announced");
        assert_eq!(ev["type"], "scan_error");
        assert_eq!(ev["message"], "scan: disk on fire");

        let _ = publish_scan_health(&s, Err("scan: disk on fire".into())).await;
        assert!(rx.try_recv().is_err(), "same failure must stay quiet");

        let _ = publish_scan_health(&s, Ok(ScanStats::default())).await;
        let ev = rx.try_recv().expect("recovery announced");
        assert_eq!(ev["type"], "scan_error");
        assert!(ev["message"].is_null(), "null clears the banner");

        let _ = publish_scan_health(&s, Ok(ScanStats::default())).await;
        assert!(rx.try_recv().is_err(), "healthy scans stay quiet");
    }

    /// Nobody can open the file until the guard is dropped.
    #[cfg(windows)]
    fn block(path: &std::path::Path) -> impl Sized {
        use std::os::windows::fs::OpenOptionsExt;
        let mut open = std::fs::OpenOptions::new();
        open.read(true).share_mode(0).open(path).unwrap()
    }

    #[cfg(unix)]
    fn block(path: &std::path::Path) -> impl Sized {
        use std::os::unix::fs::PermissionsExt;
        struct Closed(PathBuf);
        impl Drop for Closed {
            fn drop(&mut self) {
                std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o644)).unwrap();
            }
        }
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
        Closed(path.to_path_buf())
    }

    /// The page hears of a transcript that cannot be read, with its name, and
    /// gets the figures of the others. The watcher's scan of another file does
    /// not take the message back: it tries the skipped file again first.
    #[tokio::test]
    async fn a_skipped_transcript_is_reported_until_it_is_read() {
        let s = state();
        let db = s.db_path.clone();
        let dir = s.projects_dir.join("p");
        std::fs::create_dir_all(&dir).unwrap();
        token_dashboard_core::init_db(db.as_ref()).unwrap();
        // The default source would call Anthropic after the scan.
        token_dashboard_core::preferences::set_limits_source(db.as_ref(), "jsonl").unwrap();
        let file = |name: &str| dir.join(format!("{name}.jsonl"));
        for name in ["a", "b", "c"] {
            let line = serde_json::json!({
                "type": "assistant", "uuid": name, "sessionId": name,
                "timestamp": "2026-12-01T10:00:00Z",
                "message": { "id": name, "model": "claude-opus-5-6", "content": [],
                             "usage": { "input_tokens": 1, "output_tokens": 1 } }
            });
            std::fs::write(file(name), format!("{line}\n")).unwrap();
        }
        let guard = block(&file("a"));
        if std::fs::File::open(file("a")).is_ok() {
            return; // root can read every file
        }
        let mut rx = s.events.subscribe();
        let watcher = |name: &str| run_scan_and_broadcast(s.clone(), Some(vec![file(name)]));

        let stats = watcher("b").await.unwrap();
        assert_eq!(stats.messages, 1);
        assert_eq!(rx.try_recv().unwrap()["type"], "scan_complete");
        assert!(rx.try_recv().is_err(), "nothing failed yet");

        let stats = run_scan_and_broadcast(s.clone(), None).await.unwrap();
        assert_eq!(stats.messages, 1, "c is read although a is not");
        let ev = rx.try_recv().unwrap();
        assert_eq!(ev["type"], "scan_error");
        let message = ev["message"].as_str().unwrap();
        assert!(message.contains("a.jsonl"), "{message}");
        assert_eq!(rx.try_recv().unwrap()["type"], "scan_complete");

        watcher("b").await.unwrap();
        assert_eq!(rx.try_recv().unwrap()["type"], "scan_idle");
        assert!(rx.try_recv().is_err(), "still skipped: no new message");

        drop(guard);
        assert_eq!(watcher("b").await.unwrap().messages, 1);
        let ev = rx.try_recv().unwrap();
        assert_eq!(ev["type"], "scan_error");
        assert!(ev["message"].is_null());
    }

    #[test]
    fn many_skipped_transcripts_make_a_short_message() {
        let skipped = |n: usize| -> Vec<Unread> {
            (0..n)
                .rev()
                .map(|i| Unread {
                    path: PathBuf::from(format!("{i}.jsonl")),
                    error: "locked".into(),
                })
                .collect()
        };
        assert_eq!(unread_message(&skipped(0)), None);
        assert_eq!(
            unread_message(&skipped(1)).unwrap(),
            "1 transcript could not be read; the next scan tries again: 0.jsonl (locked)"
        );
        let many = unread_message(&skipped(5)).unwrap();
        assert!(many.starts_with("5 transcripts could not be read"));
        let end = ": 0.jsonl (locked), 1.jsonl (locked), 2.jsonl (locked), and 2 more";
        assert!(many.ends_with(end), "{many}");
    }

    #[tokio::test]
    async fn an_idle_scan_says_that_it_ran() {
        let s = state();
        std::fs::create_dir_all(s.db_path.parent().unwrap()).unwrap();
        token_dashboard_core::init_db(s.db_path.as_ref()).unwrap();
        let mut rx = s.events.subscribe();
        run_scan_and_broadcast(s, None).await.unwrap();
        assert_eq!(rx.try_recv().unwrap()["type"], "scan_idle");
    }

    /// `/api/scan` drops the scan future when its client leaves. The check
    /// stores a threshold as fired, so its event must go out all the same.
    #[tokio::test]
    async fn a_dropped_scan_still_sends_its_budget_alert() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = tmp.path().join("t.db");
        let projects = tmp.path().join("projects");
        std::fs::create_dir_all(projects.join("p")).unwrap();
        token_dashboard_core::init_db(&db).unwrap();
        // The default source would call Anthropic after the scan.
        token_dashboard_core::preferences::set_limits_source(&db, "jsonl").unwrap();
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO plan (k, v) VALUES ('budget_monthly_usd', '0.01')",
            [],
        )
        .unwrap();
        let now: String = conn
            .query_row("SELECT strftime('%Y-%m-%dT%H:%M:%SZ', 'now')", [], |r| {
                r.get(0)
            })
            .unwrap();
        let line = serde_json::json!({
            "type": "assistant", "uuid": "a1", "sessionId": "s1", "timestamp": now,
            "message": { "id": "m1", "model": "claude-opus-4-7", "content": [],
                         "usage": { "input_tokens": 10, "output_tokens": 1_000_000 } }
        });
        std::fs::write(projects.join("p").join("s1.jsonl"), format!("{line}\n")).unwrap();

        let s = AppState::new(db, Pricing::embedded(), projects);
        let mut rx = s.events.subscribe();
        let scan = tokio::spawn(run_scan_and_broadcast(s.clone(), None));
        let wait = Duration::from_secs(10);
        // Sent just before the check, and nothing awaits between the two.
        let ev = tokio::time::timeout(wait, rx.recv()).await.unwrap();
        assert_eq!(ev.unwrap()["type"], "scan_complete");
        scan.abort();
        let ev = tokio::time::timeout(wait, rx.recv()).await;
        assert_eq!(ev.expect("alert sent").unwrap()["type"], "budget_alert");
    }
}
