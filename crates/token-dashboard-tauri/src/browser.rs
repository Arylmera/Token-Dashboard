//! Links that leave the app.

#[tauri::command]
pub(crate) fn open_external(url: String) -> Result<(), String> {
    // Allowlist: only http/https URLs may be opened from the webview.
    // Anything else is rejected to prevent shell-execution surprises.
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("only http/https urls are allowed".into());
    }
    open_browser(&url);
    Ok(())
}

pub(crate) fn open_browser(url: &str) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/c", "start", "", url])
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}
