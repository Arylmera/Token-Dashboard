// Auto-split from lib.rs — AppState + shared query types.
use std::path::PathBuf;
use std::sync::Arc;

use serde::Deserialize;
use token_dashboard_core::{pricing, Pricing};
use tokio::sync::broadcast;

use crate::errors::{blocking, ApiError};

#[derive(Clone)]
pub struct AppState {
    pub db_path: Arc<PathBuf>,
    /// The price table without the user's edits. Reports use [`Self::prices`].
    pub pricing: Arc<Pricing>,
    /// Path passed to `scan_dir` when `/api/scan` fires. Defaults to
    /// `~/.claude/projects` in `main.rs` but tests override it.
    pub projects_dir: Arc<PathBuf>,
    /// Broadcast bus for SSE — clients subscribe through `/api/stream`.
    /// Mirrors the python `sse.EVENTS.publish({"type": "..."})` pattern;
    /// publishers (scan loop, settings POSTs) push JSON values onto this
    /// channel and every connected client gets one fan-out copy.
    pub events: broadcast::Sender<serde_json::Value>,
    /// Serializes `scan_dir`. Three paths trigger scans — the poll loop,
    /// the transcript watcher, and `/api/scan` — and on a large history a
    /// pass takes tens of seconds. Overlapping passes fight over the same
    /// sqlite writer and stack up on the blocking pool, so every scan
    /// takes this first. It holds the paths that the last scan could not
    /// read: the watcher's scan, which walks nothing, tries them again.
    pub scan_lock: Arc<tokio::sync::Mutex<Vec<PathBuf>>>,
    /// Last scan failure, if the most recent scan failed or skipped files.
    /// Scans run unattended, so a persistent failure used to show up only as a
    /// `warn` line nobody reads while the dashboard quietly served
    /// older and older numbers. Transitions publish a `scan_error`
    /// event; see `scan::run_scan_and_broadcast`.
    pub scan_error: Arc<tokio::sync::Mutex<Option<String>>>,
    /// Running "share this machine" listener (0.0.0.0 sync host), if
    /// any. `sync_host::apply_share_config` aborts and replaces it when
    /// the preference changes.
    pub share: Arc<tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>,
}

impl AppState {
    /// Construct an `AppState` for tests/binaries with a fresh broadcast
    /// channel. Capacity 64 is the same default the python EventBus uses.
    pub fn new(db_path: PathBuf, pricing: Pricing, projects_dir: PathBuf) -> Self {
        let (tx, _rx) = broadcast::channel(64);
        Self {
            db_path: Arc::new(db_path),
            pricing: Arc::new(pricing),
            projects_dir: Arc::new(projects_dir),
            events: tx,
            scan_lock: Arc::default(),
            scan_error: Arc::new(tokio::sync::Mutex::new(None)),
            share: Arc::new(tokio::sync::Mutex::new(None)),
        }
    }

    /// The price table with the overrides the user set in Settings.
    pub(crate) async fn prices(&self) -> Result<Arc<Pricing>, ApiError> {
        let (path, base) = (self.db_path.clone(), self.pricing.clone());
        let prices = blocking(move || pricing::effective(path.as_ref(), &base)).await?;
        Ok(Arc::new(prices.0))
    }
}

#[derive(Deserialize, Default, Clone)]
pub(crate) struct RangeQs {
    pub(crate) since: Option<String>,
    pub(crate) until: Option<String>,
    /// Optional provider filter for multi-AI support. Accepts a single id
    /// (`"claude"`, `"codex"`, `"ollama"`), a comma-separated list
    /// (`"claude,codex"`), `"all"`, or omitted — all four behave as
    /// no-filter on v4.0.x data where every row is `'claude'`. Threaded
    /// through queries that join `messages` / `tool_calls`.
    #[serde(default)]
    pub(crate) provider: Option<String>,
}
