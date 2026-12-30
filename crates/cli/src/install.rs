//! Installs the `hull` command from the app bundle onto the user's PATH.

use super::CliError;
use std::{
    env,
    ffi::OsString,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};
#[cfg(unix)]
use std::{os::unix::fs::symlink, process::Stdio, time::Duration};
#[cfg(unix)]
use tokio::process::Command;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::install_to_directory;

#[cfg(unix)]
const LOGIN_PATH_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(unix)]
const CLI_NAME: &str = "hull";
#[cfg(windows)]
const CLI_NAME: &str = "hull.exe";

/// Where the command was installed and whether new terminals will find it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CliInstall {
    pub path: PathBuf,
    pub on_path: bool,
}

/// Installs the bundled CLI to the user's command directory.
///
/// Unix links the bundled CLI in `~/.local/bin`. Windows copies it to `%LOCALAPPDATA%\Hull\bin`.
/// `on_path` reports whether the installation directory is on the platform's shell PATH.
///
/// # Errors
/// Returns an error if the bundled command is missing, its destination is unavailable, or an
/// incompatible entry occupies it.
pub async fn install_cli(bundle_cli: &Path) -> Result<CliInstall, CliError> {
    let bin_dir = bin_dir()?;
    let source = bundle_cli.to_path_buf();
    let target_dir = bin_dir.clone();
    let path = tokio::task::spawn_blocking(move || install_to_directory(&source, &target_dir))
        .await
        .map_err(|_| CliError("install the hull command: blocking worker failed".into()))??;
    let on_path = on_login_path(&bin_dir).await;
    Ok(CliInstall { path, on_path })
}

/// The install [`install_cli`] left, when it still matches `bundle_cli`.
pub async fn installed_cli(bundle_cli: &Path) -> Option<CliInstall> {
    let bin_dir = bin_dir().ok()?;
    #[cfg(unix)]
    if !links_to(&bin_dir, bundle_cli) {
        return None;
    }
    #[cfg(windows)]
    {
        let source = bundle_cli.to_path_buf();
        let target = bin_dir.join(CLI_NAME);
        if !tokio::task::spawn_blocking(move || windows::target_matches_source(&source, &target))
            .await
            .ok()?
            .ok()?
        {
            return None;
        }
    }
    Some(CliInstall {
        path: bin_dir.join(CLI_NAME),
        on_path: on_login_path(&bin_dir).await,
    })
}

#[cfg(unix)]
fn bin_dir() -> Result<PathBuf, CliError> {
    let home = env::var_os("HOME").ok_or_else(|| CliError("HOME is not set".into()))?;
    Ok(PathBuf::from(home).join(".local/bin"))
}

#[cfg(windows)]
fn bin_dir() -> Result<PathBuf, CliError> {
    Ok(super::default_data_dir()?.join("bin"))
}

#[cfg(unix)]
fn links_to(bin_dir: &Path, source: &Path) -> bool {
    std::fs::read_link(bin_dir.join(CLI_NAME)).is_ok_and(|target| target == source)
}

// A probe that fails or times out says nothing about PATH, so it does not ask the user to fix it.
async fn on_login_path(bin_dir: &Path) -> bool {
    login_path().await.is_none_or(|login_path| {
        env::split_paths(&login_path).any(|entry| path_matches(&entry, bin_dir))
    })
}

#[cfg(unix)]
fn path_matches(entry: &Path, bin_dir: &Path) -> bool {
    entry == bin_dir
}

#[cfg(windows)]
fn path_matches(entry: &Path, bin_dir: &Path) -> bool {
    entry.as_os_str().eq_ignore_ascii_case(bin_dir.as_os_str())
}

#[cfg(unix)]
fn install_to_directory(source: &Path, bin_dir: &Path) -> Result<PathBuf, CliError> {
    if !source.is_file() {
        return Err(CliError(
            "the hull command is missing from the app bundle".into(),
        ));
    }
    fs::create_dir_all(bin_dir)
        .map_err(|error| CliError(format!("create {}: {error}", bin_dir.display())))?;
    let target = bin_dir.join(CLI_NAME);
    match fs::symlink_metadata(&target) {
        Ok(metadata) if metadata.is_symlink() => fs::remove_file(&target)
            .map_err(|error| CliError(format!("replace {}: {error}", target.display())))?,
        Ok(_) => {
            return Err(CliError(format!(
                "{} exists and is not a symlink; remove it to install the hull command",
                target.display()
            )));
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(CliError(format!("inspect {}: {error}", target.display()))),
    }
    symlink(source, &target)
        .map_err(|error| CliError(format!("link {}: {error}", target.display())))?;
    Ok(target)
}

// Interactive login, as a new terminal window starts, so PATH from .zshrc counts.
#[cfg(unix)]
async fn login_path() -> Option<OsString> {
    const MARKER: &str = "HULL_LOGIN_PATH";
    let shell = env::var_os("SHELL")?;
    let output = tokio::time::timeout(
        LOGIN_PATH_TIMEOUT,
        Command::new(shell)
            .args([
                "-l",
                "-i",
                "-c",
                &format!("printf '{MARKER}%s{MARKER}' \"$PATH\""),
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let (_, rest) = text.split_once(MARKER)?;
    let (path, _) = rest.split_once(MARKER)?;
    Some(OsString::from(path))
}

#[cfg(windows)]
async fn login_path() -> Option<OsString> {
    env::var_os("PATH")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn install_replaces_a_symlink_and_never_a_regular_file() {
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        fs::write(&first, "").unwrap();
        fs::write(&second, "").unwrap();
        let bin_dir = directory.path().join("home/.local/bin");

        let target = install_to_directory(&first, &bin_dir).unwrap();
        assert_eq!(target, bin_dir.join("hull"));
        install_to_directory(&second, &bin_dir).unwrap();
        assert_eq!(fs::read_link(&target).unwrap(), second);
        assert!(links_to(&bin_dir, &second));
        // Another copy's link still needs installing from this one.
        assert!(!links_to(&bin_dir, &first));

        fs::remove_file(&target).unwrap();
        fs::write(&target, "mine").unwrap();
        assert!(install_to_directory(&first, &bin_dir).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "mine");
    }
}
