//! Windowed totals: overview, projects, tools, verbosity and the plan/execute split.

use std::collections::HashMap;

use axum::{
    extract::{Query, State},
    response::Json,
};
use serde::{Deserialize, Serialize};
use token_dashboard_core::{
    cost_for,
    queries::{
        model_breakdown, overview_totals, phase_split, project_model_usage, project_summary,
        tool_token_breakdown, OverviewTotals, ProjectRow, ToolRow,
    },
    Usage,
};

use crate::errors::{blocking, ApiError};
use crate::state::{AppState, RangeQs};
use crate::util::{round4, round6};

/// `/api/overview` JSON adds a `cost_usd` placeholder (0.0 until the
/// pricing.json port lands). Field is present so the frontend KPI strip
/// renders without conditional logic.
#[derive(Serialize)]
pub(crate) struct OverviewResponse {
    #[serde(flatten)]
    pub(crate) totals: OverviewTotals,
    pub(crate) cost_usd: f64,
}

pub(crate) async fn overview(
    State(s): State<AppState>,
    Query(q): Query<RangeQs>,
) -> Result<Json<OverviewResponse>, ApiError> {
    let path = s.db_path.clone();
    let path_for_models = path.clone();
    let q_for_models = q.clone();
    let totals = blocking(move || {
        overview_totals(
            path.as_ref(),
            q.since.as_deref(),
            q.until.as_deref(),
            q.provider.as_deref(),
        )
    })
    .await?
    .0;
    let models = blocking(move || {
        model_breakdown(
            path_for_models.as_ref(),
            q_for_models.since.as_deref(),
            q_for_models.until.as_deref(),
            q_for_models.provider.as_deref(),
        )
    })
    .await?
    .0;
    let pricing = s.prices().await?;
    let mut cost_usd = 0.0;
    for m in models {
        let r = cost_for(&m.model, &Usage::from(&m), &pricing);
        if let Some(usd) = r.usd {
            cost_usd += usd;
        }
    }
    Ok(Json(OverviewResponse {
        totals,
        cost_usd: round4(cost_usd),
    }))
}

#[derive(Serialize)]
pub(crate) struct ProjectResponse {
    #[serde(flatten)]
    pub(crate) row: ProjectRow,
    pub(crate) cost_usd: f64,
}

pub(crate) async fn projects(
    State(s): State<AppState>,
    Query(q): Query<RangeQs>,
) -> Result<Json<Vec<ProjectResponse>>, ApiError> {
    let path = s.db_path.clone();
    let pricing = s.prices().await?;
    blocking(move || {
        let db = path.as_ref();
        let (since, until) = (q.since.as_deref(), q.until.as_deref());
        let provider = q.provider.as_deref();
        let mut costs: HashMap<String, f64> = HashMap::new();
        for u in project_model_usage(db, since, until, provider)? {
            let usd = cost_for(&u.model, &Usage::from(&u), &pricing).usd;
            *costs.entry(u.project_slug).or_default() += usd.unwrap_or(0.0);
        }
        let rows = project_summary(db, since, until, provider)?;
        Ok::<_, rusqlite::Error>(
            rows.into_iter()
                .map(|row| ProjectResponse {
                    cost_usd: round4(costs.get(&row.project_slug).copied().unwrap_or(0.0)),
                    row,
                })
                .collect(),
        )
    })
    .await
}

pub(crate) async fn tools(
    State(s): State<AppState>,
    Query(q): Query<RangeQs>,
) -> Result<Json<Vec<ToolRow>>, ApiError> {
    let path = s.db_path.clone();
    blocking(move || {
        tool_token_breakdown(
            path.as_ref(),
            q.since.as_deref(),
            q.until.as_deref(),
            q.provider.as_deref(),
        )
    })
    .await
}

#[derive(Deserialize, Default)]
pub(crate) struct ToolCostsQuery {
    pub(crate) days: Option<u32>,
}

pub(crate) async fn tool_costs_handler(
    State(s): State<AppState>,
    Query(q): Query<ToolCostsQuery>,
) -> Result<Json<token_dashboard_core::tool_costs::ToolCostReport>, ApiError> {
    let days = q.days.unwrap_or(30).clamp(1, 365);
    let path = s.db_path.clone();
    let pricing = s.prices().await?;
    blocking(move || token_dashboard_core::tool_costs::report(path.as_ref(), days, &pricing)).await
}

#[derive(Deserialize, Default)]
pub(crate) struct VerbosityQuery {
    pub(crate) min_chars: Option<u32>,
    pub(crate) top: Option<u32>,
}

pub(crate) async fn verbosity_handler(
    State(s): State<AppState>,
    Query(q): Query<VerbosityQuery>,
) -> Result<Json<Vec<token_dashboard_core::verbosity::WastedPrompt>>, ApiError> {
    let min_chars = q.min_chars.unwrap_or(200).clamp(1, 1_000_000);
    let top = q.top.unwrap_or(50).clamp(1, 500);
    let path = s.db_path.clone();
    blocking(move || token_dashboard_core::verbosity::worst_at_path(path.as_ref(), min_chars, top))
        .await
}

#[derive(Serialize, Default, Clone, Copy)]
pub(crate) struct PhaseBin {
    pub(crate) turns: i64,
    pub(crate) billable_tokens: i64,
    pub(crate) cache_read_tokens: i64,
    pub(crate) cost_usd: f64,
    pub(crate) cost_estimated: bool,
}

#[derive(Serialize)]
pub(crate) struct PhaseSplitResponse {
    pub(crate) plan: PhaseBin,
    pub(crate) execute: PhaseBin,
    pub(crate) other: PhaseBin,
}

pub(crate) async fn phase_split_endpoint(
    State(s): State<AppState>,
    Query(q): Query<RangeQs>,
) -> Result<Json<PhaseSplitResponse>, ApiError> {
    let path = s.db_path.clone();
    let rows = blocking(move || {
        phase_split(
            path.as_ref(),
            q.since.as_deref(),
            q.until.as_deref(),
            q.provider.as_deref(),
        )
    })
    .await?
    .0;
    let pricing = s.prices().await?;
    let mut plan = PhaseBin::default();
    let mut execute = PhaseBin::default();
    let mut other = PhaseBin::default();
    for r in rows {
        // Apportionment rule (mirrors python data.phase_split_endpoint):
        // ties between plan and execute fall to plan; turns with no
        // recognised tools drop into 'other'.
        let bin = if r.plan_n == 0 && r.exec_n == 0 && r.other_n == 0 {
            &mut other
        } else if r.plan_n >= r.exec_n && r.plan_n >= r.other_n {
            &mut plan
        } else if r.exec_n >= r.other_n {
            &mut execute
        } else {
            &mut other
        };
        let billable =
            r.input_tokens + r.output_tokens + r.cache_create_5m_tokens + r.cache_create_1h_tokens;
        bin.turns += 1;
        bin.billable_tokens += billable;
        bin.cache_read_tokens += r.cache_read_tokens;
        if let Some(model) = r.model.as_deref() {
            let cr = cost_for(model, &Usage::from(&r), &pricing);
            if let Some(usd) = cr.usd {
                bin.cost_usd += usd;
            }
            if cr.estimated {
                bin.cost_estimated = true;
            }
        }
    }
    plan.cost_usd = round6(plan.cost_usd);
    execute.cost_usd = round6(execute.cost_usd);
    other.cost_usd = round6(other.cost_usd);
    Ok(Json(PhaseSplitResponse {
        plan,
        execute,
        other,
    }))
}
