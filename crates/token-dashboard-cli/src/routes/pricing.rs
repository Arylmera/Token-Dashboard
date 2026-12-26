//! Plan choice, price table and per-model overrides.

use axum::{
    extract::{Path as AxumPath, State},
    response::Json,
};
use serde::{Deserialize, Serialize};
use token_dashboard_core::queries::{get_plan, set_plan};

use crate::errors::{blocking, blocking_unit, ApiError};
use crate::state::AppState;

use super::OkResponse;

#[derive(Deserialize)]
pub(crate) struct PlanBody {
    pub(crate) plan: Option<String>,
}

pub(crate) async fn set_plan_handler(
    State(s): State<AppState>,
    Json(body): Json<PlanBody>,
) -> Result<Json<OkResponse>, ApiError> {
    let path = s.db_path.clone();
    let plan = body.plan.unwrap_or_else(|| "api".into());
    blocking_unit(move || -> rusqlite::Result<()> {
        set_plan(path.as_ref(), &plan)?;
        // Switching to a subscription plan: clear USD budgets so the
        // History card stops attributing stale "% of $X budget" to months
        // where the cap doesn't apply. The user can re-enter values after
        // switching back to API mode.
        if plan != "api" {
            for key in token_dashboard_core::preferences::BUDGET_KEYS {
                let _ = token_dashboard_core::preferences::set_budget(path.as_ref(), key, None);
            }
        }
        Ok(())
    })
    .await?;
    Ok(Json(OkResponse { ok: true }))
}

#[derive(Serialize)]
pub(crate) struct PricingPayload {
    pub(crate) defaults: serde_json::Value,
    pub(crate) overrides: serde_json::Value,
    pub(crate) effective: serde_json::Value,
}

pub(crate) fn pricing_payload(defaults: &token_dashboard_core::Pricing) -> serde_json::Value {
    serde_json::to_value(&defaults.models).unwrap_or(serde_json::Value::Null)
}

pub(crate) fn build_pricing_payload(
    defaults: &token_dashboard_core::Pricing,
    overrides: &token_dashboard_core::pricing::Overrides,
) -> PricingPayload {
    let merged = token_dashboard_core::pricing::apply_overrides(defaults, overrides);
    PricingPayload {
        defaults: pricing_payload(defaults),
        overrides: serde_json::to_value(overrides).unwrap_or(serde_json::Value::Null),
        effective: serde_json::to_value(&merged.models).unwrap_or(serde_json::Value::Null),
    }
}

pub(crate) async fn pricing_get(
    State(s): State<AppState>,
) -> Result<Json<PricingPayload>, ApiError> {
    let path = s.db_path.clone();
    let pricing = s.pricing.clone();
    let payload = blocking(move || -> rusqlite::Result<PricingPayload> {
        let overrides = token_dashboard_core::pricing::get_pricing_overrides(path.as_ref())?;
        Ok(build_pricing_payload(&pricing, &overrides))
    })
    .await?;
    Ok(payload)
}

pub(crate) async fn pricing_set(
    State(s): State<AppState>,
    AxumPath(model): AxumPath<String>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<PricingPayload>, ApiError> {
    if !s.pricing.models.contains_key(&model) {
        return Err(ApiError::not_found(format!("unknown model: {model}")));
    }
    // Validate the body against PRICING_FIELDS — python rejects negatives
    // and non-numeric values with 400.
    let obj = body
        .as_object()
        .ok_or_else(|| ApiError::bad_request("body must be a JSON object"))?;
    let mut cleaned: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    for k in token_dashboard_core::pricing::PRICING_FIELDS {
        if let Some(v) = obj.get(*k) {
            let f = v
                .as_f64()
                .ok_or_else(|| ApiError::bad_request(format!("invalid value for {k}")))?;
            if f < 0.0 {
                return Err(ApiError::bad_request(format!("{k} must be >= 0")));
            }
            cleaned.insert((*k).into(), f);
        }
    }
    if cleaned.is_empty() {
        return Err(ApiError::bad_request("no pricing fields supplied"));
    }
    let path = s.db_path.clone();
    let pricing = s.pricing.clone();
    let payload = blocking(move || -> rusqlite::Result<PricingPayload> {
        token_dashboard_core::pricing::set_pricing_override(path.as_ref(), &model, &cleaned)?;
        let overrides = token_dashboard_core::pricing::get_pricing_overrides(path.as_ref())?;
        Ok(build_pricing_payload(&pricing, &overrides))
    })
    .await?;
    Ok(payload)
}

pub(crate) async fn pricing_clear(
    State(s): State<AppState>,
    AxumPath(model): AxumPath<String>,
) -> Result<Json<PricingPayload>, ApiError> {
    if !s.pricing.models.contains_key(&model) {
        return Err(ApiError::not_found(format!("unknown model: {model}")));
    }
    let path = s.db_path.clone();
    let pricing = s.pricing.clone();
    let payload = blocking(move || -> rusqlite::Result<PricingPayload> {
        token_dashboard_core::pricing::clear_pricing_override(path.as_ref(), &model)?;
        let overrides = token_dashboard_core::pricing::get_pricing_overrides(path.as_ref())?;
        Ok(build_pricing_payload(&pricing, &overrides))
    })
    .await?;
    Ok(payload)
}

pub(crate) async fn pricing_clear_all(
    State(s): State<AppState>,
) -> Result<Json<PricingPayload>, ApiError> {
    let path = s.db_path.clone();
    let pricing = s.pricing.clone();
    let payload = blocking(move || -> rusqlite::Result<PricingPayload> {
        token_dashboard_core::pricing::clear_all_pricing_overrides(path.as_ref())?;
        Ok(build_pricing_payload(
            &pricing,
            &std::collections::HashMap::new(),
        ))
    })
    .await?;
    Ok(payload)
}

#[derive(Serialize)]
pub(crate) struct PlanResponse {
    pub(crate) plan: String,
}

pub(crate) async fn plan(State(s): State<AppState>) -> Result<Json<PlanResponse>, ApiError> {
    let path = s.db_path.clone();
    let plan = blocking(move || get_plan(path.as_ref())).await?.0;
    Ok(Json(PlanResponse { plan }))
}
