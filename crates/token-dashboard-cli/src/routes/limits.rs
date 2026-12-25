//! Plan limits snapshot.

use axum::{extract::State, response::Json};
use serde::Serialize;
use token_dashboard_core::{compute_limits, limits::LimitsSnapshot, preferences};

use crate::errors::{blocking, ApiError};
use crate::state::AppState;

#[derive(Serialize)]
pub(crate) struct LimitsResponse {
    pub(crate) enabled: bool,
    pub(crate) limits_five_hour_reset_at: Option<String>,
    pub(crate) limits_weekly_reset_at: Option<String>,
    pub(crate) limits_5h_cap_override: Option<i64>,
    pub(crate) limits_weekly_cap_override: Option<i64>,
    pub(crate) last_sync_at: Option<String>,
    pub(crate) last_sync_status: Option<String>,
    // Live snapshot consumed by the Overview "Plan limits remaining" card
    // and the Settings calibrator (which reads `five_hour.used`).
    #[serde(flatten)]
    pub(crate) snapshot: LimitsSnapshot,
}

#[derive(Serialize)]
pub(crate) struct LimitsSyncResponse {
    pub(crate) status: String,
    pub(crate) limits_five_hour_reset_at: Option<String>,
    pub(crate) limits_weekly_reset_at: Option<String>,
    pub(crate) limits_last_sync_at: Option<String>,
    pub(crate) limits_last_sync_status: Option<String>,
}

pub(crate) async fn limits_get(
    State(s): State<AppState>,
) -> Result<Json<LimitsResponse>, ApiError> {
    let path = s.db_path.clone();
    let pricing = s.pricing.clone();
    let resp = blocking(move || -> rusqlite::Result<LimitsResponse> {
        let p = path.as_ref();
        let meta = preferences::get_limits_sync_meta(p)?;
        let snapshot = compute_limits(p, &pricing)?;
        Ok(LimitsResponse {
            enabled: preferences::get_limits_enabled(p)?,
            limits_five_hour_reset_at: preferences::get_limit_reset_at(
                p,
                "limits_five_hour_reset_at",
            )?,
            limits_weekly_reset_at: preferences::get_limit_reset_at(p, "limits_weekly_reset_at")?,
            limits_5h_cap_override: preferences::get_limit_cap_override(
                p,
                "limits_5h_cap_override",
            )?,
            limits_weekly_cap_override: preferences::get_limit_cap_override(
                p,
                "limits_weekly_cap_override",
            )?,
            last_sync_at: meta.last_sync_at,
            last_sync_status: meta.last_sync_status,
            snapshot,
        })
    })
    .await?;
    Ok(resp)
}
