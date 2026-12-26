//! Session list and turn-by-turn detail.

use std::collections::HashMap;

use axum::{
    extract::{Path as AxumPath, Query, State},
    response::Json,
};
use serde::{Deserialize, Serialize};
use token_dashboard_core::{
    cost_for,
    queries::{
        first_prompts, recent_sessions, session_model_usage, session_tags, session_turns,
        SessionModelUsage, SessionRow, SessionTurn,
    },
    Pricing, Usage,
};

use crate::errors::{blocking, ApiError};
use crate::state::AppState;
use crate::util::{clamp_limit, round6};

pub(crate) async fn session(
    State(s): State<AppState>,
    AxumPath(sid): AxumPath<String>,
) -> Result<Json<Vec<SessionTurn>>, ApiError> {
    let path = s.db_path.clone();
    blocking(move || session_turns(path.as_ref(), &sid)).await
}

#[derive(Deserialize, Default)]
pub(crate) struct SessionsQs {
    #[serde(default)]
    pub(crate) limit: Option<i64>,
    /// `cost` ranks by spend; anything else keeps the latest first.
    #[serde(default)]
    pub(crate) order: Option<String>,
    #[serde(default)]
    pub(crate) since: Option<String>,
    #[serde(default)]
    pub(crate) until: Option<String>,
    #[serde(default)]
    pub(crate) tag: Option<String>,
    #[serde(default)]
    pub(crate) provider: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct SessionsResponse {
    #[serde(flatten)]
    pub(crate) base: SessionRow,
    pub(crate) cost_usd: f64,
    pub(crate) cost_estimated: bool,
    /// Top-billable model in this session (or null if no assistant turns).
    pub(crate) model: Option<String>,
    pub(crate) tags: Vec<String>,
    /// First non-empty user prompt in the session — populates the "first
    /// prompt" column in the sessions list.
    pub(crate) first_prompt: Option<String>,
}

/// Spend of one session across the models it used.
#[derive(Default)]
pub(crate) struct SessionRollup {
    pub(crate) cost_usd: f64,
    pub(crate) estimated: bool,
    /// The model with the most billable tokens; the first one wins a tie.
    pub(crate) model: Option<String>,
    top_billable: i64,
}

/// Price every (session, model) row and add it up per session.
pub(crate) fn roll_up_sessions(
    usage: &[SessionModelUsage],
    pricing: &Pricing,
) -> HashMap<String, SessionRollup> {
    let mut out: HashMap<String, SessionRollup> = HashMap::new();
    for u in usage {
        let entry = out.entry(u.session_id.clone()).or_default();
        let cost = cost_for(&u.model, &Usage::from(u), pricing);
        entry.cost_usd += cost.usd.unwrap_or(0.0);
        entry.estimated |= cost.estimated;
        let billable =
            u.input_tokens + u.output_tokens + u.cache_create_5m_tokens + u.cache_create_1h_tokens;
        if entry.model.is_none() || billable > entry.top_billable {
            entry.model = Some(u.model.clone());
            entry.top_billable = billable;
        }
    }
    out
}

pub(crate) async fn sessions(
    State(s): State<AppState>,
    Query(q): Query<SessionsQs>,
) -> Result<Json<Vec<SessionsResponse>>, ApiError> {
    let path = s.db_path.clone();
    let limit = clamp_limit(q.limit.unwrap_or(20), 20);
    let by_cost = q.order.as_deref() == Some("cost");
    let pricing = s.pricing.clone();
    let path_for_query = path.clone();
    let (rows, mut rollups) = blocking(move || {
        let db = path_for_query.as_ref();
        // Costs come from the price table, not from SQL: rank every session of
        // the window first, then cut.
        let mut rows: Vec<SessionRow> = recent_sessions(
            db,
            if by_cost { -1 } else { limit },
            q.since.as_deref(),
            q.until.as_deref(),
            q.tag.as_deref(),
            q.provider.as_deref(),
        )?;
        let ids: Vec<&str> = rows.iter().map(|r| r.session_id.as_str()).collect();
        let mut usage = Vec::new();
        // SQLite allows about 32,000 parameters in one statement.
        for chunk in ids.chunks(10_000) {
            usage.extend(session_model_usage(db, chunk)?);
        }
        let rollups = roll_up_sessions(&usage, &pricing);
        if by_cost {
            let cost = |r: &SessionRow| rollups.get(&r.session_id).map_or(0.0, |u| u.cost_usd);
            // Stable: sessions of equal cost stay in recent-first order.
            rows.sort_by(|a, b| cost(b).total_cmp(&cost(a)));
            rows.truncate(limit as usize);
        }
        Ok::<_, rusqlite::Error>((rows, rollups))
    })
    .await?
    .0;

    let ids: Vec<String> = rows.iter().map(|r| r.session_id.clone()).collect();

    // Tags lookup.
    let path_for_tags = path.clone();
    let ids_for_tags = ids.clone();
    let mut tag_map = blocking(move || {
        let refs: Vec<&str> = ids_for_tags.iter().map(String::as_str).collect();
        session_tags(path_for_tags.as_ref(), &refs)
    })
    .await?
    .0;

    // First prompt per session (earliest non-empty user prompt_text).
    let path_for_fp = path.clone();
    let ids_for_fp = ids.clone();
    let mut first_prompt_map = blocking(move || {
        let refs: Vec<&str> = ids_for_fp.iter().map(String::as_str).collect();
        first_prompts(path_for_fp.as_ref(), &refs)
    })
    .await?
    .0;

    let mut out: Vec<SessionsResponse> = Vec::with_capacity(rows.len());
    for row in rows {
        let sid = row.session_id.clone();
        let rollup = rollups.remove(&sid).unwrap_or_default();
        out.push(SessionsResponse {
            cost_usd: round6(rollup.cost_usd),
            cost_estimated: rollup.estimated,
            model: rollup.model,
            tags: tag_map.remove(&sid).unwrap_or_default(),
            first_prompt: first_prompt_map.remove(&sid),
            base: row,
        });
    }
    Ok(Json(out))
}
