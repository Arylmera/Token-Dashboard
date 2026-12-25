//! The always-on-top widget window.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::glass::{apply_glass, GlassState};
use crate::windows::BaseUrl;

// Serializes widget-window creation. `get_webview_window("widget")`
// only flips to Some after `build()` finishes on the main thread, so
// concurrent callers (reconciler tick + tray click + restore) used to
// race past the existence guard and build two windows. The flag is
// flipped on before build and back off after, regardless of result.
static WIDGET_SPAWNING: AtomicBool = AtomicBool::new(false);

/// Reconcile the widget window with the `widget_open` preference.
/// The frontend toggles open/close by writing the flag through
/// /api/preferences, so the tauri shell doesn't depend on the
/// webview-side IPC bridge (which is brittle for remote-URL webviews
/// when permissions or capability scopes get out of sync).
pub(crate) fn spawn_widget_reconciler(app: AppHandle, base_url: String) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        loop {
            interval.tick().await;
            let db_path = match app.try_state::<DbPath>() {
                Some(s) => s.0.clone(),
                None => continue,
            };
            let want_open = tokio::task::spawn_blocking(move || {
                token_dashboard_core::preferences::get_widget_open(db_path.as_path())
                    .unwrap_or(false)
            })
            .await
            .unwrap_or(false);
            let is_open = app.get_webview_window("widget").is_some();
            if want_open && !is_open {
                if let Err(e) = spawn_widget(&app, &base_url) {
                    eprintln!("reconcile spawn_widget: {e}");
                }
            } else if !want_open && is_open {
                if let Some(win) = app.get_webview_window("widget") {
                    let _ = win.close();
                }
            }
        }
    });
}

/// Persist whether the widget window is currently open. Best-effort:
/// errors are logged but not propagated — failing to write the flag
/// just means the widget won't auto-restore next launch.
fn persist_widget_open(app: &AppHandle, open: bool) {
    if let Some(state) = app.try_state::<DbPath>() {
        if let Err(e) = token_dashboard_core::preferences::set_widget_open(state.0.as_path(), open)
        {
            eprintln!("persist widget_open={open}: {e}");
        }
    }
}

/// Compact always-on-top widget window. Reuses the same web bundle as
/// the main shell — `entry.jsx` sees the `#widget` URL fragment and
/// mounts the Widget component instead of the full dashboard.
pub(crate) fn spawn_widget(app: &AppHandle, base_url: &str) -> tauri::Result<()> {
    if let Some(existing) = app.get_webview_window("widget") {
        let _ = existing.show();
        let _ = existing.unminimize();
        let _ = existing.set_focus();
        persist_widget_open(app, true);
        return Ok(());
    }
    // If another caller is mid-build, don't start a second one — the
    // window registry won't show the in-flight window yet, so the
    // existence guard above can't catch this case.
    if WIDGET_SPAWNING.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    let result = spawn_widget_inner(app, base_url);
    WIDGET_SPAWNING.store(false, Ordering::SeqCst);
    result
}

fn spawn_widget_inner(app: &AppHandle, base_url: &str) -> tauri::Result<()> {
    // Reuse the main `/` route (served by ServeDir's index) and pick the
    // widget mount via a hash fragment that `entry.jsx` reads. Avoids the
    // `/web/widget.html` path, which on some setups intermittently 404s
    // and surfaces a Chromium error page as a second window.
    // Query param (not a `#hash`) so the spawned window actually navigates —
    // see spawn_live_window for the WebView2 fragment-navigation gotcha.
    let url = format!("{base_url}/?w=widget");
    let parsed: tauri::Url = url.parse().expect("widget url parse");
    let glass_on = app
        .try_state::<GlassState>()
        .and_then(|s| s.0.lock().ok().map(|g| *g))
        .unwrap_or(false);
    // Bg color must match the glass state at build time — set_background_color
    // doesn't always repaint a hidden initial frame on Windows.
    let bg = if glass_on {
        tauri::utils::config::Color(0, 0, 0, 0)
    } else {
        tauri::utils::config::Color(0x0a, 0x0a, 0x0a, 0xff)
    };
    let builder = WebviewWindowBuilder::new(app, "widget", WebviewUrl::External(parsed))
        .title("Token Dashboard")
        .inner_size(280.0, 180.0)
        .min_inner_size(220.0, 120.0)
        .max_inner_size(480.0, 900.0)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(true)
        .shadow(true)
        .background_color(bg)
        .visible(true);
    // window_vibrancy requires the window to be created with
    // transparent=true on Windows; the flag can't be toggled later.
    // Always set it so the acrylic effect has a surface to compose
    // against when glass is on; when off, background_color paints solid.
    #[cfg(target_os = "windows")]
    let builder = builder.transparent(true);
    let win = builder.build().map_err(|e| {
        eprintln!("spawn_widget: build failed: {e}");
        e
    })?;
    if glass_on {
        apply_glass(&win, true);
    }
    let _ = win.set_focus();
    persist_widget_open(app, true);
    // Listen for the widget being closed so the auto-restore flag flips
    // back to false. Destroyed fires after the OS-level window is gone,
    // which covers both the in-page close button and any future tray
    // toggle.
    let app_handle = app.clone();
    win.on_window_event(move |event| {
        if let tauri::WindowEvent::Destroyed = event {
            persist_widget_open(&app_handle, false);
        }
    });
    Ok(())
}

#[tauri::command]
pub(crate) fn open_widget(
    app: AppHandle,
    base_url: tauri::State<'_, BaseUrl>,
) -> Result<(), String> {
    spawn_widget(&app, &base_url.0).map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn close_widget(app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("widget") {
        win.close().map_err(|e| e.to_string())?;
    } else {
        // Window already gone — make sure the persisted flag agrees so
        // the next launch doesn't auto-restore a non-existent widget.
        persist_widget_open(&app, false);
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn is_widget_open(app: AppHandle) -> bool {
    app.get_webview_window("widget").is_some()
}

/// Path to the sqlite db. Stashed in tauri state so window lifecycle
/// callbacks (widget spawn/close) can write the `widget_open` pref
/// without reaching back into AppState (which is owned by the router).
pub(crate) struct DbPath(pub(crate) PathBuf);
