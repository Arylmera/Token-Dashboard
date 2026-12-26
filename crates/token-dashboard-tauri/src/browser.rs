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
        let _ = shell_open(url);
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

/// Open with the default program. No command line: cmd.exe would read `&` and
/// `%` in the address as its own syntax.
#[cfg(target_os = "windows")]
fn shell_open(target: &str) -> bool {
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: isize,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> isize;
    }
    const SW_SHOWNORMAL: i32 = 1;
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (operation, file) = (wide("open"), wide(target));
    let none = std::ptr::null();
    // Safety: both strings end with 0 and live until the call returns.
    let code = unsafe {
        ShellExecuteW(
            0,
            operation.as_ptr(),
            file.as_ptr(),
            none,
            none,
            SW_SHOWNORMAL,
        )
    };
    code > 32 // Documented: 32 or less is an error code.
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    /// Opens nothing; proves that the call reaches Windows and reads its answer.
    #[test]
    fn a_missing_target_is_reported() {
        assert!(!super::shell_open("C:\\td-no-such-folder\\none.txt"));
    }
}
