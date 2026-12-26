use praetorium_core::events::ClaudeEvent;
use praetorium_core::parser::parse_line;
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use tauri::ipc::Channel;
use tauri::State;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};

/// Drop env vars that put a spawned `claude` into nested/API mode, so it uses
/// the user's subscription auth. Keeps everything else (PATH, HOME, ...).
pub fn sanitized_env<I: IntoIterator<Item = (String, String)>>(vars: I) -> Vec<(String, String)> {
    vars.into_iter()
        .filter(|(k, _)| {
            k != "CLAUDECODE" && k != "ANTHROPIC_API_KEY" && !k.starts_with("CLAUDE_CODE")
        })
        .collect()
}

/// A planned `claude` invocation: the CLI args, the prompt for its stdin and an
/// optional working dir.
pub struct ClaudeInvocation {
    pub args: Vec<String>,
    pub prompt: String,
    pub cwd: Option<String>,
}

/// A run id → child-process registry, so in-flight `claude` runs can be killed.
pub struct Registry<T>(pub Arc<Mutex<HashMap<String, T>>>);

impl<T> Default for Registry<T> {
    fn default() -> Self {
        Registry(Arc::new(Mutex::new(HashMap::new())))
    }
}

impl<T> Clone for Registry<T> {
    fn clone(&self) -> Self {
        Registry(self.0.clone())
    }
}

impl<T> Registry<T> {
    pub fn insert(&self, id: String, val: T) {
        self.0.lock().unwrap().insert(id, val);
    }
    /// Remove and return the value; a second call for the same id yields `None`.
    pub fn take(&self, id: &str) -> Option<T> {
        self.0.lock().unwrap().remove(id)
    }
}

pub type RunRegistry = Registry<Child>;

/// Build the `claude` arg vector + working dir from the run options. `--resume`
/// continues a prior session; the prompt stays out of the arguments, because
/// cmd.exe reads those of a batch shim as commands and variables; `--model`
/// is appended only when a model is chosen; `cwd` is carried through untouched.
pub fn plan_claude(
    prompt: &str,
    cwd: Option<String>,
    model: Option<String>,
    resume_id: Option<String>,
) -> ClaudeInvocation {
    let mut args = Vec::new();
    if let Some(id) = resume_id {
        args.push("--resume".to_string());
        args.push(id);
    }
    args.extend([
        "-p".to_string(),
        "--output-format".to_string(),
        "stream-json".to_string(),
        "--verbose".to_string(),
    ]);
    if let Some(model) = model {
        args.push("--model".to_string());
        args.push(model);
    }
    ClaudeInvocation {
        args,
        prompt: prompt.to_string(),
        cwd,
    }
}

/// Resolve the `claude` executable to an absolute path.
///
/// `Command::new("claude")` relies on a bare-name PATH lookup, which is fragile
/// on Windows: a GUI-launched app can inherit a stale PATH that predates the
/// claude install, and `CreateProcess` won't resolve PATHEXT shims (.cmd/.bat)
/// for a bare name. Search PATH explicitly for the known executable names, then
/// fall back to well-known install locations, then to the bare name so a
/// correctly-configured PATH still works.
fn resolve_claude_program() -> OsString {
    #[cfg(windows)]
    const NAMES: &[&str] = &["claude.exe", "claude.cmd", "claude.bat"];
    #[cfg(not(windows))]
    const NAMES: &[&str] = &["claude"];

    let hit = |dir: &PathBuf| -> Option<PathBuf> {
        NAMES.iter().map(|n| dir.join(n)).find(|p| p.is_file())
    };

    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            if let Some(found) = hit(&dir) {
                return found.into_os_string();
            }
        }
    }

    #[cfg(windows)]
    {
        let mut roots: Vec<PathBuf> = Vec::new();
        if let Some(v) = std::env::var_os("LOCALAPPDATA") {
            roots.push(
                PathBuf::from(v)
                    .join("Microsoft")
                    .join("WinGet")
                    .join("Links"),
            );
        }
        if let Some(v) = std::env::var_os("USERPROFILE") {
            roots.push(PathBuf::from(v).join(".local").join("bin"));
        }
        if let Some(v) = std::env::var_os("APPDATA") {
            roots.push(PathBuf::from(v).join("npm"));
        }
        for root in &roots {
            if let Some(found) = hit(root) {
                return found.into_os_string();
            }
        }
    }

    OsString::from("claude")
}

/// True when the resolved program is a Windows batch shim (.cmd/.bat), which
/// `CreateProcess` can't execute directly — it must be run via `cmd.exe /C`.
fn is_batch_shim(program: &OsString) -> bool {
    let s = program.to_string_lossy().to_ascii_lowercase();
    s.ends_with(".cmd") || s.ends_with(".bat")
}

/// Start the planned run and write the prompt to its stdin; batch shims go
/// through cmd.exe. Must run inside the tokio runtime.
fn start_claude(program: &OsString, plan: ClaudeInvocation) -> Result<Child, String> {
    let mut command = if is_batch_shim(program) {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(program).args(&plan.args);
        c
    } else {
        let mut c = Command::new(program);
        c.args(&plan.args);
        c
    };
    command
        .env_clear()
        .envs(sanitized_env(std::env::vars()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        // tokio's Command exposes creation_flags inherently on Windows.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    // A no-cwd run must NOT inherit the app's own working directory: for an
    // installed build that's the binary's install dir (e.g.
    // %LOCALAPPDATA%\praetorium), which the file-watcher then reads back and
    // surfaces as a bogus "praetorium" project label on the observed twin.
    // Fall back to the user's home directory — a neutral, real workspace.
    let dir = plan.cwd.or_else(|| {
        std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .ok()
    });
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    let mut child = command.spawn().map_err(|e| {
        format!(
            "failed to spawn claude ({}): {e}",
            program.to_string_lossy()
        )
    })?;
    // A task: a prompt longer than the pipe waits until `claude` reads it.
    let mut stdin = child.stdin.take().ok_or("missing stdin pipe")?;
    tokio::spawn(async move {
        // A run that ended early closes the pipe; its exit code tells why.
        let _ = stdin.write_all(plan.prompt.as_bytes()).await;
        // Dropped here: end of file, so `claude` starts.
    });
    Ok(child)
}

/// Spawn `claude -p --output-format stream-json` and stream parsed
/// events to the frontend through `on_event`. Returns once spawning is done;
/// streaming continues on a background task.
///
/// We spawn via `tokio::process` rather than `tauri-plugin-shell` so we can
/// write the prompt to stdin and close it: `claude -p` waits ~3s on a pipe that
/// stays open and empty. On Windows we still set CREATE_NO_WINDOW so the child
/// (claude.exe, resolved from PATH) spawns without a console window.
#[tauri::command]
pub async fn run_claude(
    run_id: String,
    prompt: String,
    cwd: Option<String>,
    model: Option<String>,
    resume_id: Option<String>,
    on_event: Channel<ClaudeEvent>,
    registry: State<'_, RunRegistry>,
) -> Result<(), String> {
    let plan = plan_claude(&prompt, cwd, model, resume_id);
    // Resolve claude to a concrete path so a stale/incomplete PATH on a
    // GUI-launched app doesn't break the spawn.
    let mut child = start_claude(&resolve_claude_program(), plan)?;
    let stdout = child.stdout.take().ok_or("missing stdout pipe")?;
    let stderr = child.stderr.take().ok_or("missing stderr pipe")?;
    registry.insert(run_id.clone(), child);

    let reg = registry.inner().clone();
    tauri::async_runtime::spawn(async move {
        let mut out = Some(BufReader::new(stdout).lines());
        let mut err = Some(BufReader::new(stderr).lines());
        loop {
            tokio::select! {
                res = async { out.as_mut().unwrap().next_line().await }, if out.is_some() => {
                    match res {
                        Ok(Some(line)) => for ev in parse_line(&line) { let _ = on_event.send(ev); },
                        _ => out = None,
                    }
                }
                res = async { err.as_mut().unwrap().next_line().await }, if err.is_some() => {
                    match res {
                        Ok(Some(line)) => { let _ = on_event.send(ClaudeEvent::RunError { message: line }); }
                        _ => err = None,
                    }
                }
                else => break,
            }
        }
        // Pipes hit EOF: the process is exiting. Reclaim the child from the
        // registry to await its exit code; `None` means stop_claude already
        // killed and removed it.
        let code = match reg.take(&run_id) {
            Some(mut child) => child.wait().await.ok().and_then(|s| s.code()).unwrap_or(-1),
            None => -1,
        };
        let _ = on_event.send(ClaudeEvent::RunComplete { exit_code: code });
    });

    Ok(())
}

/// Kill an in-flight run by its run id. No-op if the run already finished.
#[tauri::command]
pub async fn stop_claude(run_id: String, registry: State<'_, RunRegistry>) -> Result<(), String> {
    if let Some(mut child) = registry.take(&run_id) {
        let _ = child.start_kill();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    use super::start_claude;
    use super::{is_batch_shim, plan_claude, resolve_claude_program, sanitized_env};
    use std::ffi::OsString;

    #[test]
    fn batch_shim_detection() {
        assert!(is_batch_shim(&OsString::from("C:\\x\\claude.cmd")));
        assert!(is_batch_shim(&OsString::from("C:\\x\\CLAUDE.BAT")));
        assert!(!is_batch_shim(&OsString::from("C:\\x\\claude.exe")));
        assert!(!is_batch_shim(&OsString::from("claude")));
    }

    /// npm installs `claude` as a .cmd file, so cmd.exe reads the command line.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_batch_shim_gets_the_prompt_unchanged() {
        let dir = std::env::temp_dir().join(format!("td shim {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let shim = dir.join("claude.cmd");
        std::fs::write(
            &shim,
            "@echo off\r\n>args.txt echo %*\r\nfindstr \"^\" >stdin.txt\r\n",
        )
        .unwrap();
        let prompt = "say \"hi\" & echo x>evil.txt | é %OS% ^ !\nsecond line";
        let cwd = Some(dir.to_string_lossy().into_owned());
        let plan = plan_claude(prompt, cwd, Some("opus".into()), None);
        let mut child = start_claude(&shim.into(), plan).unwrap();
        child.wait().await.unwrap();
        let read = |name| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
        let (args, stdin) = (read("args.txt"), read("stdin.txt"));
        let evil = dir.join("evil.txt").exists();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!evil, "the prompt ran as a command");
        assert_eq!(stdin.replace("\r\n", "\n").trim_end(), prompt);
        assert!(
            args.contains("-p") && args.contains("--model opus"),
            "{args}"
        );
    }

    #[test]
    fn resolve_claude_never_empty() {
        // Always yields a usable program token, falling back to the bare name.
        assert!(!resolve_claude_program().is_empty());
    }

    #[test]
    fn registry_take_returns_value_once() {
        use super::Registry;
        let r: Registry<u32> = Registry::default();
        r.insert("a".to_string(), 7);
        assert_eq!(r.take("a"), Some(7));
        assert_eq!(r.take("a"), None);
    }

    #[test]
    fn includes_model_arg_only_when_provided() {
        let with = plan_claude("hi", None, Some("opus".to_string()), None);
        assert!(with
            .args
            .windows(2)
            .any(|w| w[0] == "--model" && w[1] == "opus"));

        let without = plan_claude("hi", None, None, None);
        assert!(!without.args.iter().any(|a| a == "--model"));
    }

    #[test]
    fn includes_resume_arg_only_when_provided() {
        let with = plan_claude("hi", None, None, Some("sess-123".to_string()));
        assert!(with
            .args
            .windows(2)
            .any(|w| w[0] == "--resume" && w[1] == "sess-123"));

        let without = plan_claude("hi", None, None, None);
        assert!(!without.args.iter().any(|a| a == "--resume"));
    }

    #[test]
    fn composes_model_and_resume() {
        let plan = plan_claude("hi", None, Some("opus".to_string()), Some("s1".to_string()));
        let joined = plan.args.join(" ");
        assert!(joined.contains("--model opus"));
        assert!(joined.contains("--resume s1"));
    }

    #[test]
    fn sets_cwd_only_when_provided() {
        let with = plan_claude("hi", Some("/tmp/proj".to_string()), None, None);
        assert_eq!(with.cwd, Some("/tmp/proj".to_string()));

        let without = plan_claude("hi", None, None, None);
        assert_eq!(without.cwd, None);
    }

    #[test]
    fn always_includes_base_args() {
        let plan = plan_claude("do thing", None, None, None);
        assert_eq!(
            plan.args,
            vec!["-p", "--output-format", "stream-json", "--verbose"]
        );
        assert_eq!(plan.prompt, "do thing");
    }

    #[test]
    fn resume_arg_comes_first_only_when_provided() {
        let with = plan_claude("follow up", None, None, Some("sess-123".to_string()));
        assert_eq!(
            with.args,
            vec![
                "--resume",
                "sess-123",
                "-p",
                "--output-format",
                "stream-json",
                "--verbose"
            ]
        );
        assert_eq!(with.prompt, "follow up");

        let without = plan_claude("first", None, None, None);
        assert!(!without.args.iter().any(|a| a == "--resume"));
    }

    #[test]
    fn strips_nested_session_vars_keeps_path() {
        let input = vec![
            ("PATH".to_string(), "/usr/bin".to_string()),
            ("CLAUDECODE".to_string(), "1".to_string()),
            (
                "CLAUDE_CODE_ENTRYPOINT".to_string(),
                "claude-desktop".to_string(),
            ),
            ("ANTHROPIC_API_KEY".to_string(), "sk-x".to_string()),
            ("HOME".to_string(), "/home/u".to_string()),
        ];
        let out = sanitized_env(input);
        let keys: Vec<_> = out.iter().map(|(k, _)| k.as_str()).collect();
        assert!(keys.contains(&"PATH"));
        assert!(keys.contains(&"HOME"));
        assert!(!keys.contains(&"CLAUDECODE"));
        assert!(!keys.contains(&"CLAUDE_CODE_ENTRYPOINT"));
        assert!(!keys.contains(&"ANTHROPIC_API_KEY"));
    }
}
