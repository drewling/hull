//! Cross-process locks for refreshing rotating OAuth credentials.

use std::{
    collections::HashMap,
    fmt::Write as _,
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

use sha2::{Digest, Sha256};
use tokio::sync::Mutex as AsyncMutex;

/// Per-credential in-process refresh lock holding the credential's refresh epoch.
pub(super) type ProfileLock = AsyncMutex<u64>;
static PROFILE_LOCKS: OnceLock<Mutex<HashMap<String, Arc<ProfileLock>>>> = OnceLock::new();

/// Returns the process-wide lock for one credential key, creating it on first use.
pub(super) fn profile_lock(key: &str) -> Arc<ProfileLock> {
    let mut locks = PROFILE_LOCKS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Arc::clone(
        locks
            .entry(key.to_owned())
            .or_insert_with(|| Arc::new(AsyncMutex::new(0))),
    )
}

/// An exclusive lock file held until this value is dropped.
pub(super) struct OAuthFileLock {
    _file: File,
}

impl OAuthFileLock {
    /// Acquires a per-provider, per-credential advisory lock without blocking an async worker.
    pub(super) async fn acquire(
        lock_root: &Path,
        provider: &'static str,
        credential_ref: &str,
    ) -> io::Result<Self> {
        let lock_path = lock_path(lock_root, provider, credential_ref);
        tokio::task::spawn_blocking(move || acquire_blocking(&lock_path))
            .await
            .map_err(io::Error::other)?
    }
}

fn lock_path(lock_root: &Path, provider: &str, credential_ref: &str) -> PathBuf {
    let digest = Sha256::digest(credential_ref.as_bytes());
    let mut filename = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(&mut filename, "{byte:02x}");
    }
    lock_root.join(provider).join(format!("{filename}.lock"))
}

#[cfg(unix)]
fn acquire_blocking(path: &Path) -> io::Result<OAuthFileLock> {
    use std::os::unix::{fs::OpenOptionsExt, io::AsRawFd};

    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "lock path has no parent"))?;
    fs::create_dir_all(parent)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(path)?;
    loop {
        // SAFETY: the descriptor is valid for the lifetime of `file`; flock only changes its
        // advisory lock state and does not retain the pointer.
        let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
        if result == 0 {
            return Ok(OAuthFileLock { _file: file });
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

#[cfg(not(unix))]
fn acquire_blocking(_path: &Path) -> io::Result<OAuthFileLock> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "OAuth refresh file locks require a Unix platform",
    ))
}

/// Resolves the normal Hull application data directory for managers created outside Runtime.
pub(super) fn default_lock_root() -> io::Result<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let home = absolute_home(std::env::var_os("HOME"))?;
        Ok(PathBuf::from(home).join("Library/Application Support/Hull/oauth-refresh-locks"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        unix_lock_root(std::env::var_os("XDG_DATA_HOME"), std::env::var_os("HOME"))
    }
    #[cfg(not(unix))]
    {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "OAuth refresh file locks require a Unix platform",
        ))
    }
}

#[cfg(any(all(unix, not(target_os = "macos")), all(test, target_os = "macos")))]
fn unix_lock_root(
    xdg_data_home: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> io::Result<PathBuf> {
    if let Some(data_dir) = xdg_data_home
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return Ok(data_dir.join("hull/oauth-refresh-locks"));
    }
    let home = absolute_home(home)?;
    Ok(PathBuf::from(home).join(".local/share/hull/oauth-refresh-locks"))
}

#[cfg(unix)]
fn absolute_home(home: Option<std::ffi::OsString>) -> io::Result<std::ffi::OsString> {
    let home = home
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "home directory is unavailable"))?;
    if !Path::new(&home).is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "home directory is unavailable",
        ));
    }
    Ok(home)
}

#[cfg(test)]
mod tests {
    use super::OAuthFileLock;
    use tempfile::tempdir;

    #[cfg(unix)]
    #[test]
    fn lock_root_ignores_non_absolute_xdg_data_home() {
        use std::{ffi::OsString, path::PathBuf};

        let home = Some(OsString::from("/home/hull"));
        let expected_home = PathBuf::from("/home/hull/.local/share/hull/oauth-refresh-locks");

        for invalid_xdg in [
            None,
            Some(OsString::from("relative/data")),
            Some(OsString::new()),
        ] {
            assert_eq!(
                super::unix_lock_root(invalid_xdg, home.clone()).expect("HOME fallback"),
                expected_home
            );
        }

        for invalid_home in [Some(OsString::new()), Some(OsString::from("relative/home"))] {
            let error = super::unix_lock_root(Some(OsString::from("relative/data")), invalid_home)
                .expect_err("invalid HOME must not create a working-directory-relative lock root");
            assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
            assert_eq!(error.to_string(), "home directory is unavailable");
        }

        assert_eq!(
            super::unix_lock_root(Some(OsString::from("/var/lib/hull")), None)
                .expect("absolute XDG path does not require HOME"),
            PathBuf::from("/var/lib/hull/hull/oauth-refresh-locks")
        );
        let error = super::unix_lock_root(Some(OsString::from("relative/data")), None)
            .expect_err("missing HOME keeps the existing error");
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        assert_eq!(error.to_string(), "home directory is unavailable");
    }

    #[tokio::test]
    async fn separate_descriptors_serialize_on_the_same_credential_lock() {
        let root = tempdir().expect("temporary lock root");
        let first = OAuthFileLock::acquire(root.path(), "openai", "profile-a")
            .await
            .expect("first process lock");
        let probe = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(super::lock_path(root.path(), "openai", "profile-a"))
            .expect("open second lock descriptor");
        assert!(
            matches!(probe.try_lock(), Err(std::fs::TryLockError::WouldBlock)),
            "second lock waits while first is held"
        );
        let second = OAuthFileLock::acquire(root.path(), "openai", "profile-a");
        tokio::pin!(second);
        assert!(futures_util::poll!(&mut second).is_pending());
        drop(first);
        second.await.expect("second lock acquired");
    }

    #[test]
    fn lock_file_name_does_not_disclose_credential_reference() {
        let root = tempdir().expect("temporary lock root");
        let path = super::lock_path(root.path(), "anthropic", "private-account-name");
        assert!(!path.to_string_lossy().contains("private-account-name"));
        assert_eq!(
            path.extension().and_then(|value| value.to_str()),
            Some("lock")
        );
    }
}
