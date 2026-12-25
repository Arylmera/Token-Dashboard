//! The main, Live and setup-help windows, and the commands that drive them.

use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::glass::{apply_glass, GlassState};

/// Show the main window, recreating it if it was destroyed.
/// Closing the main window quits the app, so while the process is alive
/// the window normally exists and the fast path just calls
/// show/unminimize/focus. The rebuild path is a fallback for any code
/// (or platform quirk) that tears the window down without exiting.
pub(crate) fn show_or_spawn_main(app: &AppHandle, base_url: &str) {
    if let Some(w) = app.get_webview_window("main") {
        // Reset geometry so the dashboard doesn't reappear stranded
        // behind/under the widget at its last position.
        let _ = w.set_size(tauri::LogicalSize::new(1280.0, 800.0));
        let _ = w.center();
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
        return;
    }
    let glass_on = app
        .try_state::<GlassState>()
        .and_then(|s| s.0.lock().ok().map(|g| *g))
        .unwrap_or(false);
    let load_url = format!("{base_url}/");
    let Ok(parsed) = load_url.parse() else {
        eprintln!("show_or_spawn_main: bad url {load_url}");
        return;
    };
    let bg = if glass_on {
        tauri::utils::config::Color(0, 0, 0, 0)
    } else {
        tauri::utils::config::Color(0x0a, 0x0a, 0x0a, 0xff)
    };
    let builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(parsed))
        .title("Token Dashboard")
        .inner_size(1280.0, 800.0)
        .min_inner_size(380.0, 200.0)
        .background_color(bg)
        .decorations(false)
        .shadow(true)
        .visible(true);
    #[cfg(target_os = "windows")]
    let builder = builder.transparent(true);
    match builder.build() {
        Ok(win) => {
            if glass_on {
                apply_glass(&win, true);
            }
            let _ = win.set_focus();
        }
        Err(e) => eprintln!("show_or_spawn_main: build failed: {e}"),
    }
}

/// Standalone help window for the remote-machine sync setup walkthrough.
/// Renders the `#setup-help` route from the same bundle — entry.jsx
/// reads the fragment and mounts SetupHelp instead of the full shell.
fn spawn_setup_help(app: &AppHandle, base_url: &str) -> tauri::Result<()> {
    if let Some(existing) = app.get_webview_window("setup-help") {
        let _ = existing.show();
        let _ = existing.unminimize();
        let _ = existing.set_focus();
        return Ok(());
    }
    let url = format!("{base_url}/?w=setup-help");
    let parsed: tauri::Url = url.parse().expect("setup-help url parse");
    // Always opaque — the help text doesn't need acrylic and a transparent
    // surface let the dashboard underneath bleed through.
    let opaque_bg = tauri::utils::config::Color(0x0a, 0x0a, 0x0a, 0xff);
    let builder = WebviewWindowBuilder::new(app, "setup-help", WebviewUrl::External(parsed))
        .title("Remote machine setup")
        .inner_size(760.0, 720.0)
        .min_inner_size(420.0, 320.0)
        .decorations(false)
        .resizable(true)
        .shadow(true)
        .center()
        .background_color(opaque_bg)
        .visible(true);
    let win = builder.build().map_err(|e| {
        eprintln!("spawn_setup_help: build failed: {e}");
        e
    })?;
    let _ = win.show();
    let _ = win.unminimize();
    let _ = win.set_focus();
    Ok(())
}

#[tauri::command]
pub(crate) fn open_setup_help(
    app: AppHandle,
    base_url: tauri::State<'_, BaseUrl>,
) -> Result<(), String> {
    spawn_setup_help(&app, &base_url.0).map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn show_main(app: AppHandle, base_url: tauri::State<'_, BaseUrl>) -> Result<(), String> {
    show_or_spawn_main(&app, &base_url.0);
    Ok(())
}

/// Show the main window and navigate to a hash route (e.g. `overview`,
/// `prompts`, `sessions`). The webview-side hash router listens for
/// `hashchange`, so updating `location.hash` from `eval` flips the active
/// tab. Route is allowlisted to a fixed set so untrusted strings from the
/// widget can't smuggle arbitrary JS into the eval payload.
#[tauri::command]
pub(crate) fn show_main_route(app: AppHandle, route: String) -> Result<(), String> {
    const ALLOWED: &[&str] = &[
        "overview",
        "prompts",
        "sessions",
        "token-sink",
        "tips",
        "api",
        "settings",
        "live",
    ];
    if !ALLOWED.contains(&route.as_str()) {
        return Err(format!("route not allowed: {route}"));
    }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
        // Safe to interpolate: `route` matched against ALLOWED.
        let js = format!("window.location.hash = '/{route}';");
        let _ = w.eval(&js);
    }
    Ok(())
}

/// Pop the Live command post out into its own window. Renders the same bundle
/// at the `#live-window` fragment (entry.jsx mounts just the Live view, no
/// nav rail). Same process as `main`, so the embedded server and every
/// `live::*` Tauri command are reachable from it with no extra wiring — only
/// the watcher's IPC `Channel` needs the event-bus shim on the JS side so
/// events reach whichever host currently owns the view.
pub(crate) fn spawn_live_window(app: &AppHandle, base_url: &str) -> tauri::Result<()> {
    // Pre-create the window HIDDEN if it doesn't exist yet. WebView2 only
    // navigates windows created during setup() (before the event loop starts);
    // a window spawned later from a command stays stuck at about:blank. So this
    // is called once at startup to build the (hidden) window, and
    // open_live_window simply reveals it. entry.jsx reads the `?w=live-window`
    // query param to mount the Live view.
    if app.get_webview_window("live").is_some() {
        return Ok(());
    }
    let url = format!("{base_url}/?w=live-window");
    let parsed: tauri::Url = url.parse().expect("live url parse");
    let glass_on = app
        .try_state::<GlassState>()
        .and_then(|s| s.0.lock().ok().map(|g| *g))
        .unwrap_or(false);
    let bg = if glass_on {
        tauri::utils::config::Color(0, 0, 0, 0)
    } else {
        tauri::utils::config::Color(0x0a, 0x0a, 0x0a, 0xff)
    };
    let builder = WebviewWindowBuilder::new(app, "live", WebviewUrl::External(parsed))
        .title("Live — Token Dashboard")
        .inner_size(1100.0, 760.0)
        .min_inner_size(420.0, 320.0)
        .decorations(false)
        .resizable(true)
        .shadow(true)
        .center()
        .background_color(bg)
        .visible(false);
    // Always transparent on Windows so glass/acrylic can be toggled at runtime —
    // window_vibrancy requires transparent set at creation time and it can't be
    // added later. When glass is off the opaque appearance comes from
    // background_color above; the pre-create-at-startup path means this no longer
    // risks the blank-window navigation bug.
    #[cfg(target_os = "windows")]
    let builder = builder.transparent(true);
    let win = builder.build().map_err(|e| {
        eprintln!("spawn_live_window: build failed: {e}");
        e
    })?;
    if glass_on {
        apply_glass(&win, true);
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn open_live_window(
    app: AppHandle,
    base_url: tauri::State<'_, BaseUrl>,
) -> Result<(), String> {
    // The Live window is pre-created (hidden) at startup; ensure it exists, then
    // reveal it. Showing an existing window works from a command, whereas
    // building+navigating one here leaves it stuck at about:blank.
    spawn_live_window(&app, &base_url.0).map_err(|e| e.to_string())?;
    if let Some(win) = app.get_webview_window("live") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
        if let Some(main) = app.get_webview_window("main") {
            let _ = main.emit("live-window-opened", ());
        }
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn close_live_window(app: AppHandle) -> Result<(), String> {
    // Hide (not close) so the navigated window survives for the next pop-out —
    // a freshly rebuilt one would not navigate.
    if let Some(win) = app.get_webview_window("live") {
        win.hide().map_err(|e| e.to_string())?;
        if let Some(main) = app.get_webview_window("main") {
            let _ = main.emit("live-window-closed", ());
        }
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn is_live_window_open(app: AppHandle) -> bool {
    app.get_webview_window("live")
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(false)
}

pub(crate) struct BaseUrl(pub(crate) String);
