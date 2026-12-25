//! Tray icon, menu and tooltip.

use std::time::Duration;

#[cfg(target_os = "macos")]
use tauri::Manager; // get_webview_window, for the dock badge
use tauri::{
    menu::{Menu, MenuEvent, MenuItem},
    tray::{TrayIconBuilder, TrayIconEvent},
    AppHandle,
};

use crate::browser::open_browser;
use crate::update::spawn_app_update_check;
use crate::widget::spawn_widget;
use crate::windows::show_or_spawn_main;

pub(crate) fn build_tray(app: &AppHandle, base_url: &str) -> tauri::Result<()> {
    let show_item = MenuItem::with_id(app, "show", "Show Dashboard", true, None::<&str>)?;
    let widget_item = MenuItem::with_id(app, "widget", "Show Widget", true, None::<&str>)?;
    let scan_item = MenuItem::with_id(app, "scan", "Scan now", true, None::<&str>)?;
    let browser_item = MenuItem::with_id(app, "browser", "Open in Browser", true, None::<&str>)?;
    let update_item = MenuItem::with_id(app, "update", "Check for Updates", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &show_item,
            &widget_item,
            &scan_item,
            &browser_item,
            &update_item,
            &quit_item,
        ],
    )?;

    let url = base_url.to_string();
    let _tray = TrayIconBuilder::with_id("main")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .tooltip("Token Dashboard")
        .icon(app.default_window_icon().cloned().unwrap_or_else(|| {
            // The default_window_icon comes from `tauri.conf.json`'s
            // `bundle.icon`. If absent, fall back to an empty 1×1 image
            // so the tray still appears (admin can replace via assets).
            tauri::image::Image::new_owned(vec![0; 4], 1, 1)
        }))
        .on_menu_event({
            let url = url.clone();
            move |app: &AppHandle, event: MenuEvent| match event.id.as_ref() {
                "show" => show_or_spawn_main(app, &url),
                "widget" => {
                    let _ = spawn_widget(app, &url);
                }
                "scan" => {
                    let scan_url = format!("{url}/api/scan");
                    tokio::spawn(async move {
                        let _ = tokio::task::spawn_blocking(move || {
                            ureq::get(&scan_url)
                                .timeout(Duration::from_secs(30))
                                .call()
                                .ok()
                        })
                        .await;
                    });
                }
                "browser" => open_browser(&url),
                "update" => spawn_app_update_check(app.clone(), true),
                "quit" => app.exit(0),
                _ => {}
            }
        })
        .on_tray_icon_event({
            let url = url.clone();
            move |tray, event| {
                if matches!(
                    event,
                    TrayIconEvent::Click {
                        button: tauri::tray::MouseButton::Left,
                        button_state: tauri::tray::MouseButtonState::Up,
                        ..
                    }
                ) {
                    show_or_spawn_main(tray.app_handle(), &url);
                }
            }
        })
        .build(app)?;
    Ok(())
}

/// Spawn a tokio task that refreshes the tray tooltip every 60s with the
/// currently-selected badge metric. The `badge_metric` preference picks
/// which value to show (tokens, cost, burn, 5h, weekly); /api/overview
/// provides the raw numbers. All-time /api/overview is two full scans of
/// `messages` (~3s on a large history), so a 5s tick kept most of a core
/// busy around the clock for a tooltip nobody is hovering.
pub(crate) fn spawn_tray_updater(app: AppHandle, base_url: String) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        loop {
            interval.tick().await;
            let prefs_url = format!("{base_url}/api/preferences");
            let overview_url = format!("{base_url}/api/overview");
            let snapshot =
                tokio::task::spawn_blocking(move || -> Option<(String, serde_json::Value)> {
                    let prefs: serde_json::Value = ureq::get(&prefs_url)
                        .timeout(Duration::from_secs(2))
                        .call()
                        .ok()?
                        .into_json()
                        .ok()?;
                    let overview: serde_json::Value = ureq::get(&overview_url)
                        .timeout(Duration::from_secs(2))
                        .call()
                        .ok()?
                        .into_json()
                        .ok()?;
                    let metric = prefs
                        .get("badge_metric")
                        .and_then(|v| v.as_str())
                        .unwrap_or("tokens")
                        .to_string();
                    Some((metric, overview))
                })
                .await
                .ok()
                .flatten();
            let Some((metric, overview)) = snapshot else {
                continue;
            };
            let display = format_metric(&metric, &overview);
            if let Some(tray) = app.tray_by_id("main") {
                let _ = tray.set_tooltip(Some(format!("Token Dashboard\n{display}")));
            }
            // macOS: also push the metric onto the dock badge. Tauri's
            // set_badge_label is a no-op on Windows/Linux, so we always
            // call it but the text only appears on macOS.
            apply_dock_badge(&app, &display);
        }
    });
}

#[cfg(target_os = "macos")]
fn apply_dock_badge(app: &AppHandle, label: &str) {
    let _ = app.set_dock_visibility(true);
    // Trim very long labels — the dock can only render a handful of
    // glyphs before they get clipped.
    let trimmed: String = label.chars().take(8).collect();
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_badge_label(Some(trimmed));
    }
}

#[cfg(not(target_os = "macos"))]
fn apply_dock_badge(_app: &AppHandle, _label: &str) {
    // Other platforms surface the same info via the tray tooltip.
}

/// Format the chosen badge_metric for display in the tray tooltip.
/// Mirrors the python tray's display logic.
fn format_metric(metric: &str, overview: &serde_json::Value) -> String {
    fn fmt_int(n: i64) -> String {
        // Thousands grouping with `,` — matches python f"{n:,}".
        let s = n.to_string();
        let bytes = s.as_bytes();
        let neg = bytes.first() == Some(&b'-');
        let digits = if neg { &s[1..] } else { &s };
        let mut out = String::new();
        for (count, c) in digits.chars().rev().enumerate() {
            if count > 0 && count % 3 == 0 {
                out.push(',');
            }
            out.push(c);
        }
        let formatted: String = out.chars().rev().collect();
        if neg {
            format!("-{formatted}")
        } else {
            formatted
        }
    }

    match metric {
        "cost" => {
            let usd = overview
                .get("cost_usd")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            format!("${usd:.2}")
        }
        // "tokens" is the default; any unknown metric falls into the same
        // branch (matches python tray.js behaviour).
        _ => {
            let inp = overview
                .get("input_tokens")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let out = overview
                .get("output_tokens")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let total = inp + out;
            format!("{} tokens", fmt_int(total))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::format_metric;
    use serde_json::json;

    #[test]
    fn tooltip_shows_cost_or_grouped_tokens() {
        let o = json!({ "cost_usd": 12.345, "input_tokens": 1_234_000, "output_tokens": 567 });
        assert_eq!(format_metric("cost", &o), "$12.35");
        assert_eq!(format_metric("tokens", &o), "1,234,567 tokens");
        // Every metric without a branch of its own falls back to tokens.
        assert_eq!(format_metric("weekly", &o), "1,234,567 tokens");
        assert_eq!(format_metric("cost", &json!({})), "$0.00");
        assert_eq!(format_metric("tokens", &json!({})), "0 tokens");
        assert_eq!(
            format_metric("tokens", &json!({ "input_tokens": -1234 })),
            "-1,234 tokens"
        );
    }
}
