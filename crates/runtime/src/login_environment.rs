//! The user's login-shell environment. A Finder-launched app inherits none of the user's shell
//! setup (Homebrew, volta, `~/.cargo/bin`), so the environment is captured once from a login shell.

use std::{
    ffi::OsString,
    io::Read,
    os::unix::ffi::OsStringExt,
    path::Path,
    process::{Command, Stdio},
    sync::OnceLock,
    time::{Duration, Instant},
};

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(5);

static LOGIN_ENVIRONMENT: OnceLock<Vec<(OsString, OsString)>> = OnceLock::new();

/// The environment of the user's login shell, or this process's own when the shell cannot be
/// read. Values may be secrets: never log them.
///
/// A process started from a terminal already has that shell's environment (`TERM` is set), and
/// reading a login shell costs seconds, so the capture only runs for Finder and launchd starts.
pub(crate) fn login_environment() -> &'static [(OsString, OsString)] {
    LOGIN_ENVIRONMENT.get_or_init(|| {
        if std::env::var_os("TERM").is_some() {
            return std::env::vars_os().collect();
        }
        let shell = std::env::var_os("SHELL").unwrap_or_else(|| OsString::from("/bin/zsh"));
        capture_from_shell(Path::new(&shell)).unwrap_or_else(|| std::env::vars_os().collect())
    })
}

fn capture_from_shell(shell: &Path) -> Option<Vec<(OsString, OsString)>> {
    let mut child = Command::new(shell)
        .args(["-l", "-i", "-c", "env -0"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).map(|_| bytes)
    });
    let deadline = Instant::now() + CAPTURE_TIMEOUT;
    let status = loop {
        if let Some(status) = child.try_wait().ok()? {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill().ok()?;
            child.wait().ok()?;
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let bytes = reader.join().ok()?.ok()?;
    let environment = parse_environment(bytes);
    (status.success() && !environment.is_empty()).then_some(environment)
}

/// Shell startup files can print text before `env` runs; entries without a valid name are dropped.
fn parse_environment(bytes: Vec<u8>) -> Vec<(OsString, OsString)> {
    bytes
        .split(|byte| *byte == 0)
        .filter_map(|entry| {
            let separator = entry.iter().position(|byte| *byte == b'=')?;
            let (name, value) = (&entry[..separator], &entry[separator + 1..]);
            let valid = !name.is_empty()
                && name
                    .iter()
                    .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_');
            valid.then(|| {
                (
                    OsString::from_vec(name.to_vec()),
                    OsString::from_vec(value.to_vec()),
                )
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::capture_from_shell;
    use std::{ffi::OsString, fs, os::unix::fs::PermissionsExt};

    #[test]
    fn capture_reads_the_login_shell_environment_and_drops_startup_noise() {
        let directory = tempfile::tempdir().unwrap();
        let shell = directory.path().join("fake-shell");
        fs::write(
            &shell,
            "#!/bin/sh\nprintf 'banner text\\nPATH=/opt/fixture/bin:/usr/bin\\0HULL_FIXTURE=1\\0'\n",
        )
        .unwrap();
        fs::set_permissions(&shell, fs::Permissions::from_mode(0o755)).unwrap();

        let environment = capture_from_shell(&shell).unwrap();

        assert!(environment.contains(&(OsString::from("HULL_FIXTURE"), OsString::from("1"))));
        assert!(!environment.iter().any(|(name, _)| name == "PATH"));
    }
}
