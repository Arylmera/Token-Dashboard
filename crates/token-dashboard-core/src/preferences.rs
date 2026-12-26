//! User preferences (key/value, persisted in the existing `plan` table).
//!
//! Direct port of `token_dashboard/preferences.py`. Each setting is a row
//! in the `plan` table (k/v text). Defaults match python:
//!
//! - badge_metric: "tokens"
//! - badge_window_mode: "remaining"
//! - badge_dock_enabled: true
//! - badge_menubar_enabled: true
//! - limits_enabled: false
//! - glass_enabled: false
//! - glass_opacity: 25
//! - budget_*: null when unset
//! - limits_*_reset_at: null when unset; canonicalised to `…Z` form on write

use std::path::Path;

use rusqlite::Connection;

pub const BADGE_METRICS: &[&str] = &["tokens", "cost", "burn", "5h", "weekly"];

/// Metric keys the widget window can render. Order in this slice is the
/// canonical display order when rendering the widget; the stored
/// preference is a csv subset (capped at 6).
pub const WIDGET_METRICS: &[&str] = &[
    "today_live",
    "today_graph",
    "burn_rate",
    "range_1d",
    "range_7d",
    "range_30d",
    "range_90d",
    "range_all",
    "input_tokens",
    "output_tokens",
    "cache_hit",
    "cache_x_cost",
    "five_h_limit",
    "active_session",
    "last_prompt_cost",
    "prompts_today",
    "idle_since",
    "skill_of_day",
    "wow_delta",
    "mom_delta",
    "peak_hour",
];
pub const DEFAULT_WIDGET_METRICS: &[&str] = &["today_live", "burn_rate", "five_h_limit"];
pub const DEFAULT_BADGE_METRIC: &str = "tokens";
pub const BADGE_WINDOW_MODES: &[&str] = &["remaining", "used"];
pub const DEFAULT_BADGE_WINDOW_MODE: &str = "remaining";
pub const DEFAULT_GLASS_OPACITY: i64 = 25;

pub const BUDGET_KEYS: &[&str] = &[
    "budget_daily_usd",
    "budget_weekly_usd",
    "budget_monthly_usd",
];
pub const LIMIT_RESET_KEYS: &[&str] = &["limits_five_hour_reset_at", "limits_weekly_reset_at"];
pub const LIMIT_CAP_KEYS: &[&str] = &["limits_5h_cap_override", "limits_weekly_cap_override"];

/// Which source feeds the Overview "Plan limits remaining" card.
/// `jsonl` (default): sum local transcript tokens against the plan's cap,
/// no network. `oauth`: surface the utilization that Anthropic reports,
/// read with the user's Claude Code login. That is an outbound call, so
/// only the user selects it: the "Live limits" switch in Settings stores
/// `oauth` when turned on and `jsonl` when turned off.
pub const LIMITS_SOURCES: &[&str] = &["jsonl", "oauth"];
pub const DEFAULT_LIMITS_SOURCE: &str = "jsonl";

fn open<P: AsRef<Path>>(db: P) -> rusqlite::Result<Connection> {
    let c = Connection::open(db.as_ref())?;
    c.busy_timeout(std::time::Duration::from_secs(30))?;
    Ok(c)
}

fn read_str<P: AsRef<Path>>(db: P, key: &str) -> rusqlite::Result<Option<String>> {
    let c = open(db)?;
    match c.query_row("SELECT v FROM plan WHERE k=?", [key], |r| {
        r.get::<_, String>(0)
    }) {
        Ok(s) => Ok(Some(s)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e),
    }
}

fn write_str<P: AsRef<Path>>(db: P, key: &str, value: &str) -> rusqlite::Result<()> {
    let c = open(db)?;
    c.execute(
        "INSERT OR REPLACE INTO plan (k, v) VALUES (?, ?)",
        rusqlite::params![key, value],
    )?;
    Ok(())
}

fn delete_key<P: AsRef<Path>>(db: P, key: &str) -> rusqlite::Result<()> {
    let c = open(db)?;
    c.execute("DELETE FROM plan WHERE k=?", [key])?;
    Ok(())
}

pub fn get_badge_metric<P: AsRef<Path>>(db: P) -> rusqlite::Result<String> {
    Ok(read_str(db, "badge_metric")?
        .filter(|v| BADGE_METRICS.contains(&v.as_str()))
        .unwrap_or_else(|| DEFAULT_BADGE_METRIC.into()))
}

pub fn set_badge_metric<P: AsRef<Path>>(db: P, raw: &str) -> rusqlite::Result<String> {
    let v = if BADGE_METRICS.contains(&raw) {
        raw.to_string()
    } else {
        DEFAULT_BADGE_METRIC.to_string()
    };
    write_str(db, "badge_metric", &v)?;
    Ok(v)
}

pub fn get_badge_window_mode<P: AsRef<Path>>(db: P) -> rusqlite::Result<String> {
    Ok(read_str(db, "badge_window_mode")?
        .filter(|v| BADGE_WINDOW_MODES.contains(&v.as_str()))
        .unwrap_or_else(|| DEFAULT_BADGE_WINDOW_MODE.into()))
}

pub fn set_badge_window_mode<P: AsRef<Path>>(db: P, raw: &str) -> rusqlite::Result<String> {
    let v = if BADGE_WINDOW_MODES.contains(&raw) {
        raw.to_string()
    } else {
        DEFAULT_BADGE_WINDOW_MODE.to_string()
    };
    write_str(db, "badge_window_mode", &v)?;
    Ok(v)
}

fn get_bool<P: AsRef<Path>>(db: P, key: &str, default: bool) -> rusqlite::Result<bool> {
    match read_str(db, key)? {
        Some(v) => Ok(v == "1"),
        None => Ok(default),
    }
}

fn set_bool<P: AsRef<Path>>(db: P, key: &str, enabled: bool) -> rusqlite::Result<bool> {
    write_str(db, key, if enabled { "1" } else { "0" })?;
    Ok(enabled)
}

pub fn get_badge_dock_enabled<P: AsRef<Path>>(db: P) -> rusqlite::Result<bool> {
    get_bool(db, "badge_dock_enabled", true)
}
pub fn set_badge_dock_enabled<P: AsRef<Path>>(db: P, v: bool) -> rusqlite::Result<bool> {
    set_bool(db, "badge_dock_enabled", v)
}
pub fn get_badge_menubar_enabled<P: AsRef<Path>>(db: P) -> rusqlite::Result<bool> {
    get_bool(db, "badge_menubar_enabled", true)
}
pub fn set_badge_menubar_enabled<P: AsRef<Path>>(db: P, v: bool) -> rusqlite::Result<bool> {
    set_bool(db, "badge_menubar_enabled", v)
}
pub fn get_limits_enabled<P: AsRef<Path>>(db: P) -> rusqlite::Result<bool> {
    get_bool(db, "limits_enabled", false)
}
pub fn set_limits_enabled<P: AsRef<Path>>(db: P, v: bool) -> rusqlite::Result<bool> {
    set_bool(db, "limits_enabled", v)
}

/// Power level (1=Basic .. 4=Expert). Controls how many tabs/cards the UI
/// reveals. Replaces the old `advanced_mode` boolean. Defaults to Basic;
/// the stored `advanced_mode` key (if any) is ignored — users re-pick in
/// Settings.
pub const POWER_LEVEL_MIN: i64 = 1;
pub const POWER_LEVEL_MAX: i64 = 4;
pub const DEFAULT_POWER_LEVEL: i64 = POWER_LEVEL_MIN;

pub fn get_power_level<P: AsRef<Path>>(db: P) -> rusqlite::Result<i64> {
    Ok(read_str(db, "power_level")?
        .and_then(|s| s.parse::<i64>().ok())
        .map(|n| n.clamp(POWER_LEVEL_MIN, POWER_LEVEL_MAX))
        .unwrap_or(DEFAULT_POWER_LEVEL))
}

pub fn set_power_level<P: AsRef<Path>>(db: P, v: i64) -> rusqlite::Result<i64> {
    let n = v.clamp(POWER_LEVEL_MIN, POWER_LEVEL_MAX);
    write_str(db, "power_level", &n.to_string())?;
    Ok(n)
}

/// Hide the provider/model picker in the topbar by default. When off, the
/// frontend behaves as if `provider=all` regardless of what's stored. Lives
/// behind advanced mode because filter coverage is partial until v4.2 ships
/// Codex ingest.
pub fn get_multi_provider_enabled<P: AsRef<Path>>(db: P) -> rusqlite::Result<bool> {
    get_bool(db, "multi_provider_enabled", false)
}
pub fn set_multi_provider_enabled<P: AsRef<Path>>(db: P, v: bool) -> rusqlite::Result<bool> {
    set_bool(db, "multi_provider_enabled", v)
}

/// Theme id chosen in the UI. Stored verbatim as an opaque string so the
/// backend doesn't have to track the frontend's theme catalog. Empty/missing
/// returns None so the UI can fall back to its built-in default.
pub fn get_theme<P: AsRef<Path>>(db: P) -> rusqlite::Result<Option<String>> {
    Ok(read_str(db, "theme")?.filter(|s| !s.is_empty()))
}
pub fn set_theme<P: AsRef<Path>>(db: P, raw: &str) -> rusqlite::Result<Option<String>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        delete_key(db, "theme")?;
        Ok(None)
    } else {
        write_str(db, "theme", trimmed)?;
        Ok(Some(trimmed.to_string()))
    }
}

/// Folder that Live > Explorer browses; `None` is the Claude projects folder.
pub fn get_vault_path<P: AsRef<Path>>(db: P) -> rusqlite::Result<Option<String>> {
    read_str(db, "vault_path")
}
/// An empty path clears the choice.
pub fn set_vault_path<P: AsRef<Path>>(db: P, raw: &str) -> rusqlite::Result<Option<String>> {
    write_or_delete_str(db.as_ref(), "vault_path", Some(raw))?;
    get_vault_path(db)
}

/// Read the widget-metrics preference as a deduped, whitelisted, ordered
/// list. Returns `DEFAULT_WIDGET_METRICS` only when the row was never
/// written; an explicit empty selection (sentinel `"[]"`) is honored.
pub fn get_widget_metrics<P: AsRef<Path>>(db: P) -> rusqlite::Result<Vec<String>> {
    let raw = read_str(db, "widget_metrics")?;
    match raw {
        None => Ok(DEFAULT_WIDGET_METRICS
            .iter()
            .map(|s| s.to_string())
            .collect()),
        Some(s) if s.trim() == "[]" => Ok(Vec::new()),
        Some(s) => {
            let mut seen = std::collections::HashSet::new();
            let parsed: Vec<String> = s
                .split(',')
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .filter(|t| WIDGET_METRICS.contains(t))
                .filter(|t| seen.insert(t.to_string()))
                .map(String::from)
                .collect();
            // Empty parse from a non-sentinel string means stale/invalid
            // ids — fall back to defaults rather than rendering blank.
            if parsed.is_empty() {
                Ok(DEFAULT_WIDGET_METRICS
                    .iter()
                    .map(|s| s.to_string())
                    .collect())
            } else {
                Ok(parsed)
            }
        }
    }
}

/// Persist a deduped, whitelisted widget-metrics list. An empty list is
/// stored as the sentinel `"[]"` so a later read doesn't fall back to
/// defaults. Returns the value as stored.
pub fn set_widget_metrics<P: AsRef<Path>>(db: P, raw: &[String]) -> rusqlite::Result<Vec<String>> {
    let mut seen = std::collections::HashSet::new();
    let cleaned: Vec<String> = raw
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|t| !t.is_empty())
        .filter(|t| WIDGET_METRICS.contains(&t.as_str()))
        .filter(|t| seen.insert(t.clone()))
        .collect();
    let stored = if cleaned.is_empty() {
        "[]".to_string()
    } else {
        cleaned.join(",")
    };
    write_str(db, "widget_metrics", &stored)?;
    Ok(cleaned)
}

pub fn get_glass_enabled<P: AsRef<Path>>(db: P) -> rusqlite::Result<bool> {
    Ok(read_str(db, "glass_enabled")?.as_deref() == Some("1"))
}
pub fn set_glass_enabled<P: AsRef<Path>>(db: P, v: bool) -> rusqlite::Result<bool> {
    write_str(db, "glass_enabled", if v { "1" } else { "0" })?;
    Ok(v)
}

/// Whether the floating widget window was open at last shutdown. The
/// Tauri shell uses this to re-open the widget on next launch so the
/// user doesn't have to re-summon it from the tray each time.
pub fn get_widget_open<P: AsRef<Path>>(db: P) -> rusqlite::Result<bool> {
    get_bool(db, "widget_open", false)
}
pub fn set_widget_open<P: AsRef<Path>>(db: P, v: bool) -> rusqlite::Result<bool> {
    set_bool(db, "widget_open", v)
}

pub fn get_glass_opacity<P: AsRef<Path>>(db: P) -> rusqlite::Result<i64> {
    Ok(read_str(db, "glass_opacity")?
        .and_then(|s| s.parse::<i64>().ok())
        .map(|n| n.clamp(0, 100))
        .unwrap_or(DEFAULT_GLASS_OPACITY))
}
pub fn set_glass_opacity<P: AsRef<Path>>(db: P, v: i64) -> rusqlite::Result<i64> {
    let n = v.clamp(0, 100);
    write_str(db, "glass_opacity", &n.to_string())?;
    Ok(n)
}

/// --- multi-machine sync host mode -----------------------------------
///
/// When enabled, the app binds a second listener on `0.0.0.0:<port>`
/// serving only `/api/sync/snapshot`, gated by the stored token. This
/// is the GUI counterpart of running the headless CLI with
/// `HOST=0.0.0.0` + `TOKEN_DASHBOARD_SYNC_TOKEN` — the env var keeps
/// working and is accepted alongside the stored token.
pub const DEFAULT_SYNC_SHARE_PORT: i64 = 8080;

pub fn get_sync_share_enabled<P: AsRef<Path>>(db: P) -> rusqlite::Result<bool> {
    get_bool(db, "sync_share_enabled", false)
}
pub fn set_sync_share_enabled<P: AsRef<Path>>(db: P, v: bool) -> rusqlite::Result<bool> {
    set_bool(db, "sync_share_enabled", v)
}

pub fn get_sync_share_port<P: AsRef<Path>>(db: P) -> rusqlite::Result<i64> {
    Ok(read_str(db, "sync_share_port")?
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|n| (1..=65535).contains(n))
        .unwrap_or(DEFAULT_SYNC_SHARE_PORT))
}
pub fn set_sync_share_port<P: AsRef<Path>>(db: P, v: i64) -> rusqlite::Result<i64> {
    let n = v.clamp(1, 65535);
    write_str(db, "sync_share_port", &n.to_string())?;
    Ok(n)
}

pub fn get_sync_share_token<P: AsRef<Path>>(db: P) -> rusqlite::Result<Option<String>> {
    Ok(read_str(db, "sync_share_token")?.filter(|s| !s.trim().is_empty()))
}
pub fn set_sync_share_token<P: AsRef<Path>>(
    db: P,
    raw: Option<&str>,
) -> rusqlite::Result<Option<String>> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => {
            write_str(db, "sync_share_token", v)?;
            Ok(Some(v.to_string()))
        }
        None => {
            delete_key(db, "sync_share_token")?;
            Ok(None)
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Budgets {
    pub daily: Option<f64>,
    pub weekly: Option<f64>,
    pub monthly: Option<f64>,
}

pub fn get_budgets<P: AsRef<Path>>(db: P) -> rusqlite::Result<Budgets> {
    let mut out = Budgets::default();
    let c = open(db)?;
    let mut stmt = c.prepare(
        "SELECT k, v FROM plan WHERE k IN ('budget_daily_usd', 'budget_weekly_usd', 'budget_monthly_usd')",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let k: String = r.get(0)?;
        let v: String = r.get(1)?;
        let parsed = v.parse::<f64>().ok().filter(|f| *f > 0.0);
        match k.as_str() {
            "budget_daily_usd" => out.daily = parsed,
            "budget_weekly_usd" => out.weekly = parsed,
            "budget_monthly_usd" => out.monthly = parsed,
            _ => {}
        }
    }
    Ok(out)
}

/// Persist a budget cap. Pass None or 0 to clear it. Returns the
/// resulting value (or None if cleared).
pub fn set_budget<P: AsRef<Path>>(
    db: P,
    key: &str,
    amount: Option<f64>,
) -> rusqlite::Result<Option<f64>> {
    if !BUDGET_KEYS.contains(&key) {
        return Ok(None);
    }
    match amount.filter(|v| *v > 0.0) {
        Some(v) => {
            write_str(db, key, &v.to_string())?;
            Ok(Some(v))
        }
        None => {
            delete_key(db, key)?;
            Ok(None)
        }
    }
}

/// Per-project monthly budget caps. Stored as individual `plan` rows under
/// `budget_project_<slug>_usd` so we can add/remove projects without a
/// schema change.
fn project_cap_key(slug: &str) -> String {
    format!("budget_project_{slug}_usd")
}

/// Persist a per-project cap. Pass `None` or `<= 0` to clear it.
pub fn set_project_budget<P: AsRef<Path>>(
    db: P,
    slug: &str,
    amount: Option<f64>,
) -> rusqlite::Result<Option<f64>> {
    let key = project_cap_key(slug);
    match amount.filter(|v| *v > 0.0) {
        Some(v) => {
            write_str(db, &key, &v.to_string())?;
            Ok(Some(v))
        }
        None => {
            delete_key(db, &key)?;
            Ok(None)
        }
    }
}

/// Enumerate all `(slug, cap_usd)` pairs currently configured.
pub fn list_project_budgets<P: AsRef<Path>>(db: P) -> rusqlite::Result<Vec<(String, f64)>> {
    let c = open(db)?;
    let mut stmt =
        c.prepare("SELECT k, v FROM plan WHERE k LIKE 'budget_project_%_usd' ORDER BY k")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (k, v) = row?;
        if let Some(slug) = k
            .strip_prefix("budget_project_")
            .and_then(|s| s.strip_suffix("_usd"))
        {
            if let Ok(amount) = v.parse::<f64>() {
                if amount > 0.0 {
                    out.push((slug.to_string(), amount));
                }
            }
        }
    }
    Ok(out)
}

/// Read a stored ISO `…Z` timestamp for one of the limit-reset keys.
pub fn get_limit_reset_at<P: AsRef<Path>>(db: P, key: &str) -> rusqlite::Result<Option<String>> {
    if !LIMIT_RESET_KEYS.contains(&key) {
        return Ok(None);
    }
    Ok(read_str(db, key)?.filter(|s| !s.is_empty()))
}

/// Persist or clear a limit-reset timestamp. The python helper canonicalises
/// to `…Z` UTC form; we keep the input verbatim here (callers already pass
/// canonical strings — full ISO normalisation lands with the limits-sync
/// port that needs it).
pub fn set_limit_reset_at<P: AsRef<Path>>(
    db: P,
    key: &str,
    value: Option<&str>,
) -> rusqlite::Result<Option<String>> {
    if !LIMIT_RESET_KEYS.contains(&key) {
        return Ok(None);
    }
    match value.map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => {
            write_str(db, key, v)?;
            Ok(Some(v.to_string()))
        }
        None => {
            delete_key(db, key)?;
            Ok(None)
        }
    }
}

pub fn get_limit_cap_override<P: AsRef<Path>>(db: P, key: &str) -> rusqlite::Result<Option<i64>> {
    if !LIMIT_CAP_KEYS.contains(&key) {
        return Ok(None);
    }
    Ok(read_str(db, key)?
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|n| *n > 0))
}
pub fn set_limit_cap_override<P: AsRef<Path>>(
    db: P,
    key: &str,
    value: Option<i64>,
) -> rusqlite::Result<Option<i64>> {
    if !LIMIT_CAP_KEYS.contains(&key) {
        return Ok(None);
    }
    match value.filter(|n| *n > 0) {
        Some(n) => {
            write_str(db, key, &n.to_string())?;
            Ok(Some(n))
        }
        None => {
            delete_key(db, key)?;
            Ok(None)
        }
    }
}

pub fn get_limits_source<P: AsRef<Path>>(db: P) -> rusqlite::Result<String> {
    Ok(read_str(db, "limits_source")?
        .filter(|v| LIMITS_SOURCES.contains(&v.as_str()))
        .unwrap_or_else(|| DEFAULT_LIMITS_SOURCE.into()))
}

/// True once the user turned live limits on. The switch in Settings stores
/// both keys; neither default says yes. Gates the automatic call to
/// Anthropic and the use of its last answer.
pub fn live_limits_on<P: AsRef<Path>>(db: P) -> rusqlite::Result<bool> {
    Ok(get_limits_enabled(db.as_ref())? && get_limits_source(db)? == "oauth")
}

pub fn set_limits_source<P: AsRef<Path>>(db: P, raw: &str) -> rusqlite::Result<String> {
    let v = if LIMITS_SOURCES.contains(&raw) {
        raw.to_string()
    } else {
        DEFAULT_LIMITS_SOURCE.to_string()
    };
    write_str(db, "limits_source", &v)?;
    Ok(v)
}

/// Server-reported utilization snapshot from the OAuth sync. Each
/// field corresponds to one Anthropic response header; `synced_at` is
/// the wall-clock time we received the response. All fields default
/// to None when no sync has happened yet.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct LimitsServerSnapshot {
    pub five_hour_utilization: Option<f64>,
    pub five_hour_status: Option<String>,
    pub weekly_utilization: Option<f64>,
    pub weekly_status: Option<String>,
    pub synced_at: Option<String>,
}

pub fn get_limits_server_snapshot<P: AsRef<Path>>(db: P) -> rusqlite::Result<LimitsServerSnapshot> {
    let mut out = LimitsServerSnapshot::default();
    let c = open(db)?;
    let mut stmt = c.prepare(
        "SELECT k, v FROM plan WHERE k IN ( \
            'limits_5h_pct_server', \
            'limits_5h_status_server', \
            'limits_weekly_pct_server', \
            'limits_weekly_status_server', \
            'limits_server_synced_at' \
         )",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let k: String = r.get(0)?;
        let v: String = r.get(1)?;
        match k.as_str() {
            "limits_5h_pct_server" => {
                out.five_hour_utilization = v.parse::<f64>().ok().map(|f| f.clamp(0.0, 1.0));
            }
            "limits_5h_status_server" => out.five_hour_status = Some(v),
            "limits_weekly_pct_server" => {
                out.weekly_utilization = v.parse::<f64>().ok().map(|f| f.clamp(0.0, 1.0));
            }
            "limits_weekly_status_server" => out.weekly_status = Some(v),
            "limits_server_synced_at" => out.synced_at = Some(v),
            _ => {}
        }
    }
    Ok(out)
}

/// Atomically replace the server snapshot. `None` fields delete the
/// corresponding row so a partial response from Anthropic doesn't
/// leave stale stale values in place.
pub fn set_limits_server_snapshot<P: AsRef<Path>>(
    db: P,
    snap: &LimitsServerSnapshot,
) -> rusqlite::Result<()> {
    let p = db.as_ref();
    write_or_delete_f64(p, "limits_5h_pct_server", snap.five_hour_utilization)?;
    write_or_delete_str(
        p,
        "limits_5h_status_server",
        snap.five_hour_status.as_deref(),
    )?;
    write_or_delete_f64(p, "limits_weekly_pct_server", snap.weekly_utilization)?;
    write_or_delete_str(
        p,
        "limits_weekly_status_server",
        snap.weekly_status.as_deref(),
    )?;
    write_or_delete_str(p, "limits_server_synced_at", snap.synced_at.as_deref())?;
    Ok(())
}

fn write_or_delete_str<P: AsRef<Path>>(
    db: P,
    key: &str,
    value: Option<&str>,
) -> rusqlite::Result<()> {
    match value.map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => write_str(db, key, v),
        None => delete_key(db, key),
    }
}

fn write_or_delete_f64<P: AsRef<Path>>(
    db: P,
    key: &str,
    value: Option<f64>,
) -> rusqlite::Result<()> {
    match value {
        Some(v) => write_str(db, key, &v.to_string()),
        None => delete_key(db, key),
    }
}

#[derive(Debug, Default)]
pub struct LimitsSyncMeta {
    pub last_sync_at: Option<String>,
    pub last_sync_status: Option<String>,
}

pub fn get_limits_sync_meta<P: AsRef<Path>>(db: P) -> rusqlite::Result<LimitsSyncMeta> {
    let mut out = LimitsSyncMeta::default();
    let c = open(db)?;
    let mut stmt = c.prepare(
        "SELECT k, v FROM plan WHERE k IN ('limits_last_sync_at', 'limits_last_sync_status')",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let k: String = r.get(0)?;
        let v: String = r.get(1)?;
        match k.as_str() {
            "limits_last_sync_at" => out.last_sync_at = Some(v),
            "limits_last_sync_status" => out.last_sync_status = Some(v),
            _ => {}
        }
    }
    Ok(out)
}
