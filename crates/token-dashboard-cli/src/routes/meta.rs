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

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    /// `"get /api/day"` for every method of every `.route(...)` in `app`.
    fn routed() -> BTreeSet<String> {
        let source: String = include_str!("mod.rs")
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .flat_map(|l| l.chars().filter(|c| !c.is_whitespace()))
            .collect();
        // What follows mounts the static files.
        operations(source.split(".with_state(").next().unwrap())
    }

    /// `source` has no whitespace, so a chain that rustfmt breaks over lines
    /// reads like one that fits.
    fn operations(source: &str) -> BTreeSet<String> {
        for unseen in [".merge(", ".nest(", ".route_service(", ",any(", ",on("] {
            assert!(!source.contains(unseen), "cannot read `{unseen}`");
        }
        let mut out = BTreeSet::new();
        for call in source.split(".route(").skip(1) {
            let path = call.split('"').nth(1).unwrap();
            let path: Vec<String> = path
                .split('/')
                .map(|seg| match seg.strip_prefix(':') {
                    Some(name) => format!("{{{name}}}"),
                    None => seg.to_string(),
                })
                .collect();
            for method in ["get", "post", "delete", "put", "patch", "head", "options"] {
                // `,get(`, `).post(` or `routing::delete(`, never `target(`.
                if [",", ".", ":"]
                    .iter()
                    .any(|before| call.contains(&format!("{before}{method}(")))
                {
                    out.insert(format!("{method} {}", path.join("/")));
                }
            }
        }
        out
    }

    #[test]
    fn operations_reads_every_method_of_a_chain() {
        let source = r#".route("/api/x/:id",get(a).post(target).delete(c),).route("/y",axum::routing::put(d))"#;
        let want = [
            "delete /api/x/{id}",
            "get /api/x/{id}",
            "post /api/x/{id}",
            "put /y",
        ];
        assert_eq!(operations(source), want.map(String::from).into());
    }

    #[test]
    fn openapi_lists_exactly_the_routes_of_the_router() {
        let spec: serde_json::Value = serde_json::from_str(super::OPENAPI_JSON).unwrap();
        let documented: BTreeSet<String> = spec["paths"]
            .as_object()
            .unwrap()
            .iter()
            .flat_map(|(path, ops)| {
                let ops = ops.as_object().unwrap();
                ops.keys().map(move |m| format!("{m} {path}"))
            })
            .collect();
        let routed = routed();
        assert!(routed.len() > 60, "the router source was not parsed");
        let missing: Vec<_> = routed.difference(&documented).collect();
        let stale: Vec<_> = documented.difference(&routed).collect();
        assert!(missing.is_empty(), "add to openapi.json: {missing:?}");
        assert!(stale.is_empty(), "no such route, drop it: {stale:?}");
    }
}
