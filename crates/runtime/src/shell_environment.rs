//! Captured login-shell environment shared by user process launches.

use crate::RuntimeError;
#[cfg(unix)]
use crate::bounded_process::{ProcessScope, read_limited, spawn_sanitized_process};
#[cfg(unix)]
use std::process::Stdio;
use std::{
    ffi::{OsStr, OsString},
    mem::DropGuard,
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};
#[cfg(unix)]
use tokio::process::Command as TokioCommand;
use tokio_util::sync::CancellationToken;

#[cfg(unix)]
const SHELL_VARIABLES: &[&str] = &["PATH", "HOME", "USER", "SHELL", "LANG", "TERM", "TMPDIR"];
#[cfg(windows)]
const SHELL_VARIABLES: &[&str] = &[
    "Path",
    "SystemRoot",
    "ComSpec",
    "USERPROFILE",
    "USERNAME",
    "APPDATA",
    "LOCALAPPDATA",
    "HOMEDRIVE",
    "HOMEPATH",
    "PATHEXT",
    "TEMP",
    "TMP",
];

/// Selects the native shell path and only the inherited variables passed to startup.
#[must_use]
pub fn startup_shell_inputs() -> (Option<PathBuf>, Vec<(OsString, OsString)>) {
    let inherited = std::env::vars_os()
        .filter(|(name, _)| {
            SHELL_VARIABLES
                .iter()
                .any(|key| matches_variable(name, key))
        })
        .collect::<Vec<_>>();
    let lookup = |key| {
        inherited
            .iter()
            .find(|(name, _)| matches_variable(name, key))
            .map(|(_, value)| PathBuf::from(value))
    };
    #[cfg(unix)]
    let shell = lookup("SHELL");
    #[cfg(windows)]
    let shell = lookup("ComSpec")
        .filter(|path| path.is_absolute())
        .or_else(|| {
            lookup("SystemRoot")
                .filter(|path| path.is_absolute())
                .map(|root| root.join("System32/cmd.exe"))
        });
    (shell, inherited)
}

fn matches_variable(name: &OsStr, key: &str) -> bool {
    #[cfg(unix)]
    {
        name == OsStr::new(key)
    }
    #[cfg(windows)]
    {
        name.eq_ignore_ascii_case(OsStr::new(key))
    }
}

/// A filtered login-shell environment. Values are never included in debug output.
#[derive(Clone)]
pub struct ShellEnvironment {
    pub(crate) values: Vec<(OsString, OsString)>,
    pub(crate) user_root: Option<PathBuf>,
}

impl std::fmt::Debug for ShellEnvironment {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ShellEnvironment([redacted])")
    }
}

impl ShellEnvironment {
    #[must_use]
    pub fn user_root(&self) -> Option<&Path> {
        self.user_root.as_deref()
    }

    /// The variables a user-facing shell, such as the Terminal, starts with.
    #[must_use]
    pub fn values(&self) -> &[(OsString, OsString)] {
        &self.values
    }
}

/// The latest successfully captured login-shell environment.
///
/// Runtime starts without guessing an environment. While it is missing, the next thing that needs
/// it starts one capture, which every caller shares, so a failed startup heals on fresh demand.
#[derive(Clone)]
pub struct ShellEnvironmentState(Arc<ShellEnvironmentStateInner>);

struct ShellEnvironmentStateInner {
    current: RwLock<Option<ShellEnvironment>>,
    /// Absent when the caller supplies the environment itself, so there is nothing to capture.
    login_shell: Option<LoginShell>,
    capture: tokio::sync::watch::Sender<Capture>,
}

struct LoginShell {
    path: PathBuf,
    inherited: Vec<(OsString, OsString)>,
    /// Ends the capture when its host shuts down, never just because one caller gave up.
    cancellation: CancellationToken,
}

#[derive(Clone, Copy)]
enum Capture {
    Running,
    /// Why the last capture produced nothing.
    Failed(&'static str),
    Idle,
}

impl ShellEnvironmentState {
    fn new(environment: Option<ShellEnvironment>, login_shell: Option<LoginShell>) -> Self {
        let (capture, _) = tokio::sync::watch::channel(Capture::Idle);
        Self(Arc::new(ShellEnvironmentStateInner {
            current: RwLock::new(environment),
            login_shell,
            capture,
        }))
    }

    /// An environment still to be captured from this login shell.
    #[must_use]
    pub fn login_shell(
        path: PathBuf,
        inherited: Vec<(OsString, OsString)>,
        cancellation: CancellationToken,
    ) -> Self {
        Self::new(
            None,
            Some(LoginShell {
                path,
                inherited,
                cancellation,
            }),
        )
    }
}

impl Default for ShellEnvironmentState {
    fn default() -> Self {
        Self::from(None)
    }
}

impl From<Option<ShellEnvironment>> for ShellEnvironmentState {
    fn from(environment: Option<ShellEnvironment>) -> Self {
        Self::new(environment, None)
    }
}

impl From<ShellEnvironment> for ShellEnvironmentState {
    fn from(environment: ShellEnvironment) -> Self {
        Some(environment).into()
    }
}

impl ShellEnvironmentState {
    #[must_use]
    pub fn current(&self) -> Option<ShellEnvironment> {
        self.0
            .current
            .read()
            .ok()
            .and_then(|environment| environment.clone())
    }

    /// The user's home folder from the captured login shell, if one is available yet.
    #[must_use]
    pub fn user_root(&self) -> Option<PathBuf> {
        self.0.current.read().ok()?.as_ref()?.user_root.clone()
    }

    /// Returns whether this makes a previously unavailable environment available.
    pub fn replace(&self, environment: ShellEnvironment) -> bool {
        if let Ok(mut current) = self.0.current.write() {
            let was_unavailable = current.is_none();
            *current = Some(environment);
            return was_unavailable;
        }
        false
    }

    /// Whether a login-shell capture is currently in progress.
    #[must_use]
    pub fn capture_pending(&self) -> bool {
        matches!(*self.0.capture.borrow(), Capture::Running)
    }

    /// Ends any capture in progress and waits for its processes to be gone.
    pub(crate) async fn stop_capture(&self) {
        if let Some(login_shell) = &self.0.login_shell {
            login_shell.cancellation.cancel();
            self.captured().await;
        }
    }

    async fn captured(&self) -> Capture {
        let mut capture = self.0.capture.subscribe();
        // The sender lives in `self`, so the channel cannot close while this waits.
        capture
            .wait_for(|capture| !matches!(capture, Capture::Running))
            .await
            .map_or(Capture::Idle, |capture| *capture)
    }
}

impl crate::Runtime {
    /// Starts capturing the login shell unless a capture is already running or there is no
    /// login shell to capture. Call it from within the Tokio runtime.
    pub fn capture_shell_environment(&self) {
        let state = &self.inner.shell_environment;
        let Some(login_shell) = &state.0.login_shell else {
            return;
        };
        if login_shell.cancellation.is_cancelled()
            || !state.0.capture.send_if_modified(|capture| {
                let idle = !matches!(capture, Capture::Running);
                *capture = Capture::Running;
                idle
            })
        {
            return;
        }
        let (path, inherited, cancellation) = (
            login_shell.path.clone(),
            login_shell.inherited.clone(),
            login_shell.cancellation.clone(),
        );
        let runtime = self.clone();
        // A capture that is dropped or panics must not leave its callers waiting.
        let finished = DropGuard::new(state.clone(), |state| {
            state.0.capture.send_if_modified(|capture| {
                let running = matches!(capture, Capture::Running);
                if running {
                    *capture = Capture::Failed("the capture stopped");
                }
                running
            });
        });
        tokio::spawn(async move {
            let next = match capture_login_shell_environment(&path, inherited, cancellation).await {
                Ok(environment) => {
                    runtime.replace_shell_environment(environment);
                    Capture::Idle
                }
                Err(error) => {
                    tracing::warn!(%error, "login shell environment is unavailable");
                    Capture::Failed(match error {
                        RuntimeError::LoginShellEnvironment(reason) => reason,
                        _ => "the capture failed",
                    })
                }
            };
            finished.0.capture.send_replace(next);
        });
    }

    /// The login-shell environment, capturing it first when it is missing. Callers share one
    /// bounded capture, and a failure is not retried until something asks again. Cancelling ends
    /// only this caller's wait.
    ///
    /// # Errors
    /// Returns why there is no environment, so the caller starts no process.
    pub async fn shell_environment(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<ShellEnvironment, RuntimeError> {
        let state = &self.inner.shell_environment;
        // A running capture may be replacing a repaired environment, so wait for it too.
        if !state.capture_pending()
            && let Some(environment) = state.current()
        {
            return Ok(environment);
        }
        self.capture_shell_environment();
        let capture = tokio::select! {
            biased;
            () = cancellation.cancelled() => {
                return Err(RuntimeError::LoginShellEnvironment("cancelled"));
            }
            capture = state.captured() => capture,
        };
        state
            .current()
            .ok_or(RuntimeError::LoginShellEnvironment(match capture {
                Capture::Failed(reason) => reason,
                Capture::Running | Capture::Idle => "not configured",
            }))
    }
}

/// Captures a login shell's filtered environment once before opening the runtime.
///
/// The inherited startup environment is filtered before starting the shell. Output before the
/// post-startup marker is ignored. Capture that takes more than ten seconds fails. No captured
/// values are logged or included in errors.
///
/// # Errors
/// Returns an error if the shell is invalid, fails, exceeds the documented limits or is cancelled.
#[cfg(unix)]
pub async fn capture_login_shell_environment(
    shell: &Path,
    inherited: Vec<(OsString, OsString)>,
    cancellation: CancellationToken,
) -> Result<ShellEnvironment, RuntimeError> {
    capture_login_shell_environment_inner(
        shell,
        crate::project_shell_environment(inherited),
        cancellation,
    )
    .await
}

/// Uses Windows' inherited logon environment without starting a shell.
///
/// # Errors
/// Returns an error if capture is cancelled or the configured user profile path is relative.
#[cfg(windows)]
pub async fn capture_login_shell_environment(
    _shell: &Path,
    inherited: Vec<(OsString, OsString)>,
    cancellation: CancellationToken,
) -> Result<ShellEnvironment, RuntimeError> {
    if cancellation.is_cancelled() {
        return Err(RuntimeError::LoginShellEnvironment("cancelled"));
    }
    shell_environment(windows_shell_environment(inherited))
}

#[cfg(windows)]
pub(crate) fn windows_shell_environment(
    inherited: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    let inherited = inherited.into_iter().collect::<Vec<_>>();
    SHELL_VARIABLES
        .iter()
        .filter_map(|key| {
            let (_, value) = inherited
                .iter()
                .rfind(|(name, _)| matches_variable(name, key))?;
            let value = if *key == "Path" {
                std::env::join_paths(std::env::split_paths(value).filter(|path| path.is_absolute()))
                    .ok()?
            } else {
                value.clone()
            };
            Some((OsString::from(*key), value))
        })
        .collect()
}

#[cfg(unix)]
async fn capture_login_shell_environment_inner(
    shell: &Path,
    inherited: Vec<(OsString, OsString)>,
    cancellation: CancellationToken,
) -> Result<ShellEnvironment, RuntimeError> {
    use std::os::unix::fs::PermissionsExt;
    if !shell.is_absolute() {
        return Err(RuntimeError::LoginShellEnvironment(
            "shell path must be absolute",
        ));
    }
    let metadata = tokio::fs::metadata(shell)
        .await
        .map_err(|_| RuntimeError::LoginShellEnvironment("shell is unavailable"))?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Err(RuntimeError::LoginShellEnvironment(
            "shell is not executable",
        ));
    }
    let id = uuid::Uuid::now_v7().simple().to_string();
    let start = format!("HULL_LOGIN_ENV_START_{id}");
    let end = format!("HULL_LOGIN_ENV_END_{id}");
    let script = format!("printf '\\0{start}\\0'; /usr/bin/env -0 || exit $?; printf '{end}\\0'");
    let bytes = capture_login_output(shell.to_path_buf(), script, inherited, cancellation).await?;
    let entries = parse_login_output(&bytes, start.as_bytes(), end.as_bytes())?;
    shell_environment(crate::project_shell_environment(entries))
}

fn shell_environment(values: Vec<(OsString, OsString)>) -> Result<ShellEnvironment, RuntimeError> {
    #[cfg(unix)]
    let home_variable = "HOME";
    #[cfg(windows)]
    let home_variable = "USERPROFILE";
    let user_root = values
        .iter()
        .find(|(key, _)| key == OsStr::new(home_variable))
        .map(|(_, value)| PathBuf::from(value));
    if user_root.as_ref().is_some_and(|home| !home.is_absolute()) {
        #[cfg(unix)]
        return Err(RuntimeError::LoginShellEnvironment("HOME must be absolute"));
        #[cfg(windows)]
        return Err(RuntimeError::LoginShellEnvironment(
            "USERPROFILE must be absolute",
        ));
    }
    Ok(ShellEnvironment { values, user_root })
}

#[cfg(unix)]
async fn capture_login_output(
    shell: PathBuf,
    script: String,
    environment: Vec<(OsString, OsString)>,
    cancellation: CancellationToken,
) -> Result<Vec<u8>, RuntimeError> {
    const OUTPUT_LIMIT: usize = 1024 * 1024;
    if cancellation.is_cancelled() {
        return Err(RuntimeError::LoginShellEnvironment("cancelled"));
    }
    let mut command = TokioCommand::new(shell);
    command
        // Interactive too, so the PATH set in .zshrc or .bashrc (nvm, volta, mise) is included.
        .args(["-l", "-i", "-c", &script])
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = spawn_sanitized_process(command, environment, ProcessScope::StartupEnvironment)
        .map_err(|_| RuntimeError::LoginShellEnvironment("could not start"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or(RuntimeError::LoginShellEnvironment("output unavailable"))?;
    let mut reader = tokio::spawn(read_limited(stdout, OUTPUT_LIMIT, None, Default::default()));
    let abort_on_early_return = DropGuard::new(reader.abort_handle(), |reader| reader.abort());
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    let status = tokio::select! {
        biased;
        () = cancellation.cancelled() => {
            child.terminate().await;
            return Err(RuntimeError::LoginShellEnvironment("cancelled"));
        }
        status = child.wait() => status.map_err(|_| RuntimeError::LoginShellEnvironment("could not wait"))?,
        () = tokio::time::sleep_until(deadline) => {
            child.terminate().await;
            if cancellation.is_cancelled() {
                return Err(RuntimeError::LoginShellEnvironment("cancelled"));
            }
            return Err(RuntimeError::LoginShellEnvironment("timed out after 10 seconds"));
        }
    };
    child.kill_tree();
    let output = tokio::select! {
        output = &mut reader => output.map_err(|_| RuntimeError::LoginShellEnvironment("output unavailable"))?
            .map_err(|_| RuntimeError::LoginShellEnvironment("output unavailable"))?,
        () = cancellation.cancelled() => return Err(RuntimeError::LoginShellEnvironment("cancelled")),
        () = tokio::time::sleep_until(deadline) => return Err(RuntimeError::LoginShellEnvironment("timed out after 10 seconds")),
    };
    DropGuard::dismiss(abort_on_early_return);
    if !status.success() {
        return Err(RuntimeError::LoginShellEnvironment(
            "shell exited unsuccessfully",
        ));
    }
    if output.1 {
        return Err(RuntimeError::LoginShellEnvironment("output exceeded 1 MiB"));
    }
    Ok(output.0)
}

#[cfg(unix)]
fn parse_login_output(
    output: &[u8],
    start: &[u8],
    end: &[u8],
) -> Result<Vec<(OsString, OsString)>, RuntimeError> {
    use std::os::unix::ffi::OsStringExt;
    let invalid = || RuntimeError::LoginShellEnvironment("invalid shell output");
    if output.last() != Some(&0) {
        return Err(invalid());
    }
    let mut records = output.split(|byte| *byte == 0);
    if !records.any(|record| record == start) {
        return Err(invalid());
    }
    let mut entries = Vec::new();
    for record in records {
        if record == end {
            return Ok(entries);
        }
        let (key, value) = record
            .split_once(|byte| *byte == b'=')
            .ok_or_else(invalid)?;
        if !key
            .first()
            .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
            || !key
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        {
            return Err(invalid());
        }
        entries.push((
            OsString::from_vec(key.to_vec()),
            OsString::from_vec(value.to_vec()),
        ));
    }
    Err(invalid())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn inherited_windows_environment_keeps_native_paths_and_omits_secrets() {
        let inherited = [
            ("PATH", r".;C:\Windows\System32;tools"),
            ("sysTEMroot", r"C:\Windows"),
            ("UserProfile", r"C:\Users\Fixture"),
            ("OPENAI_API_KEY", "synthetic fixture"),
        ]
        .map(|(key, value)| (key.into(), value.into()))
        .to_vec();
        let captured =
            capture_login_shell_environment(Path::new(""), inherited, CancellationToken::new())
                .await
                .unwrap();
        assert_eq!(captured.user_root(), Some(Path::new(r"C:\Users\Fixture")));
        assert_eq!(
            captured.values,
            [
                ("Path".into(), r"C:\Windows\System32".into()),
                ("SystemRoot".into(), r"C:\Windows".into()),
                ("USERPROFILE".into(), r"C:\Users\Fixture".into()),
            ]
        );
    }
}
