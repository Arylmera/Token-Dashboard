//! Prompt-cache statistics.

use axum::{
    extract::{Query, State},
    response::Json,
};
use serde::Deserialize;

use crate::errors::{blocking, ApiError};
use crate::state::AppState;

#[derive(Deserialize, Default)]
pub(crate) struct CacheStatsQuery {
    pub(crate) days: Option<u32>,
}

pub(crate) async fn cache_stats_handler(
    State(s): State<AppState>,
    Query(q): Query<CacheStatsQuery>,
) -> Result<Json<token_dashboard_core::cache_stats::CacheTrend>, ApiError> {
    let days = q.days.unwrap_or(30).clamp(1, 365);
    let path = s.db_path.clone();
    blocking(move || token_dashboard_core::cache_stats::cache_trend(path.as_ref(), days)).await
}

#[derive(Deserialize)]
pub(crate) struct CacheSessionsQuery {
    pub(crate) date: String,
}

pub(crate) async fn cache_sessions_handler(
    State(s): State<AppState>,
    Query(q): Query<CacheSessionsQuery>,
) -> Result<Json<Vec<token_dashboard_core::cache_stats::SessionCacheRow>>, ApiError> {
    if q.date.len() != 10 {
        return Err(ApiError::bad_request("date must be YYYY-MM-DD"));
    }
    let path = s.db_path.clone();
    let date = q.date;
    blocking(move || token_dashboard_core::cache_stats::sessions_for_day(path.as_ref(), &date))
        .await
}
