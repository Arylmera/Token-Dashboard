//! Native window translucency and its shared on/off state.

use tauri::{AppHandle, Manager};

/// Apply native window translucency. macOS uses NSVisualEffectMaterial
/// vibrancy; Windows 11 uses Acrylic. Linux is a no-op (CSS-only
/// fallback) — webkit2gtk doesn't surface a stable native effect.
pub(crate) fn apply_glass(win: &tauri::WebviewWindow, on: bool) {
    #[cfg(target_os = "macos")]
    {
        use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial};
        if on {
            let _ = apply_vibrancy(
                win,
                NSVisualEffectMaterial::UnderWindowBackground,
                None,
                None,
            );
        } else {
            let _ = window_vibrancy::clear_vibrancy(win);
        }
    }
    #[cfg(target_os = "windows")]
    {
        use window_vibrancy::{apply_acrylic, apply_mica, clear_acrylic, clear_mica};
        if on {
            // Prefer Mica on Win11: cleaner wallpaper blur, no acrylic
            // desat/noise layer that ends up looking flat gray when the
            // panel-opacity slider is near 0. Fall back to Acrylic on
            // older builds (Win10, Win11 pre-22H2) where Mica is absent.
            if apply_mica(win, None).is_err() {
                if let Err(e) = apply_acrylic(win, Some((0, 0, 0, 0))) {
                    eprintln!("apply_mica + apply_acrylic both failed: {e}");
                }
            }
        } else {
            let _ = clear_mica(win);
            let _ = clear_acrylic(win);
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = (win, on);
    }
}

/// Whether glass mode is on right now.
pub(crate) fn is_glass_on(app: &AppHandle) -> bool {
    app.try_state::<GlassState>()
        .and_then(|s| s.0.lock().ok().map(|g| *g))
        .unwrap_or(false)
}

/// Colour painted behind the webview: clear when the native effect must show
/// through, else the dark theme background.
pub(crate) fn window_background(glass_on: bool) -> tauri::utils::config::Color {
    if glass_on {
        tauri::utils::config::Color(0, 0, 0, 0)
    } else {
        tauri::utils::config::Color(0x0a, 0x0a, 0x0a, 0xff)
    }
}

#[tauri::command]
pub(crate) fn set_glass(app: AppHandle, on: bool) -> Result<(), String> {
    let bg = window_background(on);
    for label in ["main", "widget", "live"] {
        if let Some(win) = app.get_webview_window(label) {
            let _ = win.set_background_color(Some(bg));
            apply_glass(&win, on);
        }
    }
    if let Some(state) = app.try_state::<GlassState>() {
        if let Ok(mut g) = state.0.lock() {
            *g = on;
        }
    }
    Ok(())
}

/// Live mirror of the `glass_enabled` preference. Updated by `set_glass`
/// so newly-spawned windows (widget) inherit the current state without
/// re-reading sqlite. The DB remains the source of truth across launches.
pub(crate) struct GlassState(pub(crate) std::sync::Mutex<bool>);
