//! The `/api/*` surface: one submodule per domain, wired together in `app`.

mod budget;
mod cache;
mod day;
mod export;
mod import;
mod limits;
mod meta;
mod models;
mod overview;
mod preferences;
mod pricing;
mod prompts;
mod sessions;
mod sources;
mod sync;
mod tags;
mod tips;
mod trends;

use axum::{
    routing::{get, post},
    Router,
};
use serde::Serialize;

use crate::oauth::{limits_oauth_status, limits_sync_oauth};
use crate::scan::scan;
use crate::sse::stream;
use crate::state::AppState;

use self::budget::{
    budget_alerts_config_get, budget_alerts_config_post, budget_alerts_handler, budget_get,
    budget_history_get, budget_post, budget_projects_get, budget_projects_post,
};
use self::cache::{cache_sessions_handler, cache_stats_handler};
use self::day::day;
use self::export::{export_csv, export_db, export_json};
use self::import::import_db;
use self::limits::limits_get;
pub(crate) use self::limits::LimitsSyncResponse;
use self::meta::{health, openapi};
use self::models::{by_model, model_efficiency_handler};
use self::overview::{
    overview, phase_split_endpoint, projects, tool_costs_handler, tools, verbosity_handler,
};
use self::preferences::{preferences_get, preferences_post};
use self::pricing::{
    plan, pricing_clear, pricing_clear_all, pricing_get, pricing_set, set_plan_handler,
};
use self::prompts::{prompts, skills};
use self::sessions::{session, sessions};
use self::sources::{sources, sources_add, sources_delete, sources_toggle};
pub(crate) use self::sync::sync_snapshot_handler;
use self::sync::{
    remote_sources_add, remote_sources_delete, remote_sources_list, remote_sources_sync,
    remote_sources_toggle, sync_host_get, sync_host_post,
};
use self::tags::{session_tags_post, tags, tags_summary};
use self::tips::{loops_get, tips_dismiss_handler, tips_handler};
use self::trends::{activity, anomalies_handler, burn_rate_handler, daily, hourly};

#[derive(Serialize)]
pub(crate) struct OkResponse {
    pub(crate) ok: bool,
}

/// Build the axum router. `static_dir` is the optional path to a
/// frontend bundle (e.g. `frontend/dist`) — when present it's mounted
/// at `/web/` and `/` so the Tauri shell can boot the same routes the
/// 3.x server serves.
pub fn app(state: AppState) -> Router {
    // Databases only: every other body keeps axum's 2 MB limit.
    let upload = axum::extract::DefaultBodyLimit::max(crate::util::MAX_UPLOAD_BYTES);
    let mut router = Router::new()
        .route("/api/health", get(health))
        .route("/api/openapi.json", get(openapi))
        .route("/api/sources", get(sources))
        .route("/api/overview", get(overview))
        .route("/api/projects", get(projects))
        .route("/api/tools", get(tools))
        .route("/api/tool-costs", get(tool_costs_handler))
        .route("/api/verbosity", get(verbosity_handler))
        .route("/api/sync/snapshot", get(sync_snapshot_handler))
        .route("/api/sync/host", get(sync_host_get).post(sync_host_post))
        .route(
            "/api/remote-sources",
            get(remote_sources_list).post(remote_sources_add),
        )
        .route(
            "/api/remote-sources/:id",
            axum::routing::delete(remote_sources_delete),
        )
        .route(
            "/api/remote-sources/:id/toggle",
            post(remote_sources_toggle),
        )
        .route("/api/remote-sources/:id/sync", post(remote_sources_sync))
        .route("/api/daily", get(daily))
        .route("/api/day", get(day))
        .route("/api/cache-stats", get(cache_stats_handler))
        .route("/api/cache-stats/sessions", get(cache_sessions_handler))
        .route("/api/burn-rate", get(burn_rate_handler))
        .route("/api/anomalies", get(anomalies_handler))
        .route("/api/by-model", get(by_model))
        .route("/api/model_efficiency", get(model_efficiency_handler))
        .route("/api/tags", get(tags))
        .route("/api/tags-summary", get(tags_summary))
        .route("/api/hourly", get(hourly))
        .route("/api/activity", get(activity))
        .route("/api/phase-split", get(phase_split_endpoint))
        .route("/api/prompts", get(prompts))
        .route("/api/skills", get(skills))
        .route("/api/plan", get(plan))
        .route("/api/sessions", get(sessions))
        .route("/api/sessions/:sid", get(session))
        // The 3.x server accepts both GET and POST for /api/scan; we keep
        // GET for parity with `routes.py` (where it's wired in
        // `if path == "/api/scan"`).
        .route("/api/scan", get(scan))
        .route("/api/stream", get(stream))
        .route("/api/tips", get(tips_handler))
        .route("/api/loops", get(loops_get))
        .route(
            "/api/preferences",
            get(preferences_get).post(preferences_post),
        )
        .route("/api/budget", get(budget_get).post(budget_post))
        .route(
            "/api/budget/projects",
            get(budget_projects_get).post(budget_projects_post),
        )
        .route("/api/budget/history", get(budget_history_get))
        .route("/api/budget-alerts", get(budget_alerts_handler))
        .route(
            "/api/budget-alerts/config",
            get(budget_alerts_config_get).post(budget_alerts_config_post),
        )
        .route("/api/limits", get(limits_get))
        .route("/api/limits/sync_oauth", post(limits_sync_oauth))
        .route("/api/limits/oauth_status", get(limits_oauth_status))
        // POST endpoints
        .route("/api/plan", post(set_plan_handler))
        .route("/api/tips/dismiss", post(tips_dismiss_handler))
        .route("/api/sessions/:sid/tags", post(session_tags_post))
        .route("/api/sources/add", post(sources_add).layer(upload))
        .route("/api/sources/:name/toggle", post(sources_toggle))
        .route("/api/sources/:name/delete", post(sources_delete))
        .route("/api/import.db", post(import_db).layer(upload))
        .route("/api/pricing", get(pricing_get))
        .route("/api/export.csv", get(export_csv))
        .route("/api/export.json", get(export_json))
        .route("/api/export.db", get(export_db))
        .route("/api/pricing/clear-all", post(pricing_clear_all))
        .route("/api/pricing/:model", post(pricing_set))
        .route("/api/pricing/:model/clear", post(pricing_clear))
        .with_state(state);

    // Static bundle is opt-in via TOKEN_DASHBOARD_STATIC env var so the
    // headless server keeps booting without a frontend build present.
    if let Some(dir) = std::env::var_os("TOKEN_DASHBOARD_STATIC") {
        let path = std::path::PathBuf::from(dir);
        if path.is_dir() {
            let serve = tower_http::services::ServeDir::new(path.clone())
                .append_index_html_on_directories(true);
            router = router
                .nest_service("/web", serve.clone())
                .route_service("/", serve);
        }
    }

    router.layer(tower_http::trace::TraceLayer::new_for_http())
}
