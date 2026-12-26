//! Single-day drill-down behind the Calendar tab.

use axum::{
    extract::{Query, State},
    response::Json,
};
use serde::{Deserialize, Serialize};
use token_dashboard_core::day::{
    day_by_hour, day_by_model, day_by_project, day_by_session, day_session_turns, day_totals,
};
use token_dashboard_core::{cost_for, queries::first_prompts, Usage};

use crate::errors::{blocking, ApiError};
use crate::state::AppState;
use crate::util::{round4, round6};

#[derive(Serialize, Default)]
pub(crate) struct DayKpis {
    pub(crate) cost_usd: f64,
    pub(crate) input_tokens: i64,
    pub(crate) output_tokens: i64,
    pub(crate) cache_read_tokens: i64,
    pub(crate) cache_create_tokens: i64,
    pub(crate) turns: i64,
    pub(crate) sessions: i64,
}

#[derive(Serialize)]
pub(crate) struct DayGroupCost {
    pub(crate) key: String,
    pub(crate) cost: f64,
    pub(crate) tokens: i64,
}

#[derive(Serialize)]
pub(crate) struct DayHourCost {
    pub(crate) hour: i64,
    pub(crate) cost: f64,
    pub(crate) tokens: i64,
}

#[derive(Serialize)]
pub(crate) struct DaySessionCost {
    pub(crate) id: String,
    pub(crate) project: String,
    pub(crate) started: String,
    pub(crate) turns: i64,
    pub(crate) tokens: i64,
    pub(crate) cost: f64,
    pub(crate) first_prompt: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct DayResponse {
    pub(crate) date: String,
    pub(crate) kpis: DayKpis,
    pub(crate) sessions: Vec<DaySessionCost>,
    pub(crate) by_project: Vec<DayGroupCost>,
    pub(crate) by_model: Vec<DayGroupCost>,
    pub(crate) hourly: Vec<DayHourCost>,
}

#[derive(Deserialize)]
pub(crate) struct DayQuery {
    pub(crate) date: String,
}

// input + output + cache_create (cache_read deliberately excluded — matches
// the day KPI "tokens" column and the frontend's billable-token notion).
fn display_tokens(i: i64, o: i64, c5: i64, c1: i64) -> i64 {
    i + o + c5 + c1
}

fn is_ymd(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
}

pub(crate) async fn day(
    State(s): State<AppState>,
    Query(q): Query<DayQuery>,
) -> Result<Json<DayResponse>, ApiError> {
    if !is_ymd(&q.date) {
        return Err(ApiError::bad_request("date must be YYYY-MM-DD"));
    }
    let date = q.date.clone();
    let pricing = s.pricing.clone();
    let path = s.db_path.clone();
    let date_q = date.clone();
    let (totals, model_rows, proj_rows, hour_rows, sess_rows, turn_rows) = blocking(move || {
        let p = path.as_ref();
        Ok::<_, rusqlite::Error>((
            day_totals(p, &date_q)?,
            day_by_model(p, &date_q)?,
            day_by_project(p, &date_q)?,
            day_by_hour(p, &date_q)?,
            day_by_session(p, &date_q)?,
            day_session_turns(p, &date_q)?,
        ))
    })
    .await?
    .0;

    let price = |model: &str, u: &Usage| cost_for(model, u, &pricing).usd.unwrap_or(0.0);

    let mut by_model: Vec<DayGroupCost> = Vec::new();
    let mut total_cost = 0.0;
    let (mut ti, mut to, mut tcr, mut tcc) = (0i64, 0i64, 0i64, 0i64);
    for m in &model_rows {
        let u = Usage::from(m);
        let c = price(&m.model, &u);
        let tok = display_tokens(
            m.input_tokens,
            m.output_tokens,
            m.cache_create_5m_tokens,
            m.cache_create_1h_tokens,
        );
        total_cost += c;
        ti += m.input_tokens;
        to += m.output_tokens;
        tcr += m.cache_read_tokens;
        tcc += m.cache_create_5m_tokens + m.cache_create_1h_tokens;
        by_model.push(DayGroupCost {
            key: m.model.clone(),
            cost: round6(c),
            tokens: tok,
        });
    }
    by_model.sort_by(|a, b| {
        b.cost
            .partial_cmp(&a.cost)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.key.cmp(&b.key))
    });

    let mut proj_map: std::collections::HashMap<String, (f64, i64)> =
        std::collections::HashMap::new();
    for p in &proj_rows {
        let u = Usage::from(p);
        let e = proj_map.entry(p.project_slug.clone()).or_insert((0.0, 0));
        e.0 += price(&p.model, &u);
        e.1 += display_tokens(
            p.input_tokens,
            p.output_tokens,
            p.cache_create_5m_tokens,
            p.cache_create_1h_tokens,
        );
    }
    let mut by_project: Vec<DayGroupCost> = proj_map
        .into_iter()
        .map(|(k, (cost, tokens))| DayGroupCost {
            key: k,
            cost: round6(cost),
            tokens,
        })
        .collect();
    by_project.sort_by(|a, b| {
        b.cost
            .partial_cmp(&a.cost)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.key.cmp(&b.key))
    });

    let mut hourly: Vec<DayHourCost> = (0..24)
        .map(|h| DayHourCost {
            hour: h,
            cost: 0.0,
            tokens: 0,
        })
        .collect();
    for r in &hour_rows {
        if !(0..24).contains(&r.hour) {
            continue;
        }
        let u = Usage::from(r);
        let slot = &mut hourly[r.hour as usize];
        slot.cost += price(&r.model, &u);
        slot.tokens += display_tokens(
            r.input_tokens,
            r.output_tokens,
            r.cache_create_5m_tokens,
            r.cache_create_1h_tokens,
        );
    }
    for sl in &mut hourly {
        sl.cost = round6(sl.cost);
    }

    let turns_by_id: std::collections::HashMap<String, i64> = turn_rows
        .into_iter()
        .map(|t| (t.session_id, t.turns))
        .collect();
    let mut sess_map: std::collections::HashMap<String, DaySessionCost> =
        std::collections::HashMap::new();
    for r in &sess_rows {
        let u = Usage::from(r);
        let c = price(&r.model, &u);
        let tok = display_tokens(
            r.input_tokens,
            r.output_tokens,
            r.cache_create_5m_tokens,
            r.cache_create_1h_tokens,
        );
        let entry = sess_map
            .entry(r.session_id.clone())
            .or_insert_with(|| DaySessionCost {
                id: r.session_id.clone(),
                project: r.project_slug.clone(),
                started: r.started.clone(),
                turns: *turns_by_id.get(&r.session_id).unwrap_or(&0),
                tokens: 0,
                cost: 0.0,
                first_prompt: None,
            });
        entry.cost += c;
        entry.tokens += tok;
        if r.started < entry.started {
            entry.started = r.started.clone();
        }
    }
    let mut sessions: Vec<DaySessionCost> = sess_map.into_values().collect();
    for se in &mut sessions {
        se.cost = round6(se.cost);
    }
    sessions.sort_by(|a, b| {
        b.cost
            .partial_cmp(&a.cost)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.id.cmp(&b.id))
    });

    // First prompt per session (earliest non-empty user prompt_text).
    let fp_path = s.db_path.clone();
    let fp_ids: Vec<String> = sessions.iter().map(|se| se.id.clone()).collect();
    let mut fp_map = blocking(move || {
        let refs: Vec<&str> = fp_ids.iter().map(String::as_str).collect();
        first_prompts(fp_path.as_ref(), &refs)
    })
    .await?
    .0;
    for se in &mut sessions {
        se.first_prompt = fp_map.remove(&se.id);
    }

    Ok(Json(DayResponse {
        date,
        kpis: DayKpis {
            cost_usd: round4(total_cost),
            input_tokens: ti,
            output_tokens: to,
            cache_read_tokens: tcr,
            cache_create_tokens: tcc,
            turns: totals.turns,
            sessions: totals.sessions,
        },
        sessions,
        by_project,
        by_model,
        hourly,
    }))
}
