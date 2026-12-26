//! Expensive prompts and skill usage.

use axum::{
    extract::{Query, State},
    response::Json,
};
use serde::{Deserialize, Serialize};
use token_dashboard_core::{
    cost_for,
    queries::{expensive_prompts, skill_breakdown, ExpensivePromptRow, SkillRow},
    Usage,
};

use crate::errors::{blocking, ApiError};
use crate::state::{AppState, RangeQs};
use crate::util::{clamp_limit, round6};

#[derive(Deserialize, Default)]
pub(crate) struct PromptsQs {
    #[serde(default)]
    pub(crate) limit: Option<i64>,
    #[serde(default)]
    pub(crate) sort: Option<String>,
    #[serde(default)]
    pub(crate) since: Option<String>,
    #[serde(default)]
    pub(crate) until: Option<String>,
    #[serde(default)]
    pub(crate) q: Option<String>,
    #[serde(default)]
    pub(crate) provider: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct PromptResponse {
    #[serde(flatten)]
    pub(crate) row: ExpensivePromptRow,
    /// Full priced cost for the assistant turn that follows this prompt:
    /// input + output + cache-create + cache-read at the model's rates.
    pub(crate) estimated_cost_usd: Option<f64>,
}

pub(crate) async fn prompts(
    State(s): State<AppState>,
    Query(q): Query<PromptsQs>,
) -> Result<Json<Vec<PromptResponse>>, ApiError> {
    let path = s.db_path.clone();
    let limit = clamp_limit(q.limit.unwrap_or(50), 50);
    let sort = q.sort.unwrap_or_else(|| "tokens".into());
    let since = q.since.clone();
    let until = q.until.clone();
    let search = q.q.clone();
    let provider = q.provider.clone();
    let rows = blocking(move || {
        expensive_prompts(
            path.as_ref(),
            limit,
            &sort,
            since.as_deref(),
            until.as_deref(),
            search.as_deref(),
            provider.as_deref(),
        )
    })
    .await?
    .0;
    let pricing = s.prices().await?;
    let mut out: Vec<PromptResponse> = Vec::with_capacity(rows.len());
    for row in rows {
        let estimated_cost_usd = match row.model.as_deref() {
            Some(model) => cost_for(model, &Usage::from(&row), &pricing).usd,
            None => None,
        };
        out.push(PromptResponse {
            row,
            estimated_cost_usd,
        });
    }
    Ok(Json(out))
}

#[derive(Serialize)]
pub(crate) struct EnrichedSkillRow {
    #[serde(flatten)]
    pub(crate) base: SkillRow,
    pub(crate) tokens_per_call: Option<i64>,
    /// `invocations × tokens_per_call`. None when the catalog has no
    /// entry for this slug (project-local or subagent-dispatched
    /// skills — see KNOWN_LIMITATIONS.md).
    pub(crate) est_tokens: Option<i64>,
    /// Sonnet-priced cost estimate. Models the typical loading
    /// pattern: first load per session at cache-write rate, subsequent
    /// loads at cache-read.
    pub(crate) est_cost_usd: Option<f64>,
    /// Always true when `est_tokens` is populated — the values are
    /// derived (not billing-truthy).
    pub(crate) estimated: bool,
}

pub(crate) async fn skills(
    State(s): State<AppState>,
    Query(q): Query<RangeQs>,
) -> Result<Json<Vec<EnrichedSkillRow>>, ApiError> {
    let path = s.db_path.clone();
    let rows = blocking(move || {
        skill_breakdown(
            path.as_ref(),
            q.since.as_deref(),
            q.until.as_deref(),
            q.provider.as_deref(),
        )
    })
    .await?
    .0;
    let catalog = tokio::task::spawn_blocking(token_dashboard_core::skills_catalog::cached_catalog)
        .await
        .map_err(|e| ApiError::internal(format!("join: {e}")))?;
    let sonnet = s.pricing.tier_fallback.get("sonnet").cloned().unwrap_or(
        token_dashboard_core::pricing::TierRates {
            input: 3.0,
            output: 15.0,
            cache_read: 0.30,
            cache_create_5m: 3.75,
            cache_create_1h: 6.0,
        },
    );
    let enriched: Vec<EnrichedSkillRow> = rows
        .into_iter()
        .map(|r| {
            let tokens_per_call =
                token_dashboard_core::skills_catalog::tokens_for(&r.skill, &catalog);
            let (est_tokens, est_cost_usd, estimated) = match tokens_per_call {
                Some(tpc) if tpc > 0 => {
                    let est = tpc * r.invocations.max(0);
                    // Help text on the Skills tab: first load per session
                    // is cache-write, subsequent loads are cache-read.
                    let first_loads = r.sessions.clamp(0, r.invocations);
                    let subsequent = (r.invocations - first_loads).max(0);
                    let cost = (first_loads as f64 * tpc as f64 * sonnet.cache_create_5m
                        + subsequent as f64 * tpc as f64 * sonnet.cache_read)
                        / 1_000_000.0;
                    (Some(est), Some(round6(cost)), true)
                }
                _ => (None, None, false),
            };
            EnrichedSkillRow {
                base: r,
                tokens_per_call,
                est_tokens,
                est_cost_usd,
                estimated,
            }
        })
        .collect();
    Ok(Json(enriched))
}
