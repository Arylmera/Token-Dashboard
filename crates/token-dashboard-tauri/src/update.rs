//! In-app updates.

use tauri::AppHandle;

/// A cargo-built binary always sits under `target/{debug,release}/`; an
/// installed one never does. Used to keep dev runs out of the update flow.
pub(crate) fn is_dev_build() -> bool {
    std::env::current_exe()
        .ok()
        .map(|p| p.components().any(|c| c.as_os_str() == "target"))
        .unwrap_or(false)
}

/// Check GitHub Releases for a newer version (via tauri-plugin-updater's
/// latest.json endpoint). Prompts before installing. `report_no_update`
/// distinguishes the manual tray click (always answer) from the silent
/// startup check (only speak when there is something to do).
pub(crate) fn spawn_app_update_check(app: AppHandle, report_no_update: bool) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
    use tauri_plugin_notification::NotificationExt;
    use tauri_plugin_updater::UpdaterExt;
    tauri::async_runtime::spawn(async move {
        let update = match app.updater() {
            Ok(u) => u.check().await,
            Err(e) => Err(e),
        };
        match update {
            // Validation tags (`v5.1.4-validation`) publish a latest.json too,
            // so the updater offers a prerelease as if it were a release. Only
            // plain versions are ever installable.
            Ok(Some(update)) if update.version.contains('-') => {
                eprintln!(
                    "ignoring prerelease update {} (installed {})",
                    update.version,
                    app.package_info().version
                );
                if report_no_update {
                    let _ = app
                        .notification()
                        .builder()
                        .title("Token Dashboard")
                        .body(format!(
                            "You're up to date (v{}).",
                            app.package_info().version
                        ))
                        .show();
                }
            }
            Ok(Some(update)) => {
                let version = update.version.clone();
                let dialog_app = app.clone();
                let install = tokio::task::spawn_blocking(move || {
                    dialog_app
                        .dialog()
                        .message(format!(
                            "Token Dashboard {version} is available. Install and restart?"
                        ))
                        .title("Update available")
                        .buttons(MessageDialogButtons::OkCancelCustom(
                            "Install".into(),
                            "Later".into(),
                        ))
                        .blocking_show()
                })
                .await
                .unwrap_or(false);
                if !install {
                    return;
                }
                match update.download_and_install(|_, _| {}, || {}).await {
                    // On Windows the installer exits the app itself; restart()
                    // covers macOS/Linux where the binary is swapped in place.
                    Ok(()) => app.restart(),
                    Err(e) => {
                        eprintln!("update install failed: {e}");
                        let _ = app
                            .notification()
                            .builder()
                            .title("Token Dashboard update failed")
                            .body(e.to_string())
                            .show();
                    }
                }
            }
            Ok(None) => {
                if report_no_update {
                    let _ = app
                        .notification()
                        .builder()
                        .title("Token Dashboard")
                        .body(format!(
                            "You're up to date (v{}).",
                            app.package_info().version
                        ))
                        .show();
                }
            }
            Err(e) => {
                eprintln!("update check failed: {e}");
                if report_no_update {
                    let _ = app
                        .notification()
                        .builder()
                        .title("Token Dashboard")
                        .body(format!("Update check failed: {e}"))
                        .show();
                }
            }
        }
    });
}
