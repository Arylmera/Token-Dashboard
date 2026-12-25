//! Build identity: health check and the OpenAPI document.

use axum::response::{IntoResponse, Json};
use serde::Serialize;

#[derive(Serialize)]
pub(crate) struct Health {
    pub(crate) ok: bool,
    pub(crate) version: &'static str,
}

pub(crate) async fn health() -> Json<Health> {
    Json(Health {
        ok: true,
        version: env!("CARGO_PKG_VERSION"),
    })
}

/// OpenAPI 3.1 spec for the entire HTTP surface.
///
/// Embedded at compile time so a binary release ships the spec
/// without a runtime FS dependency. The frontend's API tab fetches
/// this and renders it via Swagger UI.
pub(crate) const OPENAPI_JSON: &str = include_str!("../../openapi.json");

pub(crate) async fn openapi() -> impl IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        OPENAPI_JSON,
    )
}
