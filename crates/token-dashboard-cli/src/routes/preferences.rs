//! User preferences.

use axum::{extract::State, response::Json};
use serde::{Deserialize, Serialize};
use serde_json::json;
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
    pub(crate) vault_path: Option<String>,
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
            vault_path: preferences::get_vault_path(p)?,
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
    #[serde(default)]
    pub(crate) vault_path: Option<String>,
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
        out.insert("ok".into(), json!(true));
        // Echo a stored value to the caller and tell open windows about it.
        let publish = |out: &mut serde_json::Map<_, _>, key: &str, stored: serde_json::Value| {
            let _ = events.send(json!({"type": "preferences", key: stored}));
            out.insert(key.into(), stored);
        };

        if let Some(v) = body.badge_metric {
            let stored = preferences::set_badge_metric(p, &v)?;
            publish(&mut out, "badge_metric", json!(stored));
        }
        if let Some(v) = body.badge_window_mode {
            let stored = preferences::set_badge_window_mode(p, &v)?;
            publish(&mut out, "badge_window_mode", json!(stored));
        }
        if let Some(v) = body.glass_enabled {
            let stored = preferences::set_glass_enabled(p, v)?;
            publish(&mut out, "glass_enabled", json!(stored));
        }
        if let Some(v) = body.glass_opacity {
            let stored = preferences::set_glass_opacity(p, v)?;
            publish(&mut out, "glass_opacity", json!(stored));
        }
        if let Some(v) = body.badge_dock_enabled {
            let stored = preferences::set_badge_dock_enabled(p, v)?;
            publish(&mut out, "badge_dock_enabled", json!(stored));
        }
        if let Some(v) = body.badge_menubar_enabled {
            let stored = preferences::set_badge_menubar_enabled(p, v)?;
            publish(&mut out, "badge_menubar_enabled", json!(stored));
        }
        if let Some(v) = body.limits_enabled {
            let stored = preferences::set_limits_enabled(p, v)?;
            publish(&mut out, "limits_enabled", json!(stored));
        }
        if let Some(v) = body.power_level {
            let stored = preferences::set_power_level(p, v)?;
            publish(&mut out, "power_level", json!(stored));
        }
        if let Some(v) = body.multi_provider_enabled {
            let stored = preferences::set_multi_provider_enabled(p, v)?;
            publish(&mut out, "multi_provider_enabled", json!(stored));
        }
        if let Some(v) = body.theme {
            let stored = preferences::set_theme(p, &v)?;
            publish(&mut out, "theme", json!(stored));
        }
        // Reset times are echoed without an event, unlike every other key.
        for (k, v) in [
            ("limits_five_hour_reset_at", body.limits_five_hour_reset_at),
            ("limits_weekly_reset_at", body.limits_weekly_reset_at),
        ] {
            if let Some(next) = v {
                let stored = preferences::set_limit_reset_at(p, k, next.as_deref())?;
                out.insert(k.into(), json!(stored));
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
                publish(&mut out, k, json!(stored));
            }
        }
        if let Some(v) = body.limits_source {
            let stored = preferences::set_limits_source(p, &v)?;
            publish(&mut out, "limits_source", json!(stored));
        }
        if let Some(v) = body.widget_metrics {
            let stored = preferences::set_widget_metrics(p, &v)?;
            publish(&mut out, "widget_metrics", json!(stored));
        }
        if let Some(v) = body.vault_path {
            let stored = preferences::set_vault_path(p, &v)?;
            publish(&mut out, "vault_path", json!(stored));
        }
        // Widget open/close requests are written here; the Tauri shell
        // reconciles the actual window state via its own poller. For headless
        // cli runs the flag is a no-op but persists for the next launch.
        if let Some(v) = body.widget_open {
            let stored = preferences::set_widget_open(p, v)?;
            publish(&mut out, "widget_open", json!(stored));
        }
        Ok(serde_json::Value::Object(out))
    })
    .await?;
    Ok(resp)
}
