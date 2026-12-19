//! Captured login-shell environment shared by user process launches.

use crate::RuntimeError;
use crate::bounded_process::{
    ProcessScope, kill_group_best_effort, process_group_exists, read_limited,
    spawn_sanitized_process, terminate_process_group,
};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, RwLock},
};
use tokio::process::Command as TokioCommand;
use tokio_util::sync::CancellationToken;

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
/// Runtime starts without guessing an environment. A later successful capture replaces the
/// missing value so every shell-backed feature observes the same environment.
#[derive(Clone)]
pub struct ShellEnvironmentState(Arc<ShellEnvironmentStateInner>);

struct ShellEnvironmentStateInner {
    current: RwLock<Option<ShellEnvironment>>,
    capture_complete: tokio::sync::watch::Sender<bool>,
}

impl Default for ShellEnvironmentState {
    fn default() -> Self {
        Self::from(None)
    }
}

impl From<Option<ShellEnvironment>> for ShellEnvironmentState {
    fn from(environment: Option<ShellEnvironment>) -> Self {
        let (capture_complete, _) = tokio::sync::watch::channel(true);
        Self(Arc::new(ShellEnvironmentStateInner {
            current: RwLock::new(environment),
            capture_complete,
        }))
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
        self.0
            .current
            .read()
            .ok()?
            .as_ref()?
            .user_root
            .clone()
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

    /// Marks a bounded login-shell capture as in progress.
    pub fn capture_started(&self) {
        self.0.capture_complete.send_replace(false);
    }

    /// Marks the current login-shell capture as finished, whether it succeeded or failed.
    pub fn capture_finished(&self) {
        self.0.capture_complete.send_replace(true);
    }

    /// Whether a login-shell capture is currently in progress.
    #[must_use]
    pub fn capture_pending(&self) -> bool {
        !*self.0.capture_complete.borrow()
    }

    /// Waits for an in-progress login-shell capture without creating one, then returns the
    /// captured environment.
    ///
    /// Returns `None` when no environment is available or the caller is cancelled first.
    pub async fn wait_for_capture(
        &self,
        cancellation: &CancellationToken,
    ) -> Option<ShellEnvironment> {
        let mut complete = self.0.capture_complete.subscribe();
        loop {
            if cancellation.is_cancelled() {
                return None;
            }
            if *complete.borrow_and_update() {
                return self.current();
            }
            tokio::select! {
                biased;
                () = cancellation.cancelled() => return None,
                changed = complete.changed() => {
                    if changed.is_err() {
                        return self.current();
                    }
                }
            }
        }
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

struct StartupProcessGuard {
    process_group: u32,
    reader: tokio::task::AbortHandle,
    armed: bool,
}

impl Drop for StartupProcessGuard {
    fn drop(&mut self) {
        if self.armed {
            kill_group_best_effort(self.process_group, libc::SIGKILL);
            self.reader.abort();
        }
    }
}

fn shell_environment(values: Vec<(OsString, OsString)>) -> Result<ShellEnvironment, RuntimeError> {
    let user_root = values
        .iter()
        .find(|(key, _)| key == "HOME")
        .map(|(_, value)| PathBuf::from(value));
    if user_root.as_ref().is_some_and(|home| !home.is_absolute()) {
        return Err(RuntimeError::LoginShellEnvironment("HOME must be absolute"));
    }
    Ok(ShellEnvironment { values, user_root })
}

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
    let group = child.id().ok_or(RuntimeError::LoginShellEnvironment(
        "process identity unavailable",
    ))?;
    let stdout = child
        .stdout
        .take()
        .ok_or(RuntimeError::LoginShellEnvironment("output unavailable"))?;
    let mut reader = tokio::spawn(read_limited(stdout, OUTPUT_LIMIT, None, Default::default()));
    let mut guard = StartupProcessGuard {
        process_group: group,
        reader: reader.abort_handle(),
        armed: true,
    };
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    let status = tokio::select! {
        biased;
        () = cancellation.cancelled() => {
            if !terminate_process_group(&mut child, group).await {
                return Err(RuntimeError::LoginShellEnvironment("could not stop process group"));
            }
            return Err(RuntimeError::LoginShellEnvironment("cancelled"));
        }
        status = child.wait() => status.map_err(|_| RuntimeError::LoginShellEnvironment("could not wait"))?,
        () = tokio::time::sleep_until(deadline) => {
            if !terminate_process_group(&mut child, group).await {
                return Err(RuntimeError::LoginShellEnvironment("could not stop process group"));
            }
            if cancellation.is_cancelled() {
                return Err(RuntimeError::LoginShellEnvironment("cancelled"));
            }
            return Err(RuntimeError::LoginShellEnvironment("timed out after 10 seconds"));
        }
    };
    if process_group_exists(group) {
        kill_group_best_effort(group, libc::SIGKILL);
    }
    let output = tokio::select! {
        output = &mut reader => output.map_err(|_| RuntimeError::LoginShellEnvironment("output unavailable"))?
            .map_err(|_| RuntimeError::LoginShellEnvironment("output unavailable"))?,
        () = cancellation.cancelled() => return Err(RuntimeError::LoginShellEnvironment("cancelled")),
        () = tokio::time::sleep_until(deadline) => return Err(RuntimeError::LoginShellEnvironment("timed out after 10 seconds")),
    };
    guard.armed = false;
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
        let separator = record
            .iter()
            .position(|byte| *byte == b'=')
            .ok_or_else(invalid)?;
        if separator == 0 {
            return Err(invalid());
        }
        let (key, value) = record.split_at(separator);
        if !key
            .first()
            .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
            || !key
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        {
            return Err(invalid());
        }
        let value = value.get(1..).ok_or_else(invalid)?;
        entries.push((
            OsString::from_vec(key.to_vec()),
            OsString::from_vec(value.to_vec()),
        ));
    }
    Err(invalid())
}
