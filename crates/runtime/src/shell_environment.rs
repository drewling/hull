//! Captured login-shell environment shared by user process launches.

use crate::RuntimeError;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};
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
/// post-startup marker is ignored. No captured values are logged or included in errors.
///
/// # Errors
/// Returns an error if the shell is invalid, fails, exceeds the documented limits or is cancelled.
pub async fn capture_login_shell_environment(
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
    let bytes = crate::bounded_process::capture_login_output(
        shell.to_path_buf(),
        script,
        crate::project_shell_environment(inherited),
        cancellation,
    )
    .await?;
    let entries = parse_login_output(&bytes, start.as_bytes(), end.as_bytes())?;
    let values = crate::project_shell_environment(entries);
    let user_root = values
        .iter()
        .find(|(key, _)| key == "HOME")
        .map(|(_, value)| PathBuf::from(value));
    if user_root.as_ref().is_some_and(|home| !home.is_absolute()) {
        return Err(RuntimeError::LoginShellEnvironment("HOME must be absolute"));
    }
    Ok(ShellEnvironment { values, user_root })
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
