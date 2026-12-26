//! Alone in its file, so in its own process: it moves the temp folder.

use axum::{body::Body, http::Request};
use tower::ServiceExt;

use token_dashboard_cli::{app, AppState};
use token_dashboard_core::Pricing;

#[tokio::test]
async fn a_failed_export_leaves_no_temporary_file() {
    let dir = tempfile::TempDir::new().unwrap();
    let temp = dir.path().join("temp");
    std::fs::create_dir(&temp).unwrap();
    for var in ["TMP", "TEMP", "TMPDIR"] {
        std::env::set_var(var, &temp);
    }
    let db = dir.path().join("broken.db");
    std::fs::write(&db, vec![b'x'; 8192]).unwrap();
    let state = AppState::new(db, Pricing::embedded(), dir.path().to_path_buf());

    let req = Request::get("/api/export.db").body(Body::empty()).unwrap();
    let resp = app(state).oneshot(req).await.unwrap();

    assert_eq!(resp.status(), 500);
    let left: Vec<_> = std::fs::read_dir(&temp).unwrap().flatten().collect();
    assert!(left.is_empty(), "{left:?}");
}
