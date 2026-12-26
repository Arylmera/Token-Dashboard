//! Budget alerts as OS notifications.

use std::time::Duration;

use tauri::AppHandle;

/// Subscribe to the embedded server's SSE stream and fire an OS notification
/// for every `budget_alert` event. The CLI emits these from
/// `run_scan_and_broadcast` after `core::budget_alerts::check` flags newly
/// crossed thresholds, so this listener does no detection itself — it just
/// surfaces what the core already decided.
///
/// Reconnects with a short backoff if the stream drops (process restart,
/// laptop sleep, etc.). The server-side budget_alert state is persisted, so
/// a missed event isn't dropped silently — it'll re-fire on the next scan
/// only if `core::budget_alerts::check` records a new crossing.
pub(crate) fn spawn_budget_alert_listener(app: AppHandle, base_url: String) {
    tokio::task::spawn_blocking(move || loop {
        let url = format!("{base_url}/api/stream");
        let resp = match ureq::get(&url).call() {
            Ok(r) => r,
            Err(_) => {
                std::thread::sleep(Duration::from_secs(5));
                continue;
            }
        };
        let reader = std::io::BufReader::new(resp.into_reader());
        use std::io::BufRead;
        for line in reader.lines() {
            let Ok(line) = line else { break };
            let Some(payload) = line.strip_prefix("data: ") else {
                continue;
            };
            let Ok(v) = serde_json::from_str::<serde_json::Value>(payload) else {
                continue;
            };
            if v.get("type").and_then(|t| t.as_str()) != Some("budget_alert") {
                continue;
            }
            handle_budget_alert(&app, &v);
        }
        // Stream ended (server restart or transient drop). Brief pause then reconnect.
        std::thread::sleep(Duration::from_secs(2));
    });
}

fn handle_budget_alert(app: &AppHandle, v: &serde_json::Value) {
    use tauri_plugin_notification::NotificationExt;
    let crossed = v
        .get("newly_crossed")
        .and_then(|c| c.as_array())
        .cloned()
        .unwrap_or_default();
    let window = v
        .get("window")
        .and_then(|w| w.as_str())
        .unwrap_or("monthly");
    for t in crossed {
        let Some(pct) = t.as_u64() else { continue };
        let (title, body) = match window {
            "weekly" => {
                let used = v.get("percent").and_then(|x| x.as_f64()).unwrap_or(0.0);
                let body = match v.get("resets_at").and_then(|x| x.as_str()) {
                    Some(r) => format!("{used:.0}% of weekly limit used · resets {r}"),
                    None => format!("{used:.0}% of weekly limit used"),
                };
                (format!("Token Dashboard — {pct}% of weekly limit"), body)
            }
            "five_hour" => {
                let used = v.get("percent").and_then(|x| x.as_f64()).unwrap_or(0.0);
                let body = match v.get("resets_at").and_then(|x| x.as_str()) {
                    Some(r) => format!("{used:.0}% of 5h window used · resets {r}"),
                    None => format!("{used:.0}% of 5h window used"),
                };
                (format!("Token Dashboard — {pct}% of 5h window"), body)
            }
            _ => {
                let mtd = v
                    .get("mtd_cost_usd")
                    .and_then(|x| x.as_f64())
                    .unwrap_or(0.0);
                let budget = v.get("monthly_budget_usd").and_then(|x| x.as_f64());
                let body = match budget {
                    Some(b) => format!("${mtd:.2} of ${b:.2} this month"),
                    None => format!("${mtd:.2} spent this month"),
                };
                (format!("Token Dashboard — {pct}% of budget"), body)
            }
        };
        let _ = app.notification().builder().title(title).body(body).show();
    }
}
