//! CSV, JSON and SQLite exports.

use axum::extract::{Query, State};
use serde::Serialize;
use token_dashboard_core::{
    cost_for,
    queries::{first_prompts, recent_sessions, session_model_usage, session_tags},
    Pricing, Usage,
};

use crate::errors::{blocking, ApiError};
use crate::state::AppState;
use crate::util::{push_csv_row, tempfile_path, unix_compact_stamp};

use super::sessions::SessionsQs;

#[derive(Serialize)]
pub(crate) struct SessionExportRow {
    pub(crate) session_id: String,
    pub(crate) project_slug: String,
    pub(crate) project_name: String,
    pub(crate) started: Option<String>,
    pub(crate) ended: Option<String>,
    pub(crate) turns: i64,
    pub(crate) tokens: i64,
    pub(crate) cost_usd: f64,
    pub(crate) model: Option<String>,
    pub(crate) tags: Vec<String>,
    pub(crate) first_prompt: Option<String>,
}

pub(crate) fn compute_session_export(
    path: &std::path::Path,
    pricing: &Pricing,
    since: Option<&str>,
    until: Option<&str>,
    tag: Option<&str>,
    provider: Option<&str>,
) -> rusqlite::Result<Vec<SessionExportRow>> {
    let rows = recent_sessions(path, 10_000, since, until, tag, provider)?;
    let ids: Vec<String> = rows.iter().map(|r| r.session_id.clone()).collect();
    let id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let usage = session_model_usage(path, &id_refs)?;
    let tags_map = session_tags(path, &id_refs)?;
    let fp_map = first_prompts(path, &id_refs)?;

    use std::collections::HashMap;
    let mut cost: HashMap<String, f64> = ids.iter().map(|s| (s.clone(), 0.0)).collect();
    let mut top_model: HashMap<String, (Option<String>, i64)> =
        ids.iter().map(|s| (s.clone(), (None, -1))).collect();
    for u in &usage {
        let cr = cost_for(&u.model, &Usage::from(u), pricing);
        if let Some(usd) = cr.usd {
            *cost.entry(u.session_id.clone()).or_default() += usd;
        }
        let billable =
            u.input_tokens + u.output_tokens + u.cache_create_5m_tokens + u.cache_create_1h_tokens;
        let entry = top_model.entry(u.session_id.clone()).or_insert((None, -1));
        if billable > entry.1 {
            *entry = (Some(u.model.clone()), billable);
        }
    }

    Ok(rows
        .into_iter()
        .map(|r| SessionExportRow {
            cost_usd: cost.get(&r.session_id).copied().unwrap_or(0.0),
            model: top_model.get(&r.session_id).and_then(|(m, _)| m.clone()),
            tags: tags_map.get(&r.session_id).cloned().unwrap_or_default(),
            first_prompt: fp_map.get(&r.session_id).cloned(),
            session_id: r.session_id,
            project_slug: r.project_slug,
            project_name: r.project_name,
            started: r.started,
            ended: r.ended,
            turns: r.turns,
            tokens: r.tokens,
        })
        .collect())
}

pub(crate) async fn export_csv(
    State(s): State<AppState>,
    Query(q): Query<SessionsQs>,
) -> Result<axum::response::Response, ApiError> {
    let path = s.db_path.clone();
    let pricing = s.pricing.clone();
    let tag = q.tag.clone();
    let csv_text = blocking(move || -> rusqlite::Result<String> {
        let rows = compute_session_export(
            path.as_ref(),
            &pricing,
            q.since.as_deref(),
            q.until.as_deref(),
            tag.as_deref(),
            q.provider.as_deref(),
        )?;
        let mut buf = String::new();
        buf.push_str("session_id,project_slug,project_name,started,ended,turns,tokens,cost_usd,model,tags,first_prompt\n");
        for r in &rows {
            let cost_str = format!("{:.6}", r.cost_usd);
            let first_prompt = r
                .first_prompt
                .as_deref()
                .map(|s| s.replace(['\r', '\n'], " "))
                .unwrap_or_default();
            push_csv_row(
                &mut buf,
                &[
                    &r.session_id,
                    &r.project_slug,
                    &r.project_name,
                    r.started.as_deref().unwrap_or(""),
                    r.ended.as_deref().unwrap_or(""),
                    &r.turns.to_string(),
                    &r.tokens.to_string(),
                    &cost_str,
                    r.model.as_deref().unwrap_or(""),
                    &r.tags.join(","),
                    &first_prompt,
                ],
            );
        }
        Ok(buf)
    })
    .await?
    .0;

    let mut resp = axum::response::Response::new(axum::body::Body::from(csv_text));
    let headers = resp.headers_mut();
    headers.insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    headers.insert(
        axum::http::header::CONTENT_DISPOSITION,
        axum::http::HeaderValue::from_static(
            "attachment; filename=\"token-dashboard-sessions.csv\"",
        ),
    );
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    Ok(resp)
}

pub(crate) async fn export_json(
    State(s): State<AppState>,
    Query(q): Query<SessionsQs>,
) -> Result<axum::response::Response, ApiError> {
    let path = s.db_path.clone();
    let pricing = s.pricing.clone();
    let tag = q.tag.clone();
    let rows = blocking(move || {
        compute_session_export(
            path.as_ref(),
            &pricing,
            q.since.as_deref(),
            q.until.as_deref(),
            tag.as_deref(),
            q.provider.as_deref(),
        )
    })
    .await?
    .0;
    let body = serde_json::to_vec_pretty(&rows)
        .map_err(|e| ApiError::internal(format!("serialize: {e}")))?;
    let mut resp = axum::response::Response::new(axum::body::Body::from(body));
    let headers = resp.headers_mut();
    headers.insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json; charset=utf-8"),
    );
    headers.insert(
        axum::http::header::CONTENT_DISPOSITION,
        axum::http::HeaderValue::from_static(
            "attachment; filename=\"token-dashboard-sessions.json\"",
        ),
    );
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    Ok(resp)
}

pub(crate) async fn export_db(
    State(s): State<AppState>,
) -> Result<axum::response::Response, ApiError> {
    let path = s.db_path.clone();
    let body = tokio::task::spawn_blocking(move || -> rusqlite::Result<Vec<u8>> {
        // Backup to a tempfile (sqlite handles locking cleanly that way),
        // read into memory, then return. Mirrors the python helper.
        let tmp = tempfile_path()?;
        {
            let src = rusqlite::Connection::open(path.as_ref())?;
            let mut dst = rusqlite::Connection::open(&tmp)?;
            let backup = rusqlite::backup::Backup::new(&src, &mut dst)?;
            backup.run_to_completion(64, std::time::Duration::from_millis(0), None)?;
        }
        let bytes = std::fs::read(&tmp)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        let _ = std::fs::remove_file(&tmp);
        Ok(bytes)
    })
    .await
    .map_err(|e| ApiError::internal(format!("join: {e}")))?
    .map_err(|e| ApiError::internal(format!("backup: {e}")))?;

    let stamp = unix_compact_stamp();
    let mut resp = axum::response::Response::new(axum::body::Body::from(body));
    let headers = resp.headers_mut();
    headers.insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/x-sqlite3"),
    );
    headers.insert(
        axum::http::header::CONTENT_DISPOSITION,
        format!("attachment; filename=\"token-dashboard-{stamp}.db\"")
            .parse()
            .unwrap(),
    );
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    Ok(resp)
}
