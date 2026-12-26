//! Budgets: global, per project, history and alerts.

use axum::{
    extract::{Query, State},
    response::Json,
};
use serde::{Deserialize, Serialize};
use token_dashboard_core::preferences;

use crate::errors::{blocking, blocking_unit, ApiError};
use crate::state::AppState;
use crate::util::deserialize_double_option;

#[derive(Serialize)]
pub(crate) struct BudgetResponse {
    pub(crate) daily: Option<f64>,
    pub(crate) weekly: Option<f64>,
    pub(crate) monthly: Option<f64>,
    /// Spend against each cap; what the Overview banner shows.
    pub(crate) windows: token_dashboard_core::budget_windows::BudgetWindows,
}

pub(crate) async fn budget_alerts_handler(
    State(s): State<AppState>,
) -> Result<Json<token_dashboard_core::budget_alerts::AlertResult>, ApiError> {
    let path = s.db_path.clone();
    let pricing = s.prices().await?;
    blocking(move || token_dashboard_core::budget_alerts::status(path.as_ref(), &pricing)).await
}

pub(crate) async fn budget_alerts_config_get(
    State(s): State<AppState>,
) -> Result<Json<token_dashboard_core::budget_alerts::AlertsConfig>, ApiError> {
    let path = s.db_path.clone();
    blocking(move || token_dashboard_core::budget_alerts::get_config(path.as_ref())).await
}

#[derive(Deserialize, Default)]
pub(crate) struct BudgetAlertsConfigBody {
    #[serde(default)]
    pub(crate) thresholds: Option<Vec<u32>>,
    #[serde(default)]
    pub(crate) muted: Option<Vec<u32>>,
}

pub(crate) async fn budget_alerts_config_post(
    State(s): State<AppState>,
    Json(body): Json<BudgetAlertsConfigBody>,
) -> Result<Json<token_dashboard_core::budget_alerts::AlertsConfig>, ApiError> {
    let path = s.db_path.clone();
    blocking(move || {
        token_dashboard_core::budget_alerts::update_config(path.as_ref(), |cfg| {
            if let Some(t) = body.thresholds {
                cfg.thresholds = t;
                cfg.thresholds.sort();
                cfg.thresholds.dedup();
            }
            if let Some(m) = body.muted {
                cfg.muted = m;
                cfg.muted.sort();
                cfg.muted.dedup();
            }
        })
    })
    .await
}

pub(crate) async fn budget_projects_get(
    State(s): State<AppState>,
) -> Result<Json<Vec<token_dashboard_core::budget_projects::ProjectAllocation>>, ApiError> {
    let path = s.db_path.clone();
    let pricing = s.prices().await?;
    blocking(move || token_dashboard_core::budget_projects::allocations(path.as_ref(), &pricing))
        .await
}

#[derive(Deserialize)]
pub(crate) struct ProjectBudgetBody {
    pub(crate) slug: String,
    #[serde(default)]
    pub(crate) amount: Option<f64>,
}

pub(crate) async fn budget_projects_post(
    State(s): State<AppState>,
    Json(body): Json<ProjectBudgetBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = s.db_path.clone();
    let amount = body.amount;
    let slug_for_save = body.slug.clone();
    blocking_unit(move || {
        token_dashboard_core::preferences::set_project_budget(path.as_ref(), &slug_for_save, amount)
            .map(|_| ())
    })
    .await?;
    Ok(Json(serde_json::json!({
        "ok": true,
        "slug": body.slug,
        "amount": body.amount,
    })))
}

#[derive(Deserialize, Default)]
pub(crate) struct BudgetHistoryQuery {
    pub(crate) months: Option<u32>,
}

pub(crate) async fn budget_history_get(
    State(s): State<AppState>,
    Query(q): Query<BudgetHistoryQuery>,
) -> Result<Json<Vec<token_dashboard_core::budget_history::MonthRow>>, ApiError> {
    let months = q.months.unwrap_or(6).clamp(1, 36);
    let path = s.db_path.clone();
    let pricing = s.prices().await?;
    blocking(move || token_dashboard_core::budget_history::history(path.as_ref(), months, &pricing))
        .await
}

pub(crate) async fn budget_get(
    State(s): State<AppState>,
) -> Result<Json<BudgetResponse>, ApiError> {
    let path = s.db_path.clone();
    let pricing = s.prices().await?;
    blocking(move || -> rusqlite::Result<BudgetResponse> {
        let b = preferences::get_budgets(path.as_ref())?;
        Ok(BudgetResponse {
            daily: b.daily,
            weekly: b.weekly,
            monthly: b.monthly,
            windows: token_dashboard_core::budget_windows::windows(path.as_ref(), &pricing)?,
        })
    })
    .await
}

/// Absent: unchanged. `null` or 0: no cap.
#[derive(Deserialize, Default)]
pub(crate) struct BudgetBody {
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub(crate) daily: Option<Option<f64>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub(crate) weekly: Option<Option<f64>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub(crate) monthly: Option<Option<f64>>,
}

pub(crate) async fn budget_post(
    State(s): State<AppState>,
    Json(body): Json<BudgetBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = s.db_path.clone();
    let resp = blocking(move || -> rusqlite::Result<serde_json::Value> {
        let p = path.as_ref();
        let mut out = serde_json::Map::new();
        out.insert("ok".into(), serde_json::Value::Bool(true));
        for (short, long) in [
            ("daily", "budget_daily_usd"),
            ("weekly", "budget_weekly_usd"),
            ("monthly", "budget_monthly_usd"),
        ] {
            let v = match short {
                "daily" => body.daily,
                "weekly" => body.weekly,
                "monthly" => body.monthly,
                _ => None,
            };
            // Only honour keys explicitly present in the body; matches python
            // by checking `in body`.
            if let Some(amount) = v {
                let stored = preferences::set_budget(p, long, amount)?;
                out.insert(
                    short.into(),
                    stored
                        .map(serde_json::Value::from)
                        .unwrap_or(serde_json::Value::Null),
                );
            }
        }
        Ok(serde_json::Value::Object(out))
    })
    .await?;
    Ok(resp)
}
