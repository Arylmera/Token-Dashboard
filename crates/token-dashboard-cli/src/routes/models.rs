//! Per-model spend and efficiency.

use axum::{
    extract::{Query, State},
    response::Json,
};
use serde::{Deserialize, Serialize};
use token_dashboard_core::{
    cost_for,
    queries::{model_breakdown, ModelRow},
    Usage,
};

use crate::errors::{blocking, ApiError};
use crate::state::{AppState, RangeQs};
use crate::util::round4;

#[derive(Serialize)]
pub(crate) struct ModelRowWithCost {
    #[serde(flatten)]
    pub(crate) row: ModelRow,
    pub(crate) cost_usd: f64,
}

pub(crate) async fn by_model(
    State(s): State<AppState>,
    Query(q): Query<RangeQs>,
) -> Result<Json<Vec<ModelRowWithCost>>, ApiError> {
    let path = s.db_path.clone();
    let rows = blocking(move || {
        model_breakdown(
            path.as_ref(),
            q.since.as_deref(),
            q.until.as_deref(),
            q.provider.as_deref(),
        )
    })
    .await?
    .0;
    let pricing = s.prices().await?;
    let out = rows
        .into_iter()
        .map(|m| {
            let cost_usd = cost_for(&m.model, &Usage::from(&m), &pricing)
                .usd
                .map(round4)
                .unwrap_or(0.0);
            ModelRowWithCost { row: m, cost_usd }
        })
        .collect();
    Ok(Json(out))
}

#[derive(Deserialize, Default)]
pub(crate) struct ModelEfficiencyQuery {
    pub(crate) days: Option<u32>,
}

pub(crate) async fn model_efficiency_handler(
    State(s): State<AppState>,
    Query(q): Query<ModelEfficiencyQuery>,
) -> Result<Json<Vec<token_dashboard_core::model_efficiency::ModelRow>>, ApiError> {
    let days = q.days.unwrap_or(30).clamp(1, 365);
    let path = s.db_path.clone();
    let pricing = s.prices().await?;
    blocking(move || {
        token_dashboard_core::model_efficiency::leaderboard_db(path.as_ref(), days, &pricing)
    })
    .await
}
