//! Captured login-shell environment shared by user process launches.

use crate::RuntimeError;
#[cfg(unix)]
use crate::bounded_process::{
    ProcessScope, kill_group_best_effort, process_group_exists, read_limited,
    spawn_sanitized_process, terminate_process_group,
};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};
#[cfg(unix)]
use std::process::Stdio;
#[cfg(unix)]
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
}

/// Captures a login shell's filtered environment once before opening the runtime.
///
/// The inherited startup environment is filtered before starting the shell. Output before the
/// post-startup marker is ignored. If capture takes more than four seconds, the inherited
/// environment is used instead. No captured values are logged or included in errors.
///
/// # Errors
/// Returns an error if the shell is invalid, fails, exceeds the documented limits or is cancelled.
#[cfg(unix)]
pub async fn capture_login_shell_environment(
    shell: &Path,
    inherited: Vec<(OsString, OsString)>,
    cancellation: CancellationToken,
) -> Result<ShellEnvironment, RuntimeError> {
    let inherited = crate::project_shell_environment(inherited);
    let result =
        capture_login_shell_environment_inner(shell, inherited.clone(), cancellation.clone()).await;
    match result {
        Ok(environment) => Ok(environment),
        Err(RuntimeError::LoginShellEnvironment("timed out after 3 seconds")) => {
            if cancellation.is_cancelled() {
                return Err(RuntimeError::LoginShellEnvironment("cancelled"));
            }
            tracing::warn!("login shell environment timed out; using inherited environment");
            shell_environment(inherited)
        }
        Err(error) => Err(error),
    }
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

#[cfg(unix)]
struct StartupProcessGuard {
    process_group: u32,
    reader: tokio::task::AbortHandle,
    armed: bool,
}

#[cfg(unix)]
impl Drop for StartupProcessGuard {
    fn drop(&mut self) {
        if self.armed {
            kill_group_best_effort(self.process_group, libc::SIGKILL);
            self.reader.abort();
        }
    }
}

#[cfg(unix)]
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
        .args(["-l", "-c", &script])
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
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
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
            return Err(RuntimeError::LoginShellEnvironment("timed out after 3 seconds"));
        }
    };
    if process_group_exists(group) {
        kill_group_best_effort(group, libc::SIGKILL);
    }
    let output = tokio::select! {
        output = &mut reader => output.map_err(|_| RuntimeError::LoginShellEnvironment("output unavailable"))?
            .map_err(|_| RuntimeError::LoginShellEnvironment("output unavailable"))?,
        () = cancellation.cancelled() => return Err(RuntimeError::LoginShellEnvironment("cancelled")),
        () = tokio::time::sleep_until(deadline) => return Err(RuntimeError::LoginShellEnvironment("timed out after 3 seconds")),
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

#[cfg(not(unix))]
pub async fn capture_login_shell_environment(
    _shell: &Path,
    _inherited: Vec<(OsString, OsString)>,
    cancellation: CancellationToken,
) -> Result<ShellEnvironment, RuntimeError> {
    if cancellation.is_cancelled() {
        return Err(RuntimeError::LoginShellEnvironment("cancelled"));
    }
    Err(RuntimeError::UnsupportedPlatform(
        "login-shell environment capture",
    ))
}

#[cfg(all(test, not(unix)))]
mod unsupported_platform_tests {
    use super::*;

    #[tokio::test]
    async fn unsupported_login_capture_does_not_run_a_shell_or_fake_an_environment() {
        let root = tempfile::tempdir().unwrap();
        let shell = root.path().join("HULL_WINDOWS_SHELL_MUST_NOT_RUN");
        assert!(matches!(
            capture_login_shell_environment(&shell, Vec::new(), CancellationToken::new()).await,
            Err(RuntimeError::UnsupportedPlatform("login-shell environment capture"))
        ));
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert!(matches!(
            capture_login_shell_environment(&shell, Vec::new(), cancelled).await,
            Err(RuntimeError::LoginShellEnvironment("cancelled"))
        ));
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }
}
