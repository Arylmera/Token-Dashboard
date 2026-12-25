// Tauri shell. Single process: spawns the embedded axum server inside
// the Tauri runtime, points a webview at the bound localhost URL, owns
// the tray.
//
// Replaces the python+Electron stack from 3.x. The server is the same
// code the headless `token-dashboard` cli runs — we link
// `token-dashboard-cli` as a library and call `app(state)` directly,
// so there's no subprocess to spawn or kill.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod alerts;
mod browser;
mod glass;
mod live;
mod startup;
mod tray;
mod update;
mod widget;
mod windows;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

use token_dashboard_cli::{
    app as build_router, spawn_remote_sync_loop, spawn_scan_loop, spawn_share_if_enabled,
    spawn_startup_oauth_sync, AppState,
};

use token_dashboard_core::{default_db_path, Pricing};

use crate::alerts::spawn_budget_alert_listener;
use crate::glass::{apply_glass, GlassState};
use crate::startup::{frontend_static_dir, pick_free_port, projects_dir_default, wait_for_ready};
use crate::tray::{build_tray, spawn_tray_updater};
use crate::update::{is_dev_build, spawn_app_update_check};
use crate::widget::{spawn_widget_reconciler, DbPath};
use crate::windows::{spawn_live_window, BaseUrl};

/// Backstop only: `cli::watch` drives freshness off transcript writes.
/// A pass over a large history costs tens of seconds, so a short tick
/// left the process scanning around the clock.
const SCAN_INTERVAL: Duration = Duration::from_secs(120);

/// Ceiling on how long the window waits for the first scan. Past it the
/// UI opens and the scan lands via SSE (see `cli::scan_once`).
const STARTUP_SCAN_BUDGET: Duration = Duration::from_secs(3);

/// Cadence for the read-only multi-machine sync fan-out — see
/// `docs/todo/11-multi-machine-sync.md`. Strictly machine-to-machine
/// (user-owned); the manual "Sync now" button covers immediate refresh.
const REMOTE_SYNC_INTERVAL: Duration = Duration::from_secs(300);

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "token_dashboard=info,tower_http=warn".into()),
        )
        .init();

    // Embedded server config — single process, no env passthrough.
    let db_path = std::env::var_os("TOKEN_DASHBOARD_DB")
        .map(PathBuf::from)
        .unwrap_or_else(default_db_path);
    let projects_dir = std::env::var_os("CLAUDE_PROJECTS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(projects_dir_default);

    if let Err(e) = token_dashboard_core::init_db(&db_path) {
        eprintln!("init_db: {e}");
        std::process::exit(1);
    }

    // Build the Tauri context up front so `frontend_static_dir` can use
    // the resource_dir resolver (handles macOS/Linux bundle layouts).
    let context = tauri::generate_context!();

    // Point the embedded server at the on-disk frontend bundle so the
    // webview can fetch /web/styles.css, /web/dist/app.js, etc. Bundled
    // builds ship the frontend as Tauri resources; cargo-run finds it
    // at the repo root.
    if let Some(static_dir) = frontend_static_dir(&context) {
        // Safety: this ran before any thread reads env vars.
        unsafe {
            std::env::set_var("TOKEN_DASHBOARD_STATIC", &static_dir);
        }
    }

    let port = match pick_free_port().await {
        Ok(p) => p,
        Err(e) => {
            eprintln!("pick port: {e}");
            std::process::exit(1);
        }
    };
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().expect("addr");

    // Glass mode preference is read once at startup. Reads must happen
    // before db_path moves into AppState. Runtime toggles via
    // /api/preferences POST; the tray-update loop re-applies on change.
    let glass_enabled =
        token_dashboard_core::preferences::get_glass_enabled(&db_path).unwrap_or(false);
    let db_path_for_state = db_path.clone();

    let state = AppState::new(db_path, Pricing::embedded(), projects_dir);
    // Ingest before the webview exists, so the first load can't paint a
    // stale (often $0) dashboard while the scan is still pending.
    token_dashboard_cli::scan_once(state.clone(), STARTUP_SCAN_BUDGET).await;
    // Transcript writes drive the scan directly; SCAN_INTERVAL is the
    // fallback for filesystems where notify can't deliver events.
    if let Err(e) =
        token_dashboard_cli::spawn_scan_watcher(state.clone(), token_dashboard_cli::WATCH_DEBOUNCE)
    {
        eprintln!("transcript watcher unavailable, polling only: {e}");
    }
    spawn_scan_loop(state.clone(), SCAN_INTERVAL);
    spawn_startup_oauth_sync(state.clone());
    spawn_remote_sync_loop(state.clone(), REMOTE_SYNC_INTERVAL);
    spawn_share_if_enabled(state.clone());
    let router = build_router(state);

    let server = tokio::spawn(async move {
        match tokio::net::TcpListener::bind(addr).await {
            Ok(listener) => {
                if let Err(e) = axum::serve(listener, router).await {
                    eprintln!("server: {e}");
                }
            }
            Err(e) => eprintln!("bind: {e}"),
        }
    });

    if let Err(e) = wait_for_ready(port).await {
        eprintln!("ready: {e}");
        server.abort();
        std::process::exit(1);
    }

    let base_url = format!("http://127.0.0.1:{port}");
    let load_url = format!("{base_url}/");

    tauri::Builder::default()
        // Single-instance must be the FIRST plugin. If another instance is
        // already running, this handler fires in the original process and
        // the new process exits — preventing the "open the app twice, get
        // two widgets and a stray error window" failure mode.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.show();
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_notification::init())
        // Live command post (ported from Praetorium): `claude` is spawned via
        // tokio::process (process.rs), not the shell plugin, so it can pin
        // stdin to null. Only the dialog plugin is needed — it backs the vault
        // / working-directory pickers in the Explorer and Console UI.
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(BaseUrl(base_url.clone()))
        .manage(DbPath(db_path_for_state))
        .manage(GlassState(std::sync::Mutex::new(glass_enabled)))
        .manage(live::process::RunRegistry::default())
        .manage(live::session_watch::WatcherHandle::default())
        .invoke_handler(tauri::generate_handler![
            browser::open_external,
            widget::open_widget,
            windows::open_setup_help,
            widget::close_widget,
            widget::is_widget_open,
            windows::show_main,
            windows::show_main_route,
            glass::set_glass,
            windows::open_live_window,
            windows::close_live_window,
            windows::is_live_window_open,
            live::process::run_claude,
            live::process::stop_claude,
            live::vault::read_vault_file,
            live::vault::vault_index,
            live::vault::vault_links,
            live::sessions::list_sessions,
            live::sessions::read_session,
            live::sessions::list_all_sessions,
            live::session_watch::list_live_sessions,
            live::session_watch::watch_sessions,
            live::session_watch::app_cwd
        ])
        .setup({
            let load_url = load_url.clone();
            let base_url = base_url.clone();
            move |app: &mut tauri::App| {
                let parsed = WebviewUrl::External(load_url.parse().expect("url"));
                let bg = if glass_enabled {
                    tauri::utils::config::Color(0, 0, 0, 0)
                } else {
                    tauri::utils::config::Color(0x0a, 0x0a, 0x0a, 0xff)
                };
                let main_builder = WebviewWindowBuilder::new(app, "main", parsed)
                    .title("Token Dashboard")
                    .inner_size(1280.0, 800.0)
                    .min_inner_size(380.0, 200.0)
                    .background_color(bg)
                    .decorations(false)
                    // Windows: undecorated + shadow makes tao keep the DWM frame
                    // insets, so the OS itself owns the resize border (native
                    // 8px grab zone + corners + drop shadow) instead of the
                    // 4px-wide fallback Tauri hit-tests inside the webview.
                    .shadow(true)
                    .visible(true);
                // See widget builder note: transparent must be set at
                // creation time on Windows for acrylic to take effect.
                #[cfg(target_os = "windows")]
                let main_builder = main_builder.transparent(true);
                let win = main_builder.build()?;
                if glass_enabled {
                    apply_glass(&win, true);
                }
                let _ = win.set_focus();
                // Pre-create the Live pop-out window (hidden) now, while we're
                // still in setup() — WebView2 only navigates windows built before
                // the event loop starts, so a window spawned later from a command
                // would stay blank. open_live_window just reveals this one.
                let _ = spawn_live_window(app.handle(), &base_url);
                build_tray(app.handle(), &base_url)?;
                spawn_tray_updater(app.handle().clone(), base_url.clone());
                spawn_budget_alert_listener(app.handle().clone(), base_url.clone());
                // Restore the widget if it was open at last shutdown.
                // Driven entirely by the reconciler (which reads the
                // `widget_open` pref and respawns within its first tick)
                // so startup and runtime go through one path — racing
                // the reconciler with a direct spawn here used to open
                // two widget windows on launch.
                spawn_widget_reconciler(app.handle().clone(), base_url.clone());
                // Silent update check at startup; prompts only if a newer
                // release exists. Dev runs skip it entirely — a local build is
                // never the version the updater is talking about. The tray's
                // "Check for Updates" still works on demand.
                if is_dev_build() {
                    eprintln!("dev build (running from target/) — skipping startup update check");
                } else {
                    spawn_app_update_check(app.handle().clone(), false);
                }
                Ok(())
            }
        })
        .on_window_event(|window, event| {
            // Closing the main dashboard window quits the whole app.
            // The embedded server, scan loop, tray updater, and SSE
            // listener tasks would otherwise keep the process alive with
            // no window — a headless zombie in Task Manager that the tray
            // icon's presence suppresses Tauri's own auto-exit from
            // reaping. Exit explicitly so the process (and its job-bound
            // msedgewebview2 children) terminates with the window.
            // Secondary windows (widget, setup-help) close normally.
            if let tauri::WindowEvent::CloseRequested { .. } = event {
                if window.label() == "main" {
                    window.app_handle().exit(0);
                }
            }
        })
        .run(context)
        .expect("tauri run");
}
