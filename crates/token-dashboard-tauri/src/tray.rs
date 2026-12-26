//! Tray icon, menu and tooltip.

use std::time::Duration;

#[cfg(target_os = "macos")]
use tauri::Manager; // get_webview_window, for the dock badge
use tauri::{
    menu::{Menu, MenuEvent, MenuItem},
    tray::{TrayIconBuilder, TrayIconEvent},
    AppHandle,
};

use token_dashboard_core::queries::local_midnight;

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
/// which value to show (tokens, cost, burn, 5h, weekly) and so which
/// endpoint to read, see `metric_path`.
pub(crate) fn spawn_tray_updater(app: AppHandle, base_url: String) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        loop {
            interval.tick().await;
            let prefs_url = format!("{base_url}/api/preferences");
            let base_url = base_url.clone();
            let snapshot =
                tokio::task::spawn_blocking(move || -> Option<(String, serde_json::Value)> {
                    let prefs: serde_json::Value = ureq::get(&prefs_url)
                        .timeout(Duration::from_secs(2))
                        .call()
                        .ok()?
                        .into_json()
                        .ok()?;
                    let metric = prefs["badge_metric"]
                        .as_str()
                        .unwrap_or("tokens")
                        .to_string();
                    let mut data: serde_json::Value =
                        ureq::get(&format!("{base_url}{}", metric_path(&metric)))
                            .timeout(Duration::from_secs(2))
                            .call()
                            .ok()?
                            .into_json()
                            .ok()?;
                    if let Some(o) = data.as_object_mut() {
                        let mode = prefs["badge_window_mode"].clone();
                        o.insert("badge_window_mode".into(), mode);
                    }
                    Some((metric, data))
                })
                .await
                .ok()
                .flatten();
            let Some((metric, data)) = snapshot else {
                continue;
            };
            let display = format_metric(&metric, &data);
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
    let trimmed = dock_label(label);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_badge_label(Some(trimmed));
    }
}

/// The dock can only render a handful of glyphs before they get clipped.
#[cfg(any(target_os = "macos", test))]
fn dock_label(label: &str) -> String {
    if label.starts_with("100%") {
        // "100% left" does not fit; the share alone does.
        return "100%".into();
    }
    label.chars().take(8).collect()
}

#[cfg(not(target_os = "macos"))]
fn apply_dock_badge(_app: &AppHandle, _label: &str) {
    // Other platforms surface the same info via the tray tooltip.
}

/// The endpoint that answers for a badge metric.
fn metric_path(metric: &str) -> String {
    match metric {
        "burn" => "/api/hourly?hours=1".into(),
        "5h" | "weekly" => "/api/limits".into(),
        // Tokens and cost are those of today.
        _ => {
            let since = local_midnight().expect("in-memory SQLite answers");
            format!("/api/overview?since={since}")
        }
    }
}

/// Format the chosen badge_metric for display in the tray tooltip, from the
/// answer of `metric_path` (plus `badge_window_mode` for the limit windows).
fn format_metric(metric: &str, data: &serde_json::Value) -> String {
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
            let usd = data.get("cost_usd").and_then(|v| v.as_f64()).unwrap_or(0.0);
            format!("${usd:.2}")
        }
        "burn" => {
            // The widget's burn tile reads the same slot.
            let usd = data[0]["cost_usd"].as_f64().unwrap_or(0.0);
            format!("${usd:.2}/h")
        }
        "5h" | "weekly" => {
            let (win, name) = if metric == "5h" {
                (&data["five_hour"], "5h window")
            } else {
                (&data["weekly"], "weekly window")
            };
            // Anthropic's values need a sync, local estimates need a cap.
            let known = if win["source"] == "server" {
                &win["anchor"]
            } else {
                &win["cap"]
            };
            let (key, word) = if data["badge_window_mode"] == "used" {
                ("pct_used", "used")
            } else {
                ("pct_remaining", "left")
            };
            match win[key].as_f64() {
                Some(pct) if !known.is_null() => {
                    format!("{:.0}% {word} ({name})", pct * 100.0)
                }
                _ => format!("no data ({name})"),
            }
        }
        // "tokens" is the default; any unknown metric falls into the same
        // branch (matches python tray.js behaviour).
        _ => {
            let inp = data
                .get("input_tokens")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let out = data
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
    use super::{dock_label, format_metric, metric_path};
    use serde_json::json;

    #[test]
    fn tooltip_shows_cost_or_grouped_tokens() {
        let o = json!({ "cost_usd": 12.345, "input_tokens": 1_234_000, "output_tokens": 567 });
        assert_eq!(format_metric("cost", &o), "$12.35");
        assert_eq!(format_metric("tokens", &o), "1,234,567 tokens");
        assert_eq!(format_metric("unknown", &o), "1,234,567 tokens");
        assert_eq!(format_metric("cost", &json!({})), "$0.00");
        assert_eq!(format_metric("tokens", &json!({})), "0 tokens");
        assert_eq!(
            format_metric("tokens", &json!({ "input_tokens": -1234 })),
            "-1,234 tokens"
        );
    }

    #[test]
    fn tokens_and_cost_start_at_local_midnight() {
        for metric in ["tokens", "cost", "unknown"] {
            let path = metric_path(metric);
            let since = path.strip_prefix("/api/overview?since=").expect(&path);
            assert_eq!(since.len(), "2026-01-01T00:00:00.000Z".len());
        }
    }

    #[test]
    fn tooltip_shows_the_burn_rate_of_the_last_hour() {
        assert_eq!(metric_path("burn"), "/api/hourly?hours=1");
        let hour = json!([{ "hour_ago": 0, "cost_usd": 3.456 }]);
        assert_eq!(format_metric("burn", &hour), "$3.46/h");
        assert_eq!(format_metric("burn", &json!([])), "$0.00/h");
    }

    #[test]
    fn tooltip_shows_a_limit_window_as_left_or_used() {
        assert_eq!(metric_path("5h"), "/api/limits");
        assert_eq!(metric_path("weekly"), "/api/limits");
        let mut d = json!({
            "badge_window_mode": "remaining",
            "five_hour": { "source": "jsonl", "cap": 100, "anchor": null,
                           "pct_used": 0.0, "pct_remaining": 1.0 },
            "weekly": { "source": "server", "cap": null, "anchor": "2026-01-01T00:00:00Z",
                        "pct_used": 0.584, "pct_remaining": 0.416 },
        });
        assert_eq!(format_metric("5h", &d), "100% left (5h window)");
        assert_eq!(dock_label("100% left (5h window)"), "100%");
        assert_eq!(dock_label("100% used (5h window)"), "100%");
        assert_eq!(dock_label("42% left (weekly window)"), "42% left");
        assert_eq!(format_metric("weekly", &d), "42% left (weekly window)");
        d["badge_window_mode"] = json!("used");
        assert_eq!(format_metric("weekly", &d), "58% used (weekly window)");
        // Never synced, or a plan without a cap: say so, not 0 % or 100 %.
        d["weekly"]["anchor"] = json!(null);
        d["five_hour"]["cap"] = json!(null);
        assert_eq!(format_metric("weekly", &d), "no data (weekly window)");
        assert_eq!(format_metric("5h", &d), "no data (5h window)");
        assert_eq!(format_metric("5h", &json!({})), "no data (5h window)");
    }
}
