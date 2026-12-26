//! Attached read-only source databases.

use axum::{
    extract::{Path as AxumPath, State},
    http::StatusCode,
    response::Json,
};
use serde::{Deserialize, Serialize};
use token_dashboard_core::sources as src;
use token_dashboard_core::{list_sources, Source};

use crate::errors::{blocking, ApiError};
use crate::state::AppState;
use crate::util::MAX_UPLOAD_BYTES;

pub(crate) async fn sources(State(s): State<AppState>) -> Result<Json<Vec<Source>>, ApiError> {
    let path = s.db_path.clone();
    blocking(move || list_sources(path.as_ref())).await
}

#[derive(Deserialize, Default)]
pub(crate) struct SourceToggleBody {
    #[serde(default)]
    pub(crate) enabled: bool,
}

#[derive(Serialize)]
pub(crate) struct SourceToggleResponse {
    pub(crate) ok: bool,
    pub(crate) name: String,
    pub(crate) enabled: bool,
}

pub(crate) async fn sources_toggle(
    State(s): State<AppState>,
    AxumPath(name): AxumPath<String>,
    Json(body): Json<SourceToggleBody>,
) -> Result<Json<SourceToggleResponse>, ApiError> {
    if name.is_empty() {
        return Err(ApiError::bad_request("missing source name"));
    }
    let path = s.db_path.clone();
    let n_for_blocking = name.clone();
    let exists =
        blocking(move || src::set_source_enabled(path.as_ref(), &n_for_blocking, body.enabled))
            .await?
            .0;
    if !exists {
        return Err(ApiError::not_found("source not found"));
    }
    let _ = s.events.send(serde_json::json!({"type": "sources"}));
    Ok(Json(SourceToggleResponse {
        ok: true,
        name,
        enabled: body.enabled,
    }))
}

#[derive(Serialize)]
pub(crate) struct SourceDeleteResponse {
    pub(crate) ok: bool,
    pub(crate) name: String,
}

pub(crate) async fn sources_add(
    State(s): State<AppState>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> Result<Json<Source>, ApiError> {
    if body.is_empty() {
        return Err(ApiError::bad_request("empty body"));
    }
    if body.len() > MAX_UPLOAD_BYTES {
        return Err(ApiError {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            msg: format!("upload too large (max {MAX_UPLOAD_BYTES} bytes)"),
        });
    }
    let filename = headers
        .get("X-Source-Filename")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            format!("source-{secs}.db")
        });

    let path = s.db_path.clone();
    let bytes = body.to_vec();
    let row = tokio::task::spawn_blocking(move || {
        token_dashboard_core::sources::add_source(path.as_ref(), &filename, &bytes)
    })
    .await
    .map_err(|e| ApiError::internal(format!("join: {e}")))?;
    let row = match row {
        Ok(r) => r,
        Err(e) => return Err(ApiError::bad_request(e.to_string())),
    };
    let _ = s.events.send(serde_json::json!({"type": "sources"}));
    Ok(Json(row))
}

pub(crate) async fn sources_delete(
    State(s): State<AppState>,
    AxumPath(name): AxumPath<String>,
) -> Result<Json<SourceDeleteResponse>, ApiError> {
    if name.is_empty() {
        return Err(ApiError::bad_request("missing source name"));
    }
    let path = s.db_path.clone();
    let n_for_blocking = name.clone();
    let removed = blocking(move || src::remove_source(path.as_ref(), &n_for_blocking))
        .await?
        .0;
    if !removed {
        return Err(ApiError::not_found("source not found"));
    }
    let _ = s.events.send(serde_json::json!({"type": "sources"}));
    Ok(Json(SourceDeleteResponse { ok: true, name }))
}
