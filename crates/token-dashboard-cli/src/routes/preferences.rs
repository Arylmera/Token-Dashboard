//! User preferences.

use axum::{extract::State, response::Json};
use serde::{Deserialize, Serialize};
use token_dashboard_core::preferences;

use crate::errors::{blocking, ApiError};
use crate::state::AppState;
use crate::util::deserialize_double_option;

#[derive(Serialize)]
pub(crate) struct PreferencesResponse {
    pub(crate) badge_metric: String,
    pub(crate) badge_window_mode: String,
    pub(crate) badge_dock_enabled: bool,
    pub(crate) badge_menubar_enabled: bool,
    pub(crate) limits_enabled: bool,
    pub(crate) power_level: i64,
    pub(crate) multi_provider_enabled: bool,
    pub(crate) theme: Option<String>,
    pub(crate) glass_enabled: bool,
    pub(crate) glass_opacity: i64,
    pub(crate) limits_five_hour_reset_at: Option<String>,
    pub(crate) limits_weekly_reset_at: Option<String>,
    pub(crate) limits_5h_cap_override: Option<i64>,
    pub(crate) limits_weekly_cap_override: Option<i64>,
    pub(crate) limits_source: String,
    pub(crate) widget_metrics: Vec<String>,
    pub(crate) widget_open: bool,
}

pub(crate) async fn preferences_get(
    State(s): State<AppState>,
) -> Result<Json<PreferencesResponse>, ApiError> {
    let path = s.db_path.clone();
    let resp = blocking(move || -> rusqlite::Result<PreferencesResponse> {
        let p = path.as_ref();
        Ok(PreferencesResponse {
            badge_metric: preferences::get_badge_metric(p)?,
            badge_window_mode: preferences::get_badge_window_mode(p)?,
            badge_dock_enabled: preferences::get_badge_dock_enabled(p)?,
            badge_menubar_enabled: preferences::get_badge_menubar_enabled(p)?,
            limits_enabled: preferences::get_limits_enabled(p)?,
            power_level: preferences::get_power_level(p)?,
            multi_provider_enabled: preferences::get_multi_provider_enabled(p)?,
            theme: preferences::get_theme(p)?,
            glass_enabled: preferences::get_glass_enabled(p)?,
            glass_opacity: preferences::get_glass_opacity(p)?,
            limits_five_hour_reset_at: preferences::get_limit_reset_at(
                p,
                "limits_five_hour_reset_at",
            )?,
            limits_weekly_reset_at: preferences::get_limit_reset_at(p, "limits_weekly_reset_at")?,
            limits_5h_cap_override: preferences::get_limit_cap_override(
                p,
                "limits_5h_cap_override",
            )?,
            limits_weekly_cap_override: preferences::get_limit_cap_override(
                p,
                "limits_weekly_cap_override",
            )?,
            limits_source: preferences::get_limits_source(p)?,
            widget_metrics: preferences::get_widget_metrics(p)?,
            widget_open: preferences::get_widget_open(p)?,
        })
    })
    .await?;
    Ok(resp)
}

#[derive(Deserialize, Default)]
pub(crate) struct PreferencesBody {
    #[serde(default)]
    pub(crate) badge_metric: Option<String>,
    #[serde(default)]
    pub(crate) badge_window_mode: Option<String>,
    #[serde(default)]
    pub(crate) glass_enabled: Option<bool>,
    #[serde(default)]
    pub(crate) glass_opacity: Option<i64>,
    #[serde(default)]
    pub(crate) badge_dock_enabled: Option<bool>,
    #[serde(default)]
    pub(crate) badge_menubar_enabled: Option<bool>,
    #[serde(default)]
    pub(crate) limits_enabled: Option<bool>,
    #[serde(default)]
    pub(crate) power_level: Option<i64>,
    #[serde(default)]
    pub(crate) multi_provider_enabled: Option<bool>,
    #[serde(default)]
    pub(crate) theme: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub(crate) limits_five_hour_reset_at: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub(crate) limits_weekly_reset_at: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub(crate) limits_5h_cap_override: Option<Option<i64>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub(crate) limits_weekly_cap_override: Option<Option<i64>>,
    #[serde(default)]
    pub(crate) limits_source: Option<String>,
    #[serde(default)]
    pub(crate) widget_metrics: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) widget_open: Option<bool>,
}

pub(crate) async fn preferences_post(
    State(s): State<AppState>,
    Json(body): Json<PreferencesBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = s.db_path.clone();
    let events = s.events.clone();
    let resp = blocking(move || -> rusqlite::Result<serde_json::Value> {
        let p = path.as_ref();
        let mut out = serde_json::Map::new();
        out.insert("ok".into(), serde_json::Value::Bool(true));

        if let Some(v) = body.badge_metric {
            let stored = preferences::set_badge_metric(p, &v)?;
            let _ = events.send(serde_json::json!({"type": "preferences", "badge_metric": stored}));
            out.insert("badge_metric".into(), serde_json::Value::String(stored));
        }
        if let Some(v) = body.badge_window_mode {
            let stored = preferences::set_badge_window_mode(p, &v)?;
            let _ = events
                .send(serde_json::json!({"type": "preferences", "badge_window_mode": stored}));
            out.insert(
                "badge_window_mode".into(),
                serde_json::Value::String(stored),
            );
        }
        if let Some(v) = body.glass_enabled {
            let stored = preferences::set_glass_enabled(p, v)?;
            let _ =
                events.send(serde_json::json!({"type": "preferences", "glass_enabled": stored}));
            out.insert("glass_enabled".into(), serde_json::Value::Bool(stored));
        }
        if let Some(v) = body.glass_opacity {
            let stored = preferences::set_glass_opacity(p, v)?;
            let _ =
                events.send(serde_json::json!({"type": "preferences", "glass_opacity": stored}));
            out.insert("glass_opacity".into(), serde_json::Value::from(stored));
        }
        if let Some(v) = body.badge_dock_enabled {
            let stored = preferences::set_badge_dock_enabled(p, v)?;
            let _ = events
                .send(serde_json::json!({"type": "preferences", "badge_dock_enabled": stored}));
            out.insert("badge_dock_enabled".into(), serde_json::Value::Bool(stored));
        }
        if let Some(v) = body.badge_menubar_enabled {
            let stored = preferences::set_badge_menubar_enabled(p, v)?;
            let _ = events
                .send(serde_json::json!({"type": "preferences", "badge_menubar_enabled": stored}));
            out.insert(
                "badge_menubar_enabled".into(),
                serde_json::Value::Bool(stored),
            );
        }
        if let Some(v) = body.limits_enabled {
            let stored = preferences::set_limits_enabled(p, v)?;
            let _ =
                events.send(serde_json::json!({"type": "preferences", "limits_enabled": stored}));
            out.insert("limits_enabled".into(), serde_json::Value::Bool(stored));
        }
        if let Some(v) = body.power_level {
            let stored = preferences::set_power_level(p, v)?;
            let _ = events.send(serde_json::json!({"type": "preferences", "power_level": stored}));
            out.insert("power_level".into(), serde_json::Value::from(stored));
        }
        if let Some(v) = body.multi_provider_enabled {
            let stored = preferences::set_multi_provider_enabled(p, v)?;
            let _ = events
                .send(serde_json::json!({"type": "preferences", "multi_provider_enabled": stored}));
            out.insert(
                "multi_provider_enabled".into(),
                serde_json::Value::Bool(stored),
            );
        }
        if let Some(v) = body.theme {
            let stored = preferences::set_theme(p, &v)?;
            let echo = stored
                .clone()
                .map(serde_json::Value::String)
                .unwrap_or(serde_json::Value::Null);
            let _ = events.send(serde_json::json!({"type": "preferences", "theme": echo.clone()}));
            out.insert("theme".into(), echo);
        }
        for (k, v) in [
            ("limits_five_hour_reset_at", body.limits_five_hour_reset_at),
            ("limits_weekly_reset_at", body.limits_weekly_reset_at),
        ] {
            if let Some(next) = v {
                let stored = preferences::set_limit_reset_at(p, k, next.as_deref())?;
                out.insert(
                    k.into(),
                    stored
                        .map(serde_json::Value::String)
                        .unwrap_or(serde_json::Value::Null),
                );
            }
        }
        for (k, v) in [
            ("limits_5h_cap_override", body.limits_5h_cap_override),
            (
                "limits_weekly_cap_override",
                body.limits_weekly_cap_override,
            ),
        ] {
            if let Some(next) = v {
                let stored = preferences::set_limit_cap_override(p, k, next)?;
                let _ = events.send(serde_json::json!({"type": "preferences", k: stored}));
                out.insert(
                    k.into(),
                    stored
                        .map(serde_json::Value::from)
                        .unwrap_or(serde_json::Value::Null),
                );
            }
        }
        if let Some(v) = body.limits_source {
            let stored = preferences::set_limits_source(p, &v)?;
            let _ =
                events.send(serde_json::json!({"type": "preferences", "limits_source": stored}));
            out.insert("limits_source".into(), serde_json::Value::String(stored));
        }
        if let Some(v) = body.widget_metrics {
            let stored = preferences::set_widget_metrics(p, &v)?;
            let _ =
                events.send(serde_json::json!({"type": "preferences", "widget_metrics": stored}));
            out.insert(
                "widget_metrics".into(),
                serde_json::Value::Array(
                    stored.into_iter().map(serde_json::Value::String).collect(),
                ),
            );
        }
        if let Some(v) = body.widget_open {
            // Widget open/close requests are written here; the Tauri
            // shell reconciles the actual window state via its own poller.
            // For headless cli runs the flag is a no-op but persists for
            // the next launch.
            let stored = preferences::set_widget_open(p, v)?;
            let _ = events.send(serde_json::json!({"type": "preferences", "widget_open": stored}));
            out.insert("widget_open".into(), serde_json::Value::Bool(stored));
        }
        Ok(serde_json::Value::Object(out))
    })
    .await?;
    Ok(resp)
}
