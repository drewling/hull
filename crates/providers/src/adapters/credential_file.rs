//! Provider credentials in one `credentials.json` under the Hull data directory.
//!
//! The directory is 0700 and the file 0600. Writes take one cross-process lock, re-read the
//! file, change one entry and replace the file atomically, so the app and the CLI never lose
//! each other's rotated tokens. Reads always see the file as it is now.

use super::oauth_common::OAuthError;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};
#[cfg(unix)]
use std::os::unix::{
    fs::{DirBuilderExt as _, OpenOptionsExt as _},
    io::AsRawFd as _,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write as _},
    path::{Path, PathBuf},
};

#[cfg(windows)]
use hull_dpapi::Purpose;

const FILE_NAME: &str = "credentials.json";
const LOCK_NAME: &str = "credentials.lock";

/// One namespace of the credential file. Each account holds one JSON value.
#[derive(Clone)]
pub(super) struct CredentialFile {
    directory: PathBuf,
    namespace: &'static str,
}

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
            Ok(bytes) => {
                #[cfg(windows)]
                {
                    let mut plaintext = hull_dpapi::unprotect_current_user(
                        Purpose::ProviderCredentialSnapshot,
                        &bytes,
                        1_048_576,
                    )?;
                    let parsed = serde_json::from_slice(&plaintext).map_err(io::Error::other);
                    plaintext.fill(0);
                    parsed
                }
                #[cfg(unix)]
                {
                    serde_json::from_slice(&bytes).map_err(io::Error::other)
                }
            }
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
        #[cfg(unix)]
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.directory)?;
        #[cfg(windows)]
        fs::create_dir_all(&self.directory)?;
        #[cfg(unix)]
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(self.directory.join(LOCK_NAME))?;
        #[cfg(windows)]
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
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
        let plaintext = serde_json::to_vec_pretty(&entries).map_err(io::Error::other)?;
        #[cfg(windows)]
        let bytes = {
            let mut plaintext = plaintext;
            let result =
                hull_dpapi::protect_current_user(Purpose::ProviderCredentialSnapshot, &plaintext);
            plaintext.fill(0);
            result?
        };
        #[cfg(unix)]
        let bytes = plaintext;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(self.directory.join(FILE_NAME))
            .map_err(|error| error.error)?;
        Ok(())
    }
}

/// The held credential lock. Reads and writes through it never wait on the lock again.
pub(super) struct CredentialLock {
    file: CredentialFile,
    _guard: File,
}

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

#[cfg(windows)]
fn flock_exclusive(file: &File) -> io::Result<()> {
    file.lock()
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

#[cfg(test)]
mod tests {
    use super::CredentialFile;
    #[cfg(unix)]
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
        #[cfg(unix)]
        let mode =
            |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        #[cfg(unix)]
        assert_eq!(mode(&data), 0o700);
        #[cfg(unix)]
        assert_eq!(mode(&data.join("credentials.json")), 0o600);
        #[cfg(windows)]
        assert!(
            !std::fs::read(data.join("credentials.json"))
                .unwrap()
                .windows(b"synthetic-key".len())
                .any(|part| part == b"synthetic-key")
        );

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
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not json");

        // Retrying cannot repair a saved record, so it is not a connection problem.
        std::fs::write(&path, r#"{"keys/route": 1}"#).unwrap();
        let unreadable = keys.load::<String>("route").unwrap_err();
        assert!(unreadable.temporary_provider_error().is_none());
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
