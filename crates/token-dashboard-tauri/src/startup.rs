//! Startup helpers: paths, port and the readiness probe.

use std::path::PathBuf;
use std::time::Duration;

use token_dashboard_core::default_db_path;

const READY_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) fn projects_dir_default() -> PathBuf {
    let mut p = default_db_path();
    p.pop();
    p.join("projects")
}

pub(crate) fn frontend_static_dir(context: &tauri::Context) -> Option<PathBuf> {
    // Bundled installs ship the frontend as Tauri resources (see
    // `bundle.resources` in tauri.conf.json). Use Tauri's resource_dir
    // resolver — handles the platform layout differences (Windows MSI
    // installs alongside the exe, macOS bundles under
    // `Contents/Resources/`, Linux debs under `/usr/lib/<app>/`).
    if let Ok(res) =
        tauri::utils::platform::resource_dir(context.package_info(), &tauri::utils::Env::default())
    {
        let candidate = res.join("frontend");
        if candidate.join("index.html").exists() {
            return Some(candidate);
        }
    }
    // Fallback for `cargo run` scenarios: walk upward from the exe
    // looking for the in-repo `frontend/` dir, then check the cwd.
    if let Ok(exe) = std::env::current_exe() {
        let mut cur = exe.parent().map(|p| p.to_path_buf());
        while let Some(dir) = cur {
            let candidate = dir.join("frontend").join("index.html");
            if candidate.exists() {
                return Some(dir.join("frontend"));
            }
            cur = dir.parent().map(|p| p.to_path_buf());
        }
    }
    let cwd = std::env::current_dir().ok()?;
    let candidate = cwd.join("frontend");
    if candidate.join("index.html").exists() {
        Some(candidate)
    } else {
        None
    }
}

pub(crate) async fn pick_free_port() -> std::io::Result<u16> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    drop(listener);
    Ok(port)
}

pub(crate) async fn wait_for_ready(port: u16) -> Result<(), String> {
    let url = format!("http://127.0.0.1:{port}/api/health");
    let started = std::time::Instant::now();
    loop {
        if started.elapsed() > READY_TIMEOUT {
            return Err(format!(
                "backend did not become ready within {}s",
                READY_TIMEOUT.as_secs()
            ));
        }
        let ok = tokio::task::spawn_blocking({
            let url = url.clone();
            move || {
                ureq::get(&url)
                    .timeout(Duration::from_millis(800))
                    .call()
                    .is_ok()
            }
        })
        .await
        .unwrap_or(false);
        if ok {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}
