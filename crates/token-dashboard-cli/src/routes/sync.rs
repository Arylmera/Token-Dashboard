//! Snapshot sharing between machines: host side and remote sources.

use axum::{
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
    response::Json,
};
use serde::Deserialize;

use crate::errors::{blocking, blocking_unit, run_db, ApiError};
use crate::state::AppState;

// --- multi-machine sync (plan 11) ---------------------------------------
//
// Host side: `/api/sync/snapshot` returns every message + tool_call newer
// than `?since=`, gated by a Bearer token from the env var
// `TOKEN_DASHBOARD_SYNC_TOKEN`. The endpoint is disabled (503) when the
// env var is unset so a careless `cargo run` doesn't expose data on a
// shared box. Tokens never round-trip through preferences — only the
// viewer that initiates the pull stores them.
//
// Viewer side: `/api/remote-sources` is a CRUD over the local
// `remote_sources` table. `POST /api/remote-sources/:id/sync` triggers
// a one-shot pull + merge for that source.

#[derive(Deserialize, Default)]
pub(crate) struct SnapshotQuery {
    pub(crate) since: Option<String>,
}

pub(crate) async fn sync_snapshot_handler(
    State(s): State<AppState>,
    headers: axum::http::HeaderMap,
    Query(q): Query<SnapshotQuery>,
) -> Result<Json<token_dashboard_core::sync_snapshot::Snapshot>, ApiError> {
    let provided = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(str::to_string);
    let path = s.db_path.clone();
    let since = q.since;
    let out = tokio::task::spawn_blocking(move || {
        // Two accepted tokens: the env var (headless CLI path) and the
        // stored preference when "share this machine" is on (GUI path).
        let env_tok = std::env::var("TOKEN_DASHBOARD_SYNC_TOKEN")
            .ok()
            .filter(|t| !t.is_empty());
        let share_tok =
            match token_dashboard_core::preferences::get_sync_share_enabled(path.as_ref()) {
                Ok(true) => token_dashboard_core::preferences::get_sync_share_token(path.as_ref())
                    .unwrap_or(None),
                _ => None,
            };
        let accepted: Vec<String> = [env_tok, share_tok].into_iter().flatten().collect();
        if accepted.is_empty() {
            return Err(ApiError {
                status: StatusCode::SERVICE_UNAVAILABLE,
                msg: "sync disabled — enable sharing in Settings or set \
                      TOKEN_DASHBOARD_SYNC_TOKEN"
                    .into(),
            });
        }
        match provided {
            Some(ref p) if accepted.iter().any(|t| t == p) => {}
            _ => {
                return Err(ApiError {
                    status: StatusCode::UNAUTHORIZED,
                    msg: "bearer token mismatch".into(),
                });
            }
        }
        token_dashboard_core::sync_snapshot::build(path.as_ref(), since.as_deref())
            .map_err(|e| ApiError::internal(format!("db: {e}")))
    })
    .await
    .map_err(|e| ApiError::internal(format!("join: {e}")))??;
    Ok(Json(out))
}

// --- "share this machine" host-mode config (Settings card) ---------------

#[derive(serde::Serialize)]
pub(crate) struct SyncHostStatus {
    pub(crate) enabled: bool,
    pub(crate) port: i64,
    /// Returned in clear: this route is only reachable on the loopback
    /// server (the share listener exposes /api/sync/snapshot alone), and
    /// the owner needs to copy the token to the viewer machine.
    pub(crate) token: Option<String>,
    pub(crate) listening: bool,
}

pub(crate) async fn sync_host_get(
    State(s): State<AppState>,
) -> Result<Json<SyncHostStatus>, ApiError> {
    let listening = s.share.lock().await.is_some();
    let path = s.db_path.clone();
    blocking(move || {
        Ok::<_, rusqlite::Error>(SyncHostStatus {
            enabled: token_dashboard_core::preferences::get_sync_share_enabled(path.as_ref())?,
            port: token_dashboard_core::preferences::get_sync_share_port(path.as_ref())?,
            token: token_dashboard_core::preferences::get_sync_share_token(path.as_ref())?,
            listening,
        })
    })
    .await
}

#[derive(Deserialize)]
pub(crate) struct SyncHostBody {
    pub(crate) enabled: bool,
    pub(crate) port: Option<i64>,
    /// Omitted / empty keeps the stored token.
    pub(crate) token: Option<String>,
}

pub(crate) async fn sync_host_post(
    State(s): State<AppState>,
    Json(body): Json<SyncHostBody>,
) -> Result<Json<SyncHostStatus>, ApiError> {
    let path = s.db_path.clone();
    blocking_unit(move || {
        token_dashboard_core::preferences::set_sync_share_enabled(path.as_ref(), body.enabled)?;
        if let Some(p) = body.port {
            token_dashboard_core::preferences::set_sync_share_port(path.as_ref(), p)?;
        }
        if let Some(t) = body
            .token
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            token_dashboard_core::preferences::set_sync_share_token(path.as_ref(), Some(t))?;
        }
        Ok::<_, rusqlite::Error>(())
    })
    .await?;
    if let Err(msg) = crate::sync_host::apply_share_config(&s).await {
        // Roll the toggle back so the stored state matches reality —
        // the listener is not running.
        let path = s.db_path.clone();
        let _ = blocking_unit(move || {
            token_dashboard_core::preferences::set_sync_share_enabled(path.as_ref(), false)
                .map(|_| ())
        })
        .await;
        return Err(ApiError {
            status: StatusCode::BAD_REQUEST,
            msg,
        });
    }
    sync_host_get(State(s)).await
}

#[derive(Deserialize)]
pub(crate) struct AddRemoteBody {
    pub(crate) label: String,
    pub(crate) base_url: String,
    pub(crate) bearer: Option<String>,
}

pub(crate) async fn remote_sources_list(
    State(s): State<AppState>,
) -> Result<Json<Vec<token_dashboard_core::remote_sources::RemoteSource>>, ApiError> {
    let path = s.db_path.clone();
    blocking(move || token_dashboard_core::remote_sources::list(path.as_ref())).await
}

pub(crate) async fn remote_sources_add(
    State(s): State<AppState>,
    Json(body): Json<AddRemoteBody>,
) -> Result<Json<token_dashboard_core::remote_sources::RemoteSource>, ApiError> {
    let path = s.db_path.clone();
    let added = run_db(move || {
        token_dashboard_core::remote_sources::add(
            path.as_ref(),
            &body.label,
            &body.base_url,
            body.bearer.as_deref().filter(|s| !s.is_empty()),
        )
    })
    .await?;
    added.map(Json).map_err(|e| match e {
        rusqlite::Error::InvalidParameterName(msg) => ApiError::bad_request(msg),
        e if e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) => {
            ApiError::bad_request("this address is already in the list")
        }
        e => ApiError::internal(format!("db: {e}")),
    })
}

pub(crate) async fn remote_sources_delete(
    State(s): State<AppState>,
    AxumPath(id): AxumPath<i64>,
) -> Result<StatusCode, ApiError> {
    let path = s.db_path.clone();
    let ok = blocking_unit(move || {
        token_dashboard_core::remote_sources::delete(path.as_ref(), id).map(|_| ())
    })
    .await;
    ok?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Default)]
pub(crate) struct ToggleBody {
    pub(crate) enabled: Option<bool>,
}

pub(crate) async fn remote_sources_toggle(
    State(s): State<AppState>,
    AxumPath(id): AxumPath<i64>,
    Json(body): Json<ToggleBody>,
) -> Result<StatusCode, ApiError> {
    let want = body.enabled.unwrap_or(true);
    let path = s.db_path.clone();
    let ok = blocking_unit(move || {
        token_dashboard_core::remote_sources::set_enabled(path.as_ref(), id, want).map(|_| ())
    })
    .await;
    ok?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn remote_sources_sync(
    State(s): State<AppState>,
    AxumPath(id): AxumPath<i64>,
) -> Result<Json<token_dashboard_core::sync_snapshot::MergeStats>, ApiError> {
    let path = s.db_path.clone();
    let source =
        blocking(move || token_dashboard_core::remote_sources::get(path.as_ref(), id)).await?;
    match source.0 {
        None => return Err(ApiError::not_found("unknown remote source")),
        Some(row) if !row.enabled => {
            return Err(ApiError::bad_request("remote source disabled"));
        }
        Some(_) => {}
    }
    let path = s.db_path.clone();
    let join_result = tokio::task::spawn_blocking(move || {
        crate::remote_sync::pull_remote_once(path.as_ref(), id)
    })
    .await;
    let stats = join_result
        .map_err(|e| ApiError::internal(format!("join: {e}")))?
        .map_err(ApiError::internal)?;
    Ok(Json(stats))
}
