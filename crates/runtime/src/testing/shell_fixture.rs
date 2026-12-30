//! Native shell commands with an isolated fixture home.
use std::path::Path;

/// Captures the native shell with a scratch profile.
///
/// # Errors
/// Returns the shell capture failure when the fixture cannot run.
pub async fn environment(home: &Path) -> Result<crate::ShellEnvironment, crate::RuntimeError> {
    let mut vars = vec![(
        command("HOME", "USERPROFILE").into(),
        home.as_os_str().to_owned(),
    )];
    for key in ["PATH", "SystemRoot", "ComSpec", "PATHEXT", "TEMP", "TMP"] {
        if let Some(value) = std::env::var_os(key) {
            vars.push((key.into(), value));
        }
    }
    crate::capture_login_shell_environment(
        Path::new(command("/bin/sh", "cmd.exe")),
        vars,
        tokio_util::sync::CancellationToken::new(),
    )
    .await
}

pub const PYTHON: &str = if cfg!(windows) {
    "python.exe"
} else {
    "python3"
};

#[must_use]
pub fn command<'a>(sh: &'a str, powershell: &'a str) -> &'a str {
    if cfg!(windows) { powershell } else { sh }
}

#[must_use]
pub fn emit(json: impl std::fmt::Display) -> String {
    let json = json.to_string().replace('\'', command("'\\''", "''"));
    if cfg!(windows) {
        format!("[Console]::Write('{json}')")
    } else {
        format!("printf '%s' '{json}'")
    }
}
