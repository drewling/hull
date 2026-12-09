//! Provider credentials in one `credentials.json` under the Hull data directory.
//!
//! Unix uses a 0700 directory and a 0600 file. Windows uses an owner-only directory and file
//! and encrypts its snapshot for the current Windows user with DPAPI. Writes take one
//! cross-process lock and atomically replace the snapshot after re-reading the current file.

use super::oauth_common::OAuthError;
#[cfg(not(windows))]
use serde::{Serialize, de::DeserializeOwned};
#[cfg(unix)]
use serde_json::{Map, Value};
#[cfg(not(windows))]
use std::path::Path;
#[cfg(any(unix, windows))]
use std::path::PathBuf;
#[cfg(unix)]
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write as _},
    os::unix::{
        fs::{DirBuilderExt as _, OpenOptionsExt as _},
        io::AsRawFd as _,
    },
};

#[cfg(windows)]
mod windows;

#[cfg(unix)]
const FILE_NAME: &str = "credentials.json";
#[cfg(unix)]
const LOCK_NAME: &str = "credentials.lock";

/// One namespace of the credential file. Each account holds one JSON value.
#[derive(Clone)]
pub(super) struct CredentialFile {
    #[cfg(any(unix, windows))]
    directory: PathBuf,
    #[cfg(any(unix, windows))]
    namespace: &'static str,
}

#[cfg(unix)]
impl CredentialFile {
    pub(super) fn new(data_dir: &Path, namespace: &'static str) -> Self {
        Self {
            directory: data_dir.to_owned(),
            namespace,
        }
    }

    fn key(&self, account: &str) -> Result<String, OAuthError> {
        if account.trim().is_empty() {
            return Err(OAuthError::Other);
        }
        Ok(format!("{}/{account}", self.namespace))
    }

    fn read(&self) -> io::Result<Map<String, Value>> {
        match fs::read(self.directory.join(FILE_NAME)) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Map::new()),
            Err(error) => Err(error),
        }
    }

    pub(super) fn load<T: DeserializeOwned>(&self, account: &str) -> Result<Option<T>, OAuthError> {
        let key = self.key(account)?;
        self.read()
            .map_err(OAuthError::with_source)?
            .remove(&key)
            .map(|value| serde_json::from_value(value).map_err(OAuthError::with_source))
            .transpose()
    }

    /// Takes the cross-process lock without blocking an async worker. Hold it across a token
    /// refresh so only one process spends a rotating refresh token, and save through it.
    pub(super) async fn lock(&self) -> Result<CredentialLock, OAuthError> {
        let file = self.clone();
        tokio::task::spawn_blocking(move || {
            file.open_lock().map(|guard| CredentialLock {
                file,
                _guard: guard,
            })
        })
        .await
        .map_err(OAuthError::with_source)?
        .map_err(OAuthError::with_source)
    }

    fn open_lock(&self) -> io::Result<File> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.directory)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(self.directory.join(LOCK_NAME))?;
        flock_exclusive(&lock)?;
        Ok(lock)
    }

    pub(super) fn save<T: Serialize>(&self, account: &str, record: &T) -> Result<(), OAuthError> {
        let value = serde_json::to_value(record).map_err(OAuthError::with_source)?;
        self.update(account, Some(value))
    }

    /// Removing an absent account succeeds.
    pub(super) fn remove(&self, account: &str) -> Result<(), OAuthError> {
        self.update(account, None)
    }

    fn update(&self, account: &str, value: Option<Value>) -> Result<(), OAuthError> {
        let key = self.key(account)?;
        let _lock = self.open_lock().map_err(OAuthError::with_source)?;
        self.write(&key, value).map_err(OAuthError::with_source)
    }

    /// Changes one entry and replaces the file. The caller holds the lock.
    fn write(&self, key: &str, value: Option<Value>) -> io::Result<()> {
        let mut entries = self.read()?;
        match value {
            Some(value) => entries.insert(key.to_owned(), value),
            None => entries.remove(key),
        };
        let mut file = tempfile::NamedTempFile::new_in(&self.directory)?;
        file.write_all(&serde_json::to_vec_pretty(&entries).map_err(io::Error::other)?)?;
        file.as_file().sync_all()?;
        file.persist(self.directory.join(FILE_NAME))
            .map_err(|error| error.error)?;
        Ok(())
    }
}

/// The held credential lock. Reads and writes through it never wait on the lock again.
pub(super) struct CredentialLock {
    #[cfg(any(unix, windows))]
    file: CredentialFile,
    #[cfg(unix)]
    _guard: File,
    #[cfg(windows)]
    lock: hull_store::PrivateDataFileLock,
    #[cfg(windows)]
    _guard: hull_store::DataRootGuard,
}

#[cfg(unix)]
impl CredentialLock {
    pub(super) fn save<T: Serialize>(&self, account: &str, record: &T) -> Result<(), OAuthError> {
        let key = self.file.key(account)?;
        let value = serde_json::to_value(record).map_err(OAuthError::with_source)?;
        self.file
            .write(&key, Some(value))
            .map_err(OAuthError::with_source)
    }

    pub(super) fn remove(&self, account: &str) -> Result<(), OAuthError> {
        let key = self.file.key(account)?;
        self.file.write(&key, None).map_err(OAuthError::with_source)
    }
}

#[cfg(unix)]
fn flock_exclusive(file: &File) -> io::Result<()> {
    loop {
        // SAFETY: the descriptor is valid while `file` lives; flock keeps no pointer. The lock
        // releases when the descriptor closes.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::CredentialFile;
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn saved_credentials_are_private_survive_reopening_and_share_one_file() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("hull");
        let keys = CredentialFile::new(&data, "keys");
        let oauth = CredentialFile::new(&data, "oauth");
        keys.save("route", &"synthetic-key").unwrap();
        oauth
            .save("route", &serde_json::json!({"token": "synthetic"}))
            .unwrap();

        let reopened = CredentialFile::new(&data, "keys");
        assert_eq!(
            reopened.load::<String>("route").unwrap().as_deref(),
            Some("synthetic-key")
        );
        let mode =
            |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&data), 0o700);
        assert_eq!(mode(&data.join("credentials.json")), 0o600);

        reopened.remove("route").unwrap();
        reopened.remove("route").unwrap();
        assert!(keys.load::<String>("route").unwrap().is_none());
        assert!(oauth.load::<serde_json::Value>("route").unwrap().is_some());
    }

    #[test]
    fn a_corrupt_file_is_an_error_and_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("credentials.json");
        std::fs::write(&path, "not json").unwrap();
        let keys = CredentialFile::new(dir.path(), "keys");
        assert!(keys.load::<String>("route").is_err());
        assert!(keys.save("route", &"synthetic-key").is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "not json");
    }

    #[test]
    fn concurrent_writers_keep_every_account() {
        let dir = tempfile::tempdir().unwrap();
        let handles: Vec<_> = (0..8)
            .map(|index| {
                let file = CredentialFile::new(dir.path(), "keys");
                std::thread::spawn(move || file.save(&format!("route-{index}"), &index).unwrap())
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        let keys = CredentialFile::new(dir.path(), "keys");
        for index in 0..8 {
            assert_eq!(
                keys.load::<i32>(&format!("route-{index}")).unwrap(),
                Some(index)
            );
        }
    }
}

/// Whether the existing protected provider-credential backend is available on this platform.
#[must_use]
pub(super) const fn credential_storage_supported() -> bool {
    cfg!(any(unix, windows))
}

#[cfg(not(any(unix, windows)))]
impl CredentialFile {
    pub(super) fn new(_data_dir: &Path, _namespace: &'static str) -> Self {
        Self {}
    }

    pub(super) fn load<T: DeserializeOwned>(
        &self,
        _account: &str,
    ) -> Result<Option<T>, OAuthError> {
        Err(OAuthError::UnsupportedPlatform)
    }

    pub(super) async fn lock(&self) -> Result<CredentialLock, OAuthError> {
        Err(OAuthError::UnsupportedPlatform)
    }

    pub(super) fn save<T: Serialize>(&self, _account: &str, _record: &T) -> Result<(), OAuthError> {
        Err(OAuthError::UnsupportedPlatform)
    }

    pub(super) fn remove(&self, _account: &str) -> Result<(), OAuthError> {
        Err(OAuthError::UnsupportedPlatform)
    }
}

#[cfg(not(any(unix, windows)))]
impl CredentialLock {
    pub(super) fn save<T: Serialize>(&self, _account: &str, _record: &T) -> Result<(), OAuthError> {
        Err(OAuthError::UnsupportedPlatform)
    }

    pub(super) fn remove(&self, _account: &str) -> Result<(), OAuthError> {
        Err(OAuthError::UnsupportedPlatform)
    }
}

#[cfg(all(test, not(any(unix, windows))))]
mod unsupported_tests {
    use super::*;

    struct MustNotSerialize;

    impl Serialize for MustNotSerialize {
        fn serialize<S>(&self, _serializer: S) -> Result<S::Ok, S::Error>
        where
            S: serde::Serializer,
        {
            panic!("unsupported credential storage must not serialize secrets")
        }
    }

    #[tokio::test]
    async fn unsupported_backend_leaves_existing_credentials_and_directories_untouched() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("credentials.json");
        std::fs::write(&path, b"synthetic invalid credential file").unwrap();
        let file = CredentialFile::new(directory.path(), "keys");
        assert!(matches!(
            file.load::<String>("synthetic"),
            Err(OAuthError::UnsupportedPlatform)
        ));
        assert!(matches!(
            file.save("synthetic", &MustNotSerialize),
            Err(OAuthError::UnsupportedPlatform)
        ));
        assert!(matches!(
            file.remove("synthetic"),
            Err(OAuthError::UnsupportedPlatform)
        ));
        assert!(matches!(
            file.lock().await,
            Err(OAuthError::UnsupportedPlatform)
        ));

        let lock = CredentialLock {};
        assert!(matches!(
            lock.save("synthetic", &MustNotSerialize),
            Err(OAuthError::UnsupportedPlatform)
        ));
        assert!(matches!(
            lock.remove("synthetic"),
            Err(OAuthError::UnsupportedPlatform)
        ));
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"synthetic invalid credential file"
        );
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);

        let openai = super::super::OpenAiSiwcSessionManager::new(directory.path()).unwrap();
        assert!(matches!(
            openai.begin_sign_in(None).await,
            Err(OAuthError::UnsupportedPlatform)
        ));
        let anthropic = super::super::AnthropicOAuthSessionManager::new(directory.path()).unwrap();
        assert!(matches!(
            anthropic
                .begin_sign_in(crate::CredentialRef::from("synthetic-reference"))
                .await,
            Err(OAuthError::UnsupportedPlatform)
        ));

        let absent = directory.path().join("absent");
        let file = CredentialFile::new(&absent, "keys");
        assert!(matches!(
            file.save("synthetic", &MustNotSerialize),
            Err(OAuthError::UnsupportedPlatform)
        ));
        assert!(!absent.exists());
    }
}
