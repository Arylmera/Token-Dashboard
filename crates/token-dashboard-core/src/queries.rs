//! Aggregation queries that power the dashboard tabs.
//!
//! Phase 2 port of the read paths in `token_dashboard/db/queries.py`. The
//! python module reads from `messages_all` / `tool_calls_all` UNION-ALL
//! views; we read directly from `messages` / `tool_calls` for now —
//! identical output when no attached sources are present (the python view
//! is a passthrough in that case). The ATTACH layer ports in a follow-up
//! commit.
//!
//! Pricing-derived fields (cost_usd) are emitted as 0.0 placeholders here
//! and filled in by the caller once the `pricing.json` port lands.

use std::collections::HashMap;
use std::ops::Deref;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use crate::rollup::Source;
use rusqlite::{Connection, Row};
use serde::{Deserialize, Serialize};

/// The prompts the user typed: what every "turns" figure counts. Tool results
/// are `user` rows too (nine in ten), and subagent prompts are sidechains.
const TYPED_PROMPTS: &str = "messages INDEXED BY idx_messages_prompts \
     WHERE type='user' AND prompt_text IS NOT NULL AND is_sidechain = 0";

/// Provider filter for [`TYPED_PROMPTS`]. Its index has no provider column, and
/// a session has one provider: ask the rollup instead of the wide rows.
fn prompts_provider_clause(filter: Option<&str>) -> (String, Vec<String>) {
    let (clause, args) = provider_clause(filter);
    if clause.is_empty() {
        return (clause, args);
    }
    let sql =
        format!(" AND session_id IN (SELECT session_id FROM usage_hourly WHERE 1=1 {clause})");
    (sql, args)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OverviewTotals {
    pub sessions: i64,
    /// Typed prompts, see [`TYPED_PROMPTS`].
    pub turns: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_create_5m_tokens: i64,
    pub cache_create_1h_tokens: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectRow {
    pub project_slug: String,
    pub project_name: String,
    pub sessions: i64,
    /// Every `user` row, tool results included: no index gives the typed
    /// prompts per project, and no view shows this figure.
    pub turns: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub billable_tokens: i64,
    pub cache_read_tokens: i64,
    pub last_active: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolRow {
    pub tool_name: String,
    pub calls: i64,
    pub result_tokens: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyRow {
    pub day: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_create_tokens: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelRow {
    pub model: String,
    pub turns: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_create_5m_tokens: i64,
    pub cache_create_1h_tokens: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagRow {
    pub tag: String,
    pub sessions: i64,
}

/// Per-(tag, model) aggregation row used by `/api/tags-summary`. The CLI
/// layer composes cost from these via `pricing::cost_for` so this stays a
/// pure SQL aggregation with no pricing dep — same split used by
/// `model_breakdown`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagAggregateRow {
    pub tag: String,
    pub model: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_create_5m_tokens: i64,
    pub cache_create_1h_tokens: i64,
    pub first_seen: Option<String>,
    pub last_seen: Option<String>,
}

/// Per-tag distinct-session count, returned alongside [`TagAggregateRow`]
/// so callers don't double-count sessions that span multiple models.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagSessionCount {
    pub tag: String,
    pub sessions: i64,
}

/// Build a `WHERE timestamp` clause + parameter list from optional
/// since/until ISO strings. Mirrors python `_range_clause`.
fn range_clause(since: Option<&str>, until: Option<&str>, col: &str) -> (String, Vec<String>) {
    let mut parts: Vec<String> = Vec::new();
    let mut args: Vec<String> = Vec::new();
    if let Some(s) = since {
        parts.push(format!("{col} >= ?"));
        args.push(s.to_string());
    }
    if let Some(u) = until {
        parts.push(format!("{col} < ?"));
        args.push(u.to_string());
    }
    let clause = if parts.is_empty() {
        String::new()
    } else {
        format!(" AND {}", parts.join(" AND "))
    };
    (clause, args)
}

/// Build a `WHERE provider` clause + parameter list. `None` or the sentinel
/// `"all"` returns `("", [])` so existing call sites are no-ops — useful
/// during the v4.1 rollout when only Claude data exists.
///
/// Multi-provider lookups (`"claude,codex"`) split on commas; whitespace is
/// trimmed and empty segments are dropped.
fn provider_clause(filter: Option<&str>) -> (String, Vec<String>) {
    provider_clause_on("provider", filter)
}

/// Same as [`provider_clause`] but accepts a qualified column reference
/// (e.g. `"m.provider"` or `"tc.provider"`). Used when a query joins
/// multiple tables that both carry a `provider` column.
fn provider_clause_on(col: &str, filter: Option<&str>) -> (String, Vec<String>) {
    let raw = match filter {
        Some(s) if !s.is_empty() && !s.eq_ignore_ascii_case("all") => s,
        _ => return (String::new(), Vec::new()),
    };
    let ids: Vec<String> = raw
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if ids.is_empty() {
        return (String::new(), Vec::new());
    }
    let placeholders = vec!["?"; ids.len()].join(",");
    let clause = format!(" AND {col} IN ({placeholders})");
    (clause, ids)
}

/// Process-wide pool of tuned read-only connections, keyed by DB path.
///
/// A fresh `Connection::open` plus the PRAGMA batch (WAL, mmap, cache) costs
/// real time, and the day view alone opens six connections per click.
/// Reusing connections keeps that setup — and the page cache — warm.
static READ_POOL: OnceLock<Mutex<HashMap<String, Vec<Connection>>>> = OnceLock::new();
const MAX_POOLED_PER_PATH: usize = 8;

fn read_pool() -> &'static Mutex<HashMap<String, Vec<Connection>>> {
    READ_POOL.get_or_init(|| Mutex::new(HashMap::new()))
}

/// A checked-out read connection that returns itself to the pool on drop.
/// `Deref`s to `Connection`, so callers use it exactly like one.
pub(crate) struct PooledConn {
    conn: Option<Connection>,
    key: String,
}

impl Deref for PooledConn {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        // Always Some until drop; the Option only exists so Drop can move out.
        self.conn
            .as_ref()
            .expect("pooled connection already returned")
    }
}

impl Drop for PooledConn {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            if let Ok(mut pool) = read_pool().lock() {
                let slot = pool.entry(std::mem::take(&mut self.key)).or_default();
                if slot.len() < MAX_POOLED_PER_PATH {
                    slot.push(conn);
                }
            }
        }
    }
}

/// `WITH` prefix naming the calls whose result row reports an error since
/// `?1`: join `failed` on `(session_id, use_id)`. The scanner writes the error
/// on that row only. A join, because `(a, b) IN (subquery)` is ten times slower.
pub(crate) const WITH_FAILED: &str = "WITH failed AS MATERIALIZED ( \
     SELECT DISTINCT session_id, use_id \
     FROM tool_calls INDEXED BY idx_tools_usage \
     WHERE timestamp >= ?1 AND tool_name = '_tool_result' \
       AND is_error = 1 AND use_id IS NOT NULL) ";

pub(crate) fn open_ro<P: AsRef<Path>>(db: P) -> rusqlite::Result<PooledConn> {
    let key = db.as_ref().to_string_lossy().into_owned();
    if let Ok(mut pool) = read_pool().lock() {
        if let Some(conn) = pool.get_mut(&key).and_then(Vec::pop) {
            return Ok(PooledConn {
                conn: Some(conn),
                key,
            });
        }
    }
    let c = Connection::open(db.as_ref())?;
    crate::db::tune(&c)?;
    Ok(PooledConn { conn: Some(c), key })
}

/// The last local midnight, as a stored timestamp.
pub fn local_midnight() -> rusqlite::Result<String> {
    Connection::open_in_memory()?.query_row(
        "SELECT strftime('%Y-%m-%dT%H:%M:%fZ', 'now', 'localtime', 'start of day', 'utc')",
        [],
        |r| r.get(0),
    )
}

pub fn overview_totals<P: AsRef<Path>>(
    db: P,
    since: Option<&str>,
    until: Option<&str>,
    provider: Option<&str>,
) -> rusqlite::Result<OverviewTotals> {
    let (rng, mut args) = range_clause(since, until, "timestamp");
    let (prov, prov_args) = provider_clause(provider);
    args.extend(prov_args.iter().cloned());
    let c = open_ro(db)?;
    let (of_provider, _) = prompts_provider_clause(provider);
    let turns: i64 = c.query_row(
        &format!("SELECT COUNT(*) FROM {TYPED_PROMPTS} {rng}{of_provider}"),
        rusqlite::params_from_iter(args.iter()),
        |r| r.get(0),
    )?;
    let (src, since, until) = Source::for_range(since, until);
    let (rng, mut args) = range_clause(since, until, src.ts);
    args.extend(prov_args);
    let sql = format!(
        "SELECT COUNT(DISTINCT session_id) AS sessions, \
                COALESCE(SUM(input_tokens),0)            AS input_tokens, \
                COALESCE(SUM(output_tokens),0)           AS output_tokens, \
                COALESCE(SUM(cache_read_tokens),0)       AS cache_read_tokens, \
                COALESCE(SUM(cache_create_5m_tokens),0)  AS cache_create_5m_tokens, \
                COALESCE(SUM(cache_create_1h_tokens),0)  AS cache_create_1h_tokens \
         FROM {table} WHERE 1=1 {rng}{prov}",
        table = src.table,
    );
    let totals = c.query_row(&sql, rusqlite::params_from_iter(args.iter()), |r| {
        Ok(OverviewTotals {
            sessions: nullable_i64(r, 0)?,
            turns,
            input_tokens: r.get(1)?,
            output_tokens: r.get(2)?,
            cache_read_tokens: r.get(3)?,
            cache_create_5m_tokens: r.get(4)?,
            cache_create_1h_tokens: r.get(5)?,
        })
    })?;
    Ok(totals)
}

fn nullable_i64(r: &Row, idx: usize) -> rusqlite::Result<i64> {
    let v: Option<i64> = r.get(idx)?;
    Ok(v.unwrap_or(0))
}

pub fn model_breakdown<P: AsRef<Path>>(
    db: P,
    since: Option<&str>,
    until: Option<&str>,
    provider: Option<&str>,
) -> rusqlite::Result<Vec<ModelRow>> {
    let (src, since, until) = Source::for_range(since, until);
    let (rng, mut args) = range_clause(since, until, src.ts);
    let (prov, prov_args) = provider_clause(provider);
    args.extend(prov_args);
    let sql = format!(
        "SELECT COALESCE({model}, 'unknown') AS model, \
                SUM({n}) AS turns, \
                COALESCE(SUM(input_tokens),0)            AS input_tokens, \
                COALESCE(SUM(output_tokens),0)           AS output_tokens, \
                COALESCE(SUM(cache_read_tokens),0)       AS cache_read_tokens, \
                COALESCE(SUM(cache_create_5m_tokens),0)  AS cache_create_5m_tokens, \
                COALESCE(SUM(cache_create_1h_tokens),0)  AS cache_create_1h_tokens \
         FROM {table} \
         WHERE type='assistant' {rng}{prov} \
         GROUP BY {model} \
         ORDER BY (input_tokens + output_tokens + cache_create_5m_tokens + cache_create_1h_tokens) DESC",
        model = src.model,
        n = src.n,
        table = src.table,
    );
    let c = open_ro(db)?;
    let mut stmt = c.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
        Ok(ModelRow {
            model: r.get(0)?,
            turns: r.get(1)?,
            input_tokens: r.get(2)?,
            output_tokens: r.get(3)?,
            cache_read_tokens: r.get(4)?,
            cache_create_5m_tokens: r.get(5)?,
            cache_create_1h_tokens: r.get(6)?,
        })
    })?;
    rows.collect()
}

pub fn project_summary<P: AsRef<Path>>(
    db: P,
    since: Option<&str>,
    until: Option<&str>,
    provider: Option<&str>,
) -> rusqlite::Result<Vec<ProjectRow>> {
    let (src, since, until) = Source::for_range(since, until);
    let (rng, mut args) = range_clause(since, until, src.ts);
    let (prov, prov_args) = provider_clause(provider);
    args.extend(prov_args);
    let sql = format!(
        "SELECT project_slug, \
                COUNT(DISTINCT session_id) AS sessions, \
                SUM(CASE WHEN type='user' THEN {n} ELSE 0 END) AS turns, \
                COALESCE(SUM(input_tokens), 0)  AS input_tokens, \
                COALESCE(SUM(output_tokens), 0) AS output_tokens, \
                COALESCE(SUM(input_tokens),0)+COALESCE(SUM(output_tokens),0) \
                  +COALESCE(SUM(cache_create_5m_tokens),0)+COALESCE(SUM(cache_create_1h_tokens),0) AS billable_tokens, \
                COALESCE(SUM(cache_read_tokens),0) AS cache_read_tokens, \
                MAX({last_ts}) AS last_active \
         FROM {table} \
         WHERE 1=1 {rng}{prov} \
         GROUP BY project_slug \
         ORDER BY billable_tokens DESC",
        n = src.n,
        last_ts = src.last_ts,
        table = src.table,
    );
    let c = open_ro(db)?;
    let mut stmt = c.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
        let slug: String = r.get(0)?;
        Ok(ProjectRow {
            // best_project_name port lives with the cwd-resolution work in
            // Phase 2 follow-up. Until then, surface the slug verbatim.
            project_name: slug.clone(),
            project_slug: slug,
            sessions: nullable_i64(r, 1)?,
            turns: nullable_i64(r, 2)?,
            input_tokens: r.get(3)?,
            output_tokens: r.get(4)?,
            billable_tokens: r.get(5)?,
            cache_read_tokens: r.get(6)?,
            last_active: r.get(7)?,
        })
    })?;
    rows.collect()
}

pub fn tool_token_breakdown<P: AsRef<Path>>(
    db: P,
    since: Option<&str>,
    until: Option<&str>,
    provider: Option<&str>,
) -> rusqlite::Result<Vec<ToolRow>> {
    let (rng, mut args) = range_clause(since, until, "tc.timestamp");
    let (prov, prov_args) = provider_clause_on("tc.provider", provider);
    args.extend(prov_args);
    let sql = format!(
        "SELECT tc.tool_name AS tool_name, \
                COUNT(*) AS calls, \
                COALESCE(SUM(tr.result_tokens),0) AS result_tokens \
         FROM tool_calls tc INDEXED BY idx_tools_usage \
         LEFT JOIN tool_calls tr INDEXED BY idx_tools_result \
                ON tr.tool_name = '_tool_result' \
               AND tr.session_id = tc.session_id \
               AND tr.use_id = tc.use_id \
         WHERE tc.tool_name != '_tool_result' {rng}{prov} \
         GROUP BY tc.tool_name \
         ORDER BY calls DESC"
    );
    let c = open_ro(db)?;
    let mut stmt = c.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
        Ok(ToolRow {
            tool_name: r.get(0)?,
            calls: r.get(1)?,
            result_tokens: r.get(2)?,
        })
    })?;
    rows.collect()
}

pub fn daily_token_breakdown<P: AsRef<Path>>(
    db: P,
    since: Option<&str>,
    until: Option<&str>,
    provider: Option<&str>,
) -> rusqlite::Result<Vec<DailyRow>> {
    let (src, since, until) = Source::for_range(since, until);
    let (rng, mut args) = range_clause(since, until, src.ts);
    let (prov, prov_args) = provider_clause(provider);
    args.extend(prov_args);
    let sql = format!(
        "SELECT substr({ts}, 1, 10) AS day, \
                COALESCE(SUM(input_tokens),0)      AS input_tokens, \
                COALESCE(SUM(output_tokens),0)     AS output_tokens, \
                COALESCE(SUM(cache_read_tokens),0) AS cache_read_tokens, \
                COALESCE(SUM(cache_create_5m_tokens),0) \
                  + COALESCE(SUM(cache_create_1h_tokens),0) AS cache_create_tokens \
         FROM {table} \
         WHERE {ts} IS NOT NULL {rng}{prov} \
         GROUP BY day \
         ORDER BY day ASC",
        ts = src.ts,
        table = src.table,
    );
    let c = open_ro(db)?;
    let mut stmt = c.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
        Ok(DailyRow {
            day: r.get(0)?,
            input_tokens: r.get(1)?,
            output_tokens: r.get(2)?,
            cache_read_tokens: r.get(3)?,
            cache_create_tokens: r.get(4)?,
        })
    })?;
    rows.collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyModelRow {
    pub day: String,
    pub model: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_create_5m_tokens: i64,
    pub cache_create_1h_tokens: i64,
}

/// Token sums per project and model, to price each project.
#[derive(Debug, Clone)]
pub struct ProjectModelUsage {
    pub project_slug: String,
    pub model: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_create_5m_tokens: i64,
    pub cache_create_1h_tokens: i64,
}

pub fn project_model_usage<P: AsRef<Path>>(
    db: P,
    since: Option<&str>,
    until: Option<&str>,
    provider: Option<&str>,
) -> rusqlite::Result<Vec<ProjectModelUsage>> {
    let (src, since, until) = Source::for_range(since, until);
    let (rng, mut args) = range_clause(since, until, src.ts);
    let (prov, prov_args) = provider_clause(provider);
    args.extend(prov_args);
    let sql = format!(
        "SELECT project_slug, COALESCE({model}, '(unknown)'), \
                COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0), \
                COALESCE(SUM(cache_read_tokens),0), COALESCE(SUM(cache_create_5m_tokens),0), \
                COALESCE(SUM(cache_create_1h_tokens),0) \
         FROM {table} WHERE type = 'assistant' {rng}{prov} \
         GROUP BY project_slug, {model} ORDER BY 1, 2",
        model = src.model,
        table = src.table,
    );
    let c = open_ro(db)?;
    let mut stmt = c.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
        Ok(ProjectModelUsage {
            project_slug: r.get(0)?,
            model: r.get(1)?,
            input_tokens: r.get(2)?,
            output_tokens: r.get(3)?,
            cache_read_tokens: r.get(4)?,
            cache_create_5m_tokens: r.get(5)?,
            cache_create_1h_tokens: r.get(6)?,
        })
    })?;
    rows.collect()
}

pub fn daily_model_breakdown<P: AsRef<Path>>(
    db: P,
    since: Option<&str>,
    until: Option<&str>,
    provider: Option<&str>,
) -> rusqlite::Result<Vec<DailyModelRow>> {
    let (src, since, until) = Source::for_range(since, until);
    let (rng, mut args) = range_clause(since, until, src.ts);
    let (prov, prov_args) = provider_clause(provider);
    args.extend(prov_args);
    let sql = format!(
        "SELECT substr({ts}, 1, 10) AS day, COALESCE({model}, '(unknown)') AS model, \
                COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0), \
                COALESCE(SUM(cache_read_tokens),0), COALESCE(SUM(cache_create_5m_tokens),0), \
                COALESCE(SUM(cache_create_1h_tokens),0) \
         FROM {table} WHERE type = 'assistant' AND {ts} IS NOT NULL {rng}{prov} \
         GROUP BY day, {model} ORDER BY day ASC, model ASC",
        ts = src.ts,
        model = src.model,
        table = src.table,
    );
    let c = open_ro(db)?;
    let mut stmt = c.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
        Ok(DailyModelRow {
            day: r.get(0)?,
            model: r.get(1)?,
            input_tokens: r.get(2)?,
            output_tokens: r.get(3)?,
            cache_read_tokens: r.get(4)?,
            cache_create_5m_tokens: r.get(5)?,
            cache_create_1h_tokens: r.get(6)?,
        })
    })?;
    rows.collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HourlyRow {
    pub hour_ago: i64,
    pub model: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_create_5m_tokens: i64,
    pub cache_create_1h_tokens: i64,
}

pub fn hourly_breakdown<P: AsRef<Path>>(
    db: P,
    hours: i64,
    provider: Option<&str>,
) -> rusqlite::Result<Vec<HourlyRow>> {
    let c = open_ro(db)?;
    let cutoff = format!("-{} hours", hours.max(1));
    let (prov, prov_args) = provider_clause(provider);
    let sql = format!(
        "SELECT CAST((strftime('%s','now') - strftime('%s', timestamp)) / 3600 AS INT) AS hour_ago, \
                COALESCE(model, 'unknown') AS model, \
                COALESCE(SUM(input_tokens),0)            AS input_tokens, \
                COALESCE(SUM(output_tokens),0)           AS output_tokens, \
                COALESCE(SUM(cache_read_tokens),0)       AS cache_read_tokens, \
                COALESCE(SUM(cache_create_5m_tokens),0)  AS cache_create_5m_tokens, \
                COALESCE(SUM(cache_create_1h_tokens),0)  AS cache_create_1h_tokens \
         FROM messages INDEXED BY idx_messages_usage \
         WHERE type='assistant' AND timestamp IS NOT NULL \
           AND timestamp >= strftime('%Y-%m-%dT%H:%M:%fZ', 'now', ?){prov} \
         GROUP BY hour_ago, model"
    );
    let mut stmt = c.prepare(&sql)?;
    let mut args: Vec<String> = vec![cutoff];
    args.extend(prov_args);
    let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
        Ok(HourlyRow {
            hour_ago: r.get(0)?,
            model: r.get(1)?,
            input_tokens: r.get(2)?,
            output_tokens: r.get(3)?,
            cache_read_tokens: r.get(4)?,
            cache_create_5m_tokens: r.get(5)?,
            cache_create_1h_tokens: r.get(6)?,
        })
    })?;
    rows.collect()
}

/// One (weekday, hour) bucket of the activity heatmap. `dow` follows
/// SQLite's `strftime('%w')` convention (0 = Sunday … 6 = Saturday) and
/// `hour` is 0–23. Both are computed in the machine's local timezone so
/// the heatmap matches the user's wall clock.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeatmapCell {
    pub dow: i64,
    pub hour: i64,
    pub turns: i64,
}

/// User-prompt ("turn") counts bucketed by local weekday and hour over the
/// last `days` days. A turn is one typed prompt — the same unit
/// `recent_sessions` reports. Aggregated entirely in SQL with no row cap so
/// the heatmap reflects the whole window, not just the most recent sessions.
pub fn activity_heatmap<P: AsRef<Path>>(
    db: P,
    days: i64,
    provider: Option<&str>,
) -> rusqlite::Result<Vec<HeatmapCell>> {
    let c = open_ro(db)?;
    let cutoff = format!("-{} days", days.max(1));
    let (prov, prov_args) = prompts_provider_clause(provider);
    let sql = format!(
        "SELECT CAST(strftime('%w', timestamp, 'localtime') AS INTEGER) AS dow, \
                CAST(strftime('%H', timestamp, 'localtime') AS INTEGER) AS hour, \
                COUNT(*) AS turns \
         FROM {TYPED_PROMPTS} \
           AND timestamp >= strftime('%Y-%m-%dT%H:%M:%fZ', 'now', ?){prov} \
         GROUP BY dow, hour"
    );
    let mut stmt = c.prepare(&sql)?;
    let mut args: Vec<String> = vec![cutoff];
    args.extend(prov_args);
    let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
        Ok(HeatmapCell {
            dow: r.get(0)?,
            hour: r.get(1)?,
            turns: r.get(2)?,
        })
    })?;
    rows.collect()
}

pub const PLAN_TOOLS: &[&str] = &[
    "Read",
    "Grep",
    "Glob",
    "WebSearch",
    "WebFetch",
    "Task",
    "Skill",
];
pub const EXECUTE_TOOLS: &[&str] = &["Edit", "Write", "MultiEdit", "NotebookEdit", "Bash"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhaseSplitRow {
    pub uuid: String,
    pub model: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_create_5m_tokens: i64,
    pub cache_create_1h_tokens: i64,
    pub plan_n: i64,
    pub exec_n: i64,
    pub other_n: i64,
}

pub fn phase_split<P: AsRef<Path>>(
    db: P,
    since: Option<&str>,
    until: Option<&str>,
    provider: Option<&str>,
) -> rusqlite::Result<Vec<PhaseSplitRow>> {
    let (rng, mut args) = range_clause(since, until, "m.timestamp");
    let (prov, prov_args) = provider_clause_on("m.provider", provider);
    args.extend(prov_args);
    // Tool counts are grouped first, over the same window: a lookup per message
    // is a random read each on a cold cache. Only the lower bound applies there,
    // since a tool call is never older than its message but may be newer.
    let tools_since = since.unwrap_or("");
    let plan_in = vec!["?"; PLAN_TOOLS.len()].join(",");
    let exec_in = vec!["?"; EXECUTE_TOOLS.len()].join(",");
    let sql = format!(
        "SELECT m.uuid, m.model, \
                COALESCE(m.input_tokens,0) AS input_tokens, \
                COALESCE(m.output_tokens,0) AS output_tokens, \
                COALESCE(m.cache_read_tokens,0) AS cache_read_tokens, \
                COALESCE(m.cache_create_5m_tokens,0) AS cache_create_5m_tokens, \
                COALESCE(m.cache_create_1h_tokens,0) AS cache_create_1h_tokens, \
                t.plan_n, t.exec_n, t.other_n \
         FROM messages m INDEXED BY idx_messages_usage \
         LEFT JOIN ( \
            SELECT message_uuid, \
                   SUM(tool_name IN ({plan_in})) AS plan_n, \
                   SUM(tool_name IN ({exec_in})) AS exec_n, \
                   SUM(tool_name NOT IN ({plan_in}) AND tool_name NOT IN ({exec_in})) AS other_n \
            FROM tool_calls INDEXED BY idx_tools_usage \
            WHERE tool_name != '_tool_result' AND timestamp >= ? \
            GROUP BY message_uuid \
         ) t ON t.message_uuid = m.uuid \
         WHERE m.type='assistant' AND m.is_sidechain = 0 {rng}{prov}"
    );

    // Param order: PLAN_TOOLS, EXECUTE_TOOLS, PLAN_TOOLS, EXECUTE_TOOLS, tools_since, then range args.
    let mut params: Vec<&dyn rusqlite::ToSql> = Vec::new();
    for s in PLAN_TOOLS {
        params.push(s);
    }
    for s in EXECUTE_TOOLS {
        params.push(s);
    }
    for s in PLAN_TOOLS {
        params.push(s);
    }
    for s in EXECUTE_TOOLS {
        params.push(s);
    }
    params.push(&tools_since);
    params.extend(args.iter().map(|s| s as &dyn rusqlite::ToSql));

    let c = open_ro(db)?;
    let mut stmt = c.prepare(&sql)?;
    let rows = stmt.query_map(params.as_slice(), |r| {
        Ok(PhaseSplitRow {
            uuid: r.get(0)?,
            model: r.get(1)?,
            input_tokens: r.get(2)?,
            output_tokens: r.get(3)?,
            cache_read_tokens: r.get(4)?,
            cache_create_5m_tokens: r.get(5)?,
            cache_create_1h_tokens: r.get(6)?,
            plan_n: nullable_i64(r, 7)?,
            exec_n: nullable_i64(r, 8)?,
            other_n: nullable_i64(r, 9)?,
        })
    })?;
    rows.collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExpensivePromptRow {
    pub user_uuid: String,
    pub session_id: String,
    pub project_slug: String,
    pub timestamp: String,
    pub prompt_text: Option<String>,
    pub prompt_chars: Option<i64>,
    pub assistant_uuid: String,
    pub model: Option<String>,
    pub billable_tokens: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_create_5m_tokens: i64,
    pub cache_create_1h_tokens: i64,
    pub cache_read_tokens: i64,
}

/// User prompt joined with the immediately-following assistant turn's
/// tokens. `sort` is "tokens" (default — largest billable first) or
/// "recent" (newest first). `q` is an optional FTS5 MATCH expression that
/// restricts results to user prompts whose `prompt_text` matches.
/// Mirrors python `expensive_prompts`.
pub fn expensive_prompts<P: AsRef<Path>>(
    db: P,
    limit: i64,
    sort: &str,
    since: Option<&str>,
    until: Option<&str>,
    q: Option<&str>,
    provider: Option<&str>,
) -> rusqlite::Result<Vec<ExpensivePromptRow>> {
    let order = if sort == "recent" {
        "u.timestamp DESC"
    } else {
        "billable_tokens DESC"
    };
    let (rng, mut args) = range_clause(since, until, "u.timestamp");
    // Filter on the assistant turn's provider — that's where the cost
    // lands. Filtering the user prompt's provider would also work in
    // practice (a session is single-provider today) but pinning to the
    // assistant turn matches how the cost columns are computed below.
    let (prov, prov_args) = provider_clause_on("a.provider", provider);
    let fts_clause = if q.map(|s| !s.trim().is_empty()).unwrap_or(false) {
        args.push(q.unwrap().trim().to_string());
        " AND u.rowid IN (SELECT rowid FROM messages_fts WHERE messages_fts MATCH ?) "
    } else {
        ""
    };
    args.extend(prov_args);
    // Pair each user prompt with the *first* assistant turn after it in the
    // same session and sidechain. The earlier `a.parent_uuid = u.uuid` join
    // is unreliable because streaming-snapshot dedup evicts uuids that later
    // messages still reference (see CLAUDE.md note on dedup keys).
    //
    // Ranking runs on indexes alone; prompt text is read for the LIMIT
    // winners only. Both indexes are named and the join order fixed (CROSS
    // JOIN): left alone the planner starts from every assistant turn (75 s
    // for 30 days on a 2M-message history).
    let sql = format!(
        "WITH top AS ( \
           SELECT u.rowid AS u_id, a.rowid AS a_id, \
                  COALESCE(a.input_tokens,0)+COALESCE(a.output_tokens,0) \
                    +COALESCE(a.cache_create_5m_tokens,0)+COALESCE(a.cache_create_1h_tokens,0) AS billable_tokens \
             FROM messages u INDEXED BY idx_messages_prompts \
            CROSS JOIN messages a INDEXED BY idx_messages_usage \
               ON a.session_id = u.session_id \
              AND a.type = 'assistant' \
              AND a.is_sidechain = u.is_sidechain \
              AND a.timestamp = ( \
                    SELECT MIN(a2.timestamp) FROM messages a2 \
                     WHERE a2.session_id = u.session_id \
                       AND a2.type = 'assistant' \
                       AND a2.is_sidechain = u.is_sidechain \
                       AND a2.timestamp > u.timestamp \
                  ) \
            WHERE u.type='user' AND u.prompt_text IS NOT NULL {rng} {fts_clause}{prov} \
            ORDER BY {order} \
            LIMIT {limit}) \
         SELECT u.uuid AS user_uuid, u.session_id, u.project_slug, u.timestamp, \
                u.prompt_text, u.prompt_chars, \
                a.uuid AS assistant_uuid, a.model, \
                top.billable_tokens, \
                COALESCE(a.input_tokens,0) AS input_tokens, \
                COALESCE(a.output_tokens,0) AS output_tokens, \
                COALESCE(a.cache_create_5m_tokens,0) AS cache_create_5m_tokens, \
                COALESCE(a.cache_create_1h_tokens,0) AS cache_create_1h_tokens, \
                COALESCE(a.cache_read_tokens,0) AS cache_read_tokens \
           FROM top \
           JOIN messages u ON u.rowid = top.u_id \
           JOIN messages a ON a.rowid = top.a_id \
          ORDER BY {order}"
    );
    let c = open_ro(db)?;
    let mut stmt = c.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
        Ok(ExpensivePromptRow {
            user_uuid: r.get(0)?,
            session_id: r.get(1)?,
            project_slug: r.get(2)?,
            timestamp: r.get(3)?,
            prompt_text: r.get(4)?,
            prompt_chars: r.get(5)?,
            assistant_uuid: r.get(6)?,
            model: r.get(7)?,
            billable_tokens: r.get(8)?,
            input_tokens: r.get(9)?,
            output_tokens: r.get(10)?,
            cache_create_5m_tokens: r.get(11)?,
            cache_create_1h_tokens: r.get(12)?,
            cache_read_tokens: r.get(13)?,
        })
    })?;
    rows.collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillRow {
    pub skill: String,
    pub invocations: i64,
    pub sessions: i64,
    pub last_used: Option<String>,
}

pub fn skill_breakdown<P: AsRef<Path>>(
    db: P,
    since: Option<&str>,
    until: Option<&str>,
    provider: Option<&str>,
) -> rusqlite::Result<Vec<SkillRow>> {
    let (rng, mut args) = range_clause(since, until, "timestamp");
    let (prov, prov_args) = provider_clause(provider);
    args.extend(prov_args);
    let sql = format!(
        "SELECT target AS skill, \
                COUNT(*) AS invocations, \
                COUNT(DISTINCT session_id) AS sessions, \
                MAX(timestamp) AS last_used \
         FROM tool_calls INDEXED BY idx_tools_usage \
         WHERE tool_name = 'Skill' AND target IS NOT NULL AND target != '' {rng}{prov} \
         GROUP BY target \
         ORDER BY invocations DESC"
    );
    let c = open_ro(db)?;
    let mut stmt = c.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
        Ok(SkillRow {
            skill: r.get(0)?,
            invocations: r.get(1)?,
            sessions: r.get(2)?,
            last_used: r.get(3)?,
        })
    })?;
    rows.collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionTurn {
    pub uuid: String,
    pub parent_uuid: Option<String>,
    #[serde(rename = "type")]
    pub type_: String,
    pub timestamp: String,
    pub model: Option<String>,
    pub is_sidechain: i64,
    pub agent_id: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_create_5m_tokens: i64,
    pub cache_create_1h_tokens: i64,
    pub prompt_text: Option<String>,
    pub prompt_chars: Option<i64>,
    pub tool_calls_json: Option<String>,
    pub project_slug: String,
    pub cwd: Option<String>,
}

pub fn session_turns<P: AsRef<Path>>(
    db: P,
    session_id: &str,
) -> rusqlite::Result<Vec<SessionTurn>> {
    let c = open_ro(db)?;
    let mut stmt = c.prepare(
        "SELECT uuid, parent_uuid, type, timestamp, model, is_sidechain, agent_id, \
                input_tokens, output_tokens, cache_read_tokens, \
                cache_create_5m_tokens, cache_create_1h_tokens, \
                prompt_text, prompt_chars, tool_calls_json, project_slug, cwd \
         FROM messages \
         WHERE session_id = ? \
         ORDER BY timestamp ASC",
    )?;
    let rows = stmt.query_map([session_id], |r| {
        Ok(SessionTurn {
            uuid: r.get(0)?,
            parent_uuid: r.get(1)?,
            type_: r.get(2)?,
            timestamp: r.get(3)?,
            model: r.get(4)?,
            is_sidechain: r.get(5)?,
            agent_id: r.get(6)?,
            input_tokens: r.get(7)?,
            output_tokens: r.get(8)?,
            cache_read_tokens: r.get(9)?,
            cache_create_5m_tokens: r.get(10)?,
            cache_create_1h_tokens: r.get(11)?,
            prompt_text: r.get(12)?,
            prompt_chars: r.get(13)?,
            tool_calls_json: r.get(14)?,
            project_slug: r.get(15)?,
            cwd: r.get(16)?,
        })
    })?;
    rows.collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRow {
    pub session_id: String,
    pub project_slug: String,
    pub project_name: String,
    pub started: Option<String>,
    pub ended: Option<String>,
    /// Typed prompts, see [`TYPED_PROMPTS`].
    pub turns: i64,
    pub tokens: i64,
}

/// Recent sessions ordered by latest activity. A negative `limit` returns all.
///
/// Mirrors python `recent_sessions(order_by="recent")`. Cost, tags, and
/// `first_prompt` are filled in by the caller (the cli endpoint) using
/// pricing + session_tags lookups; this query stays narrow on purpose so
/// it works without the pricing crate dependency.
pub fn recent_sessions<P: AsRef<Path>>(
    db: P,
    limit: i64,
    since: Option<&str>,
    until: Option<&str>,
    tag: Option<&str>,
    provider: Option<&str>,
) -> rusqlite::Result<Vec<SessionRow>> {
    let c = open_ro(db)?;
    let (rng, args) = range_clause(since, until, "timestamp");
    let turns: HashMap<String, i64> = c
        .prepare(&format!(
            "SELECT session_id, COUNT(*) FROM {TYPED_PROMPTS} {rng} GROUP BY session_id"
        ))?
        .query_map(rusqlite::params_from_iter(args.iter()), |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let (src, since, until) = Source::for_range(since, until);
    let (rng, args) = range_clause(since, until, src.ts);
    let (prov, prov_args) = provider_clause_on("m.provider", provider);
    let (tag_join, tag_filter) = if tag.is_some() {
        (
            "JOIN session_tags st ON st.session_id = m.session_id",
            "AND st.tag = ?",
        )
    } else {
        ("", "")
    };
    // `m.timestamp` referenced via `m.` because of the optional join — the
    // base WHERE uses unprefixed `timestamp` to mirror the python query.
    let sql = format!(
        "SELECT m.session_id AS session_id, m.project_slug AS project_slug, \
                MIN(m.{first_ts}) AS started, MAX(m.{last_ts}) AS ended, \
                COALESCE(SUM(m.input_tokens),0)+COALESCE(SUM(m.output_tokens),0) \
                +COALESCE(SUM(m.cache_read_tokens),0) \
                +COALESCE(SUM(m.cache_create_5m_tokens),0) \
                +COALESCE(SUM(m.cache_create_1h_tokens),0) AS tokens \
         FROM {table} m \
         {tag_join} \
         WHERE 1=1 {rng} {tag_filter}{prov} \
         GROUP BY m.session_id \
         ORDER BY ended DESC \
         LIMIT ?",
        first_ts = src.first_ts,
        last_ts = src.last_ts,
        table = src.table,
    );

    // Build a single owned-string param vector. The trailing `limit`
    // gets stringified for ergonomics — SQLite coerces text to int for
    // numeric columns and `LIMIT` accepts that.
    let mut all_args: Vec<String> = args;
    if let Some(t) = tag {
        all_args.push(t.to_string());
    }
    all_args.extend(prov_args);
    all_args.push(limit.to_string());

    let mut stmt = c.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(all_args.iter()), |r| {
        let session_id: String = r.get(0)?;
        let slug: String = r.get(1)?;
        Ok(SessionRow {
            turns: turns.get(&session_id).copied().unwrap_or(0),
            session_id,
            // best_project_name is deferred (Phase 2 follow-up); the slug
            // is a usable display value until then.
            project_name: slug.clone(),
            project_slug: slug,
            started: r.get(2)?,
            ended: r.get(3)?,
            tokens: r.get(4)?,
        })
    })?;
    rows.collect()
}

/// Per-session per-model token sums — the input the cli endpoint uses to
/// compute per-session cost via the pricing table. Returned as a flat
/// list keyed by (session_id, model).
#[derive(Debug, Clone)]
pub struct SessionModelUsage {
    pub session_id: String,
    pub model: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_create_5m_tokens: i64,
    pub cache_create_1h_tokens: i64,
}

pub fn session_model_usage<P: AsRef<Path>>(
    db: P,
    session_ids: &[&str],
) -> rusqlite::Result<Vec<SessionModelUsage>> {
    if session_ids.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = vec!["?"; session_ids.len()].join(",");
    // usage_hourly: same sums as messages, a fraction of the rows.
    let sql = format!(
        "SELECT session_id, model, \
                COALESCE(SUM(input_tokens),0)           AS input_tokens, \
                COALESCE(SUM(output_tokens),0)          AS output_tokens, \
                COALESCE(SUM(cache_read_tokens),0)      AS cache_read_tokens, \
                COALESCE(SUM(cache_create_5m_tokens),0) AS cache_create_5m_tokens, \
                COALESCE(SUM(cache_create_1h_tokens),0) AS cache_create_1h_tokens \
         FROM usage_hourly \
         WHERE session_id IN ({placeholders}) AND model <> '' \
         GROUP BY session_id, model"
    );
    let c = open_ro(db)?;
    let mut stmt = c.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(session_ids), |r| {
        Ok(SessionModelUsage {
            session_id: r.get(0)?,
            model: r.get(1)?,
            input_tokens: r.get(2)?,
            output_tokens: r.get(3)?,
            cache_read_tokens: r.get(4)?,
            cache_create_5m_tokens: r.get(5)?,
            cache_create_1h_tokens: r.get(6)?,
        })
    })?;
    rows.collect()
}

/// `{session_id: first_prompt}` — earliest non-empty user `prompt_text`
/// per session. Used to populate the "first prompt" column in the
/// sessions list and CSV export.
pub fn first_prompts<P: AsRef<Path>>(
    db: P,
    session_ids: &[&str],
) -> rusqlite::Result<std::collections::HashMap<String, String>> {
    if session_ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let placeholders = vec!["?"; session_ids.len()].join(",");
    let sql = format!(
        "SELECT session_id, prompt_text FROM ( \
             SELECT session_id, prompt_text, timestamp, \
                    ROW_NUMBER() OVER (PARTITION BY session_id ORDER BY timestamp ASC) AS rn \
             FROM messages \
             WHERE type='user' AND prompt_text IS NOT NULL AND TRIM(prompt_text) <> '' \
               AND session_id IN ({placeholders}) \
         ) WHERE rn = 1"
    );
    let c = open_ro(db)?;
    let mut stmt = c.prepare(&sql)?;
    let mut out: std::collections::HashMap<String, String> =
        std::collections::HashMap::with_capacity(session_ids.len());
    let mut rows = stmt.query(rusqlite::params_from_iter(session_ids))?;
    while let Some(r) = rows.next()? {
        let sid: String = r.get(0)?;
        let txt: String = r.get(1)?;
        out.insert(sid, txt);
    }
    Ok(out)
}

/// `{session_id: [tag, ...]}` lookup. Mirrors python `session_tags`.
pub fn session_tags<P: AsRef<Path>>(
    db: P,
    session_ids: &[&str],
) -> rusqlite::Result<std::collections::HashMap<String, Vec<String>>> {
    if session_ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let placeholders = vec!["?"; session_ids.len()].join(",");
    let sql = format!(
        "SELECT session_id, tag FROM session_tags \
         WHERE session_id IN ({placeholders}) ORDER BY tag"
    );
    let c = open_ro(db)?;
    let mut stmt = c.prepare(&sql)?;
    let mut out: std::collections::HashMap<String, Vec<String>> = session_ids
        .iter()
        .map(|s| (s.to_string(), Vec::new()))
        .collect();
    let mut rows = stmt.query(rusqlite::params_from_iter(session_ids))?;
    while let Some(r) = rows.next()? {
        let sid: String = r.get(0)?;
        let tag: String = r.get(1)?;
        out.entry(sid).or_default().push(tag);
    }
    Ok(out)
}

/// Read the saved plan label (`api`, `pro`, `max`, `max-20x`).
/// Mirrors `pricing.get_plan` — defaults to `api` when nothing is set.
pub fn get_plan<P: AsRef<Path>>(db: P) -> rusqlite::Result<String> {
    let c = open_ro(db)?;
    let v: rusqlite::Result<String> =
        c.query_row("SELECT v FROM plan WHERE k='plan'", [], |r| r.get(0));
    match v {
        Ok(s) => Ok(s),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok("api".to_string()),
        Err(e) => Err(e),
    }
}

/// Persist the plan label. Mirrors `pricing.set_plan`.
pub fn set_plan<P: AsRef<Path>>(db: P, plan: &str) -> rusqlite::Result<()> {
    let c = Connection::open(db.as_ref())?;
    c.execute(
        "INSERT OR REPLACE INTO plan (k, v) VALUES ('plan', ?)",
        [plan],
    )?;
    Ok(())
}

/// Mark a tip as dismissed. Mirrors `tips.dismiss_tip`.
pub fn dismiss_tip<P: AsRef<Path>>(db: P, key: &str) -> rusqlite::Result<()> {
    let c = Connection::open(db.as_ref())?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    c.execute(
        "INSERT OR REPLACE INTO dismissed_tips (tip_key, dismissed_at) VALUES (?, ?)",
        rusqlite::params![key, now],
    )?;
    Ok(())
}

/// Add a tag to a session. Idempotent — `INSERT OR IGNORE` on the
/// composite primary key. Mirrors `db.add_session_tag`.
pub fn add_session_tag<P: AsRef<Path>>(db: P, session_id: &str, tag: &str) -> rusqlite::Result<()> {
    let c = Connection::open(db.as_ref())?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    c.execute(
        "INSERT OR IGNORE INTO session_tags (session_id, tag, created_at) VALUES (?, ?, ?)",
        rusqlite::params![session_id, tag, now],
    )?;
    Ok(())
}

/// Remove a tag from a session. Mirrors `db.remove_session_tag`.
pub fn remove_session_tag<P: AsRef<Path>>(
    db: P,
    session_id: &str,
    tag: &str,
) -> rusqlite::Result<()> {
    let c = Connection::open(db.as_ref())?;
    c.execute(
        "DELETE FROM session_tags WHERE session_id=? AND tag=?",
        rusqlite::params![session_id, tag],
    )?;
    Ok(())
}

/// Strip whitespace, collapse internal spaces, cap at 64 chars. Mirrors
/// the python `_normalise_tag` in routes.py.
pub fn normalise_tag(raw: &str) -> String {
    let collapsed: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(64).collect()
}

pub fn all_tags<P: AsRef<Path>>(db: P) -> rusqlite::Result<Vec<TagRow>> {
    let c = open_ro(db)?;
    let mut stmt = c.prepare(
        "SELECT tag, COUNT(*) AS sessions \
         FROM session_tags \
         GROUP BY tag \
         ORDER BY sessions DESC, tag ASC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(TagRow {
            tag: r.get(0)?,
            sessions: r.get(1)?,
        })
    })?;
    rows.collect()
}

/// Per-(tag, model) token aggregation across every assistant message in a
/// tagged session. The caller pairs these with [`tag_session_counts`] to
/// avoid double-counting sessions, and folds in pricing to compute cost.
pub fn tag_aggregates<P: AsRef<Path>>(db: P) -> rusqlite::Result<Vec<TagAggregateRow>> {
    let c = open_ro(db)?;
    let mut stmt = c.prepare(
        // usage_hourly: same sums as messages, a fraction of the rows.
        "SELECT st.tag, NULLIF(h.model, '') AS model, \
                COALESCE(SUM(h.input_tokens), 0)            AS input_tokens, \
                COALESCE(SUM(h.output_tokens), 0)           AS output_tokens, \
                COALESCE(SUM(h.cache_read_tokens), 0)       AS cache_read_tokens, \
                COALESCE(SUM(h.cache_create_5m_tokens), 0)  AS cache_create_5m_tokens, \
                COALESCE(SUM(h.cache_create_1h_tokens), 0)  AS cache_create_1h_tokens, \
                MIN(h.first_ts)                             AS first_seen, \
                MAX(h.last_ts)                              AS last_seen \
         FROM session_tags st \
         JOIN usage_hourly h ON h.session_id = st.session_id \
         WHERE h.type = 'assistant' \
         GROUP BY st.tag, h.model \
         ORDER BY st.tag ASC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(TagAggregateRow {
            tag: r.get(0)?,
            model: r.get(1)?,
            input_tokens: r.get(2)?,
            output_tokens: r.get(3)?,
            cache_read_tokens: r.get(4)?,
            cache_create_5m_tokens: r.get(5)?,
            cache_create_1h_tokens: r.get(6)?,
            first_seen: r.get(7)?,
            last_seen: r.get(8)?,
        })
    })?;
    rows.collect()
}

/// Distinct sessions per tag. Separate from [`tag_aggregates`] because
/// `COUNT(DISTINCT session_id)` inside a `GROUP BY (tag, model)` would
/// count each session per-model, inflating totals for sessions that used
/// more than one model.
pub fn tag_session_counts<P: AsRef<Path>>(db: P) -> rusqlite::Result<Vec<TagSessionCount>> {
    let c = open_ro(db)?;
    let mut stmt = c.prepare(
        "SELECT tag, COUNT(DISTINCT session_id) AS sessions \
         FROM session_tags \
         GROUP BY tag",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(TagSessionCount {
            tag: r.get(0)?,
            sessions: r.get(1)?,
        })
    })?;
    rows.collect()
}
