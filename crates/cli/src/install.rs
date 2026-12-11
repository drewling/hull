//! Installs the `hull` command from the app bundle onto the user's PATH.

use super::CliError;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::{
    env,
    ffi::OsString,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};
#[cfg(windows)]
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
};
#[cfg(unix)]
use std::{process::Stdio, time::Duration};
#[cfg(unix)]
use tokio::process::Command;

#[cfg(unix)]
const LOGIN_PATH_TIMEOUT: Duration = Duration::from_secs(10);

/// Where the command was installed and whether new terminals will find it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CliInstall {
    pub path: PathBuf,
    pub on_path: bool,
}

/// Installs the bundled command into the current user's command directory.
///
/// On Unix, `bundle_cli` is linked into `~/.local/bin/hull`. On Windows, a complete `hull.exe`
/// copy is published into `%LOCALAPPDATA%\Hull\bin` without replacing an existing entry.
///
/// # Errors
/// Returns an error when the bundled command is missing, the folder cannot be created, or an
/// incompatible entry already occupies the install destination.
pub async fn install_cli(bundle_cli: &Path) -> Result<CliInstall, CliError> {
    #[cfg(unix)]
    let bin_dir = {
        let home =
            home_directory().ok_or_else(|| CliError("user home directory is not set".into()))?;
        PathBuf::from(home).join(".local/bin")
    };
    #[cfg(windows)]
    let bin_dir = super::default_data_dir()?.join("bin");
    let source = bundle_cli.to_path_buf();
    let target_dir = bin_dir.clone();
    let path = tokio::task::spawn_blocking(move || install_to_directory(&source, &target_dir))
        .await
        .map_err(|_| CliError("install the hull command: blocking worker failed".into()))??;
    // A probe that fails or times out says nothing about PATH, so it does not ask the user to fix it.
    let on_path = login_path().await.is_none_or(|login_path| {
        env::split_paths(&login_path).any(|entry| {
            if cfg!(windows) {
                entry.as_os_str().eq_ignore_ascii_case(bin_dir.as_os_str())
            } else {
                entry == bin_dir
            }
        })
    });
    Ok(CliInstall { path, on_path })
}

#[cfg(unix)]
fn home_directory() -> Option<OsString> {
    env::var_os("HOME")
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
    let target = bin_dir.join("hull");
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

#[cfg(windows)]
fn install_to_directory(source: &Path, bin_dir: &Path) -> Result<PathBuf, CliError> {
    let source_metadata = fs::symlink_metadata(source)
        .map_err(|error| CliError(format!("inspect bundled CLI {}: {error}", source.display())))?;
    if !source_metadata.file_type().is_file() {
        return Err(CliError(format!(
            "bundled CLI {} is not a regular file",
            source.display()
        )));
    }
    fs::create_dir_all(bin_dir)
        .map_err(|error| CliError(format!("create {}: {error}", bin_dir.display())))?;
    let target = bin_dir.join("hull.exe");
    if target_matches_source(source, &target)? {
        return Ok(target);
    }

    let mut input = File::open(source)
        .map_err(|error| CliError(format!("open bundled CLI {}: {error}", source.display())))?;
    let mut temporary = tempfile::NamedTempFile::new_in(bin_dir).map_err(|error| {
        CliError(format!(
            "create temporary CLI in {}: {error}",
            bin_dir.display()
        ))
    })?;
    let copied = io::copy(&mut input, temporary.as_file_mut())
        .map_err(|error| CliError(format!("copy bundled CLI: {error}")))?;
    temporary
        .as_file_mut()
        .flush()
        .and_then(|()| temporary.as_file().sync_all())
        .map_err(|error| CliError(format!("flush staged CLI: {error}")))?;
    if copied != source_metadata.len() {
        return Err(CliError(
            "the bundled CLI changed while it was copied".into(),
        ));
    }
    input
        .seek(SeekFrom::Start(0))
        .map_err(|error| CliError(format!("verify bundled CLI: {error}")))?;
    temporary
        .as_file_mut()
        .seek(SeekFrom::Start(0))
        .map_err(|error| CliError(format!("verify staged CLI: {error}")))?;
    if !same_file_contents(&mut input, temporary.as_file_mut())
        .map_err(|error| CliError(format!("verify staged CLI: {error}")))?
    {
        return Err(CliError(
            "the staged CLI does not match the bundled command".into(),
        ));
    }

    match temporary.persist_noclobber(&target) {
        Ok(_) => Ok(target),
        Err(error) => {
            if target_matches_source(source, &target)? {
                return Ok(target);
            }
            Err(CliError(format!(
                "publish {}: {}",
                target.display(),
                error.error
            )))
        }
    }
}

#[cfg(windows)]
fn target_matches_source(source: &Path, target: &Path) -> Result<bool, CliError> {
    match fs::symlink_metadata(target) {
        Ok(metadata) if metadata.file_type().is_file() => {
            let mut source_file = File::open(source).map_err(|error| {
                CliError(format!("open bundled CLI {}: {error}", source.display()))
            })?;
            let mut target_file = File::open(target)
                .map_err(|error| CliError(format!("read {}: {error}", target.display())))?;
            let same = same_file_contents(&mut source_file, &mut target_file)
                .map_err(|error| CliError(format!("compare {}: {error}", target.display())))?;
            if same {
                Ok(true)
            } else {
                Err(existing_entry_error(target))
            }
        }
        Ok(_) => Err(existing_entry_error(target)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(CliError(format!("inspect {}: {error}", target.display()))),
    }
}

#[cfg(windows)]
fn existing_entry_error(target: &Path) -> CliError {
    CliError(format!(
        "{} already exists and differs from the bundled CLI. Move it before installing Hull.",
        target.display()
    ))
}

#[cfg(windows)]
fn same_file_contents(left: &mut File, right: &mut File) -> io::Result<bool> {
    let mut left_buffer = [0u8; 32 * 1024];
    let mut right_buffer = [0u8; 32 * 1024];
    loop {
        let left_read = left.read(&mut left_buffer)?;
        let right_read = right.read(&mut right_buffer)?;
        if left_read != right_read || left_buffer[..left_read] != right_buffer[..right_read] {
            return Ok(false);
        }
        if left_read == 0 {
            return Ok(true);
        }
    }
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

        fs::remove_file(&target).unwrap();
        fs::write(&target, "mine").unwrap();
        assert!(install_to_directory(&first, &bin_dir).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "mine");
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn install_copies_complete_executable_and_is_idempotent() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("bundled-hull.exe");
        let bin_dir = directory.path().join("Hull/bin");
        let contents = (0..256 * 1024)
            .map(|index| (index % 251) as u8)
            .collect::<Vec<_>>();
        fs::write(&source, &contents).unwrap();

        let target = install_to_directory(&source, &bin_dir).unwrap();
        assert_eq!(target, bin_dir.join("hull.exe"));
        assert_eq!(fs::read(&target).unwrap(), contents);
        assert_eq!(install_to_directory(&source, &bin_dir).unwrap(), target);
    }

    #[test]
    fn install_reports_a_differing_existing_file_without_replacing_it() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("bundled-hull.exe");
        let bin_dir = directory.path().join("Hull/bin");
        fs::create_dir_all(&bin_dir).unwrap();
        fs::write(&source, b"bundled executable").unwrap();
        let target = bin_dir.join("hull.exe");
        fs::write(&target, b"user executable").unwrap();

        let error = install_to_directory(&source, &bin_dir).unwrap_err();
        assert!(error.to_string().contains("already exists and differs"));
        assert_eq!(fs::read(&target).unwrap(), b"user executable");
    }
}
