//! Usage over time: daily, hourly, activity heatmap, burn rate and anomalies.

use axum::{
    extract::{Query, State},
    response::Json,
};
use serde::{Deserialize, Serialize};
use token_dashboard_core::{
    cost_for,
    queries::{
        activity_heatmap, daily_model_breakdown, daily_token_breakdown, hourly_breakdown,
        HeatmapCell,
    },
    Usage,
};

use crate::errors::{blocking, ApiError};
use crate::state::{AppState, RangeQs};
use crate::util::{round4, round6};

#[derive(Serialize)]
pub(crate) struct DailyRowWithCost {
    pub(crate) day: String,
    pub(crate) input_tokens: i64,
    pub(crate) output_tokens: i64,
    pub(crate) cache_read_tokens: i64,
    pub(crate) cache_create_tokens: i64,
    pub(crate) cost_usd: f64,
}

pub(crate) async fn daily(
    State(s): State<AppState>,
    Query(q): Query<RangeQs>,
) -> Result<Json<Vec<DailyRowWithCost>>, ApiError> {
    let path = s.db_path.clone();
    let q2 = q.clone();
    let token_rows = blocking(move || {
        daily_token_breakdown(
            path.as_ref(),
            q.since.as_deref(),
            q.until.as_deref(),
            q.provider.as_deref(),
        )
    })
    .await?
    .0;
    let path2 = s.db_path.clone();
    let priced = blocking(move || {
        daily_model_breakdown(
            path2.as_ref(),
            q2.since.as_deref(),
            q2.until.as_deref(),
            q2.provider.as_deref(),
        )
    })
    .await?
    .0;
    let pricing = s.prices().await?;
    let mut cost_by_day: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    for r in priced {
        let cr = cost_for(&r.model, &Usage::from(&r), &pricing);
        if let Some(usd) = cr.usd {
            *cost_by_day.entry(r.day).or_insert(0.0) += usd;
        }
    }
    let out = token_rows
        .into_iter()
        .map(|d| {
            let cost = cost_by_day.get(&d.day).copied().unwrap_or(0.0);
            DailyRowWithCost {
                day: d.day,
                input_tokens: d.input_tokens,
                output_tokens: d.output_tokens,
                cache_read_tokens: d.cache_read_tokens,
                cache_create_tokens: d.cache_create_tokens,
                cost_usd: round4(cost),
            }
        })
        .collect();
    Ok(Json(out))
}

#[derive(Deserialize, Default)]
pub(crate) struct BurnRateQuery {
    pub(crate) window_days: Option<u32>,
}

pub(crate) async fn burn_rate_handler(
    State(s): State<AppState>,
    Query(q): Query<BurnRateQuery>,
) -> Result<Json<token_dashboard_core::burn_rate::BurnRate>, ApiError> {
    let window = q.window_days.unwrap_or(7).clamp(1, 90);
    let path = s.db_path.clone();
    let pricing = s.prices().await?;
    blocking(move || token_dashboard_core::burn_rate::burn_rate(path.as_ref(), window, &pricing))
        .await
}

#[derive(Deserialize, Default)]
pub(crate) struct AnomalyQuery {
    pub(crate) days: Option<u32>,
    pub(crate) k: Option<f64>,
}

pub(crate) async fn anomalies_handler(
    State(s): State<AppState>,
    Query(q): Query<AnomalyQuery>,
) -> Result<Json<Vec<token_dashboard_core::anomaly::Anomaly>>, ApiError> {
    let days = q.days.unwrap_or(30).clamp(1, 365);
    let k = q.k.unwrap_or(3.0).max(0.5);
    let path = s.db_path.clone();
    let pricing = s.prices().await?;
    blocking(move || token_dashboard_core::anomaly::detect_db(path.as_ref(), days, k, &pricing))
        .await
}

#[derive(Deserialize, Default)]
pub(crate) struct HourlyQs {
    #[serde(default)]
    pub(crate) hours: Option<i64>,
    #[serde(default)]
    pub(crate) provider: Option<String>,
}

/// One slot in the hourly response — fields the frontend's
/// `buildHourly` / `buildBurn` consume. The slot at index
/// `hours - 1 - hour_ago` represents activity that ended N hours ago,
/// so `arr[arr.length - 1]` is the current hour.
#[derive(Serialize, Default)]
pub(crate) struct HourlySlot {
    pub(crate) hour_ago: i64,
    pub(crate) cost_usd: f64,
    pub(crate) input_tokens: i64,
    pub(crate) output_tokens: i64,
    pub(crate) cache_read_tokens: i64,
    pub(crate) cache_create_5m_tokens: i64,
    pub(crate) cache_create_1h_tokens: i64,
}

pub(crate) async fn hourly(
    State(s): State<AppState>,
    Query(q): Query<HourlyQs>,
) -> Result<Json<Vec<HourlySlot>>, ApiError> {
    let path = s.db_path.clone();
    let hours = q.hours.unwrap_or(24).max(1);
    let provider = q.provider.clone();
    let rows = blocking(move || hourly_breakdown(path.as_ref(), hours, provider.as_deref()))
        .await?
        .0;
    // Bucket the (hour_ago, model) rows into per-hour slots, summing
    // tokens across models and computing cost via the embedded
    // pricing table. The frontend treats the array as oldest-first:
    // index i → (hours - 1 - i) hours ago, so arr[arr.length - 1] is
    // the current hour (what buildBurn keys on as "rate").
    let pricing = s.prices().await?;
    let n = hours as usize;
    let mut slots: Vec<HourlySlot> = (0..n)
        .map(|i| HourlySlot {
            hour_ago: (n as i64) - 1 - (i as i64),
            ..HourlySlot::default()
        })
        .collect();
    for r in rows {
        if r.hour_ago < 0 || r.hour_ago >= hours {
            continue;
        }
        let idx = (n as i64) - 1 - r.hour_ago;
        if idx < 0 || idx as usize >= n {
            continue;
        }
        let slot = &mut slots[idx as usize];
        slot.input_tokens += r.input_tokens;
        slot.output_tokens += r.output_tokens;
        slot.cache_read_tokens += r.cache_read_tokens;
        slot.cache_create_5m_tokens += r.cache_create_5m_tokens;
        slot.cache_create_1h_tokens += r.cache_create_1h_tokens;
        let cr = cost_for(&r.model, &Usage::from(&r), &pricing);
        if let Some(usd) = cr.usd {
            slot.cost_usd += usd;
        }
    }
    for s in &mut slots {
        s.cost_usd = round6(s.cost_usd);
    }
    Ok(Json(slots))
}

#[derive(Deserialize)]
pub(crate) struct ActivityQs {
    pub(crate) days: Option<i64>,
    pub(crate) provider: Option<String>,
}

/// Activity heatmap: turn counts bucketed by local weekday and hour over the
/// last `days` days (default 7). Aggregated in SQL with no session-row cap,
/// so it reflects the whole window rather than the most recent N sessions.
pub(crate) async fn activity(
    State(s): State<AppState>,
    Query(q): Query<ActivityQs>,
) -> Result<Json<Vec<HeatmapCell>>, ApiError> {
    let path = s.db_path.clone();
    let days = q.days.unwrap_or(7).max(1);
    let provider = q.provider.clone();
    let rows = blocking(move || activity_heatmap(path.as_ref(), days, provider.as_deref()))
        .await?
        .0;
    Ok(Json(rows))
}
