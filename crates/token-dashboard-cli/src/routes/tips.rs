//! Tips and tool-loop findings.

use axum::{
    extract::{Query, State},
    response::Json,
};
use serde::Deserialize;
use token_dashboard_core::queries::dismiss_tip;
use token_dashboard_core::tips::{all_tips, Tip};

use crate::errors::{blocking, blocking_unit, ApiError};
use crate::state::AppState;

use super::OkResponse;

#[derive(Deserialize)]
pub(crate) struct TipDismissBody {
    pub(crate) key: Option<String>,
}

pub(crate) async fn tips_dismiss_handler(
    State(s): State<AppState>,
    Json(body): Json<TipDismissBody>,
) -> Result<Json<OkResponse>, ApiError> {
    let key = match body.key {
        Some(k) if !k.is_empty() => k,
        _ => return Err(ApiError::bad_request("missing tip key")),
    };
    let path = s.db_path.clone();
    blocking_unit(move || dismiss_tip(path.as_ref(), &key)).await?;
    Ok(Json(OkResponse { ok: true }))
}

pub(crate) async fn tips_handler(State(s): State<AppState>) -> Result<Json<Vec<Tip>>, ApiError> {
    let path = s.db_path.clone();
    let pricing = s.prices().await?;
    blocking(move || all_tips(path.as_ref(), None, &pricing)).await
}

#[derive(Deserialize, Default)]
pub(crate) struct LoopsQuery {
    pub(crate) min_run: Option<u32>,
    pub(crate) days: Option<u32>,
}

pub(crate) async fn loops_get(
    State(s): State<AppState>,
    Query(q): Query<LoopsQuery>,
) -> Result<Json<Vec<token_dashboard_core::loop_detector::StuckRun>>, ApiError> {
    let path = s.db_path.clone();
    let min_run = q.min_run.unwrap_or(3).clamp(2, 1000);
    let days = q.days.unwrap_or(30).clamp(1, 365);
    blocking(move || token_dashboard_core::loop_detector::detect_path(path.as_ref(), min_run, days))
        .await
}
