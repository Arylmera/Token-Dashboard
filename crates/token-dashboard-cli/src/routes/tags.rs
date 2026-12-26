//! Tag lists, tag totals and session tagging.

use axum::{
    extract::{Path as AxumPath, State},
    response::Json,
};
use serde::{Deserialize, Serialize};
use token_dashboard_core::{
    cost_for,
    queries::{
        add_session_tag, all_tags, normalise_tag, remove_session_tag, session_tags, tag_aggregates,
        tag_session_counts, TagRow,
    },
    Usage,
};

use crate::errors::{blocking, ApiError};
use crate::state::AppState;
use crate::util::round4;

pub(crate) async fn tags(State(s): State<AppState>) -> Result<Json<Vec<TagRow>>, ApiError> {
    let path = s.db_path.clone();
    blocking(move || all_tags(path.as_ref())).await
}

#[derive(Serialize)]
pub(crate) struct TagSummaryRow {
    pub(crate) tag: String,
    pub(crate) sessions: i64,
    pub(crate) total_tokens: i64,
    pub(crate) cost_usd: f64,
    pub(crate) first_seen: Option<String>,
    pub(crate) last_seen: Option<String>,
}

pub(crate) async fn tags_summary(
    State(s): State<AppState>,
) -> Result<Json<Vec<TagSummaryRow>>, ApiError> {
    let path_a = s.db_path.clone();
    let path_b = s.db_path.clone();
    let aggregates = blocking(move || tag_aggregates(path_a.as_ref())).await?.0;
    let counts = blocking(move || tag_session_counts(path_b.as_ref()))
        .await?
        .0;
    let pricing = s.prices().await?;

    let mut by_tag: std::collections::BTreeMap<String, TagSummaryRow> = Default::default();
    for row in aggregates {
        let entry = by_tag
            .entry(row.tag.clone())
            .or_insert_with(|| TagSummaryRow {
                tag: row.tag.clone(),
                sessions: 0,
                total_tokens: 0,
                cost_usd: 0.0,
                first_seen: None,
                last_seen: None,
            });
        let cost = row
            .model
            .as_deref()
            .map(|m| cost_for(m, &Usage::from(&row), &pricing).usd.unwrap_or(0.0))
            .unwrap_or(0.0);
        entry.cost_usd += cost;
        entry.total_tokens += row.input_tokens
            + row.output_tokens
            + row.cache_read_tokens
            + row.cache_create_5m_tokens
            + row.cache_create_1h_tokens;
        entry.first_seen = match (entry.first_seen.take(), row.first_seen) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        entry.last_seen = match (entry.last_seen.take(), row.last_seen) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
    }

    for c in counts {
        if let Some(entry) = by_tag.get_mut(&c.tag) {
            entry.sessions = c.sessions;
        } else {
            // Tag exists with sessions but no assistant messages — still
            // surface it so users can prune empty tags from the UI.
            by_tag.insert(
                c.tag.clone(),
                TagSummaryRow {
                    tag: c.tag,
                    sessions: c.sessions,
                    total_tokens: 0,
                    cost_usd: 0.0,
                    first_seen: None,
                    last_seen: None,
                },
            );
        }
    }

    let mut out: Vec<TagSummaryRow> = by_tag
        .into_values()
        .map(|mut r| {
            r.cost_usd = round4(r.cost_usd);
            r
        })
        .collect();
    out.sort_by(|a, b| {
        b.cost_usd
            .partial_cmp(&a.cost_usd)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.tag.cmp(&b.tag))
    });
    Ok(Json(out))
}

#[derive(Deserialize, Default)]
pub(crate) struct SessionTagsBody {
    #[serde(default)]
    pub(crate) add: Vec<String>,
    #[serde(default)]
    pub(crate) remove: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct SessionTagsResponse {
    pub(crate) ok: bool,
    pub(crate) added: Vec<String>,
    pub(crate) removed: Vec<String>,
    pub(crate) tags: Vec<String>,
}

pub(crate) async fn session_tags_post(
    State(s): State<AppState>,
    AxumPath(sid): AxumPath<String>,
    Json(body): Json<SessionTagsBody>,
) -> Result<Json<SessionTagsResponse>, ApiError> {
    if sid.is_empty() {
        return Err(ApiError::bad_request("missing session id"));
    }
    let path = s.db_path.clone();
    let sid_for_writes = sid.clone();
    let body_for_writes = body;
    let (added, removed) = blocking(move || -> rusqlite::Result<(Vec<String>, Vec<String>)> {
        let mut added = Vec::new();
        let mut removed = Vec::new();
        for raw in &body_for_writes.add {
            let t = normalise_tag(raw);
            if t.is_empty() {
                continue;
            }
            add_session_tag(path.as_ref(), &sid_for_writes, &t)?;
            added.push(t);
        }
        for raw in &body_for_writes.remove {
            let t = normalise_tag(raw);
            if t.is_empty() {
                continue;
            }
            remove_session_tag(path.as_ref(), &sid_for_writes, &t)?;
            removed.push(t);
        }
        Ok((added, removed))
    })
    .await?
    .0;

    let path_for_read = s.db_path.clone();
    let sid_for_read = sid.clone();
    let mut tag_map =
        blocking(move || session_tags(path_for_read.as_ref(), &[sid_for_read.as_str()]))
            .await?
            .0;
    let tags = tag_map.remove(&sid).unwrap_or_default();

    let _ = s
        .events
        .send(serde_json::json!({"type": "tags", "session_id": sid}));

    Ok(Json(SessionTagsResponse {
        ok: true,
        added,
        removed,
        tags,
    }))
}
