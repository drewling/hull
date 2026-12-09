use super::{CredentialFile, CredentialLock, OAuthError};
use hull_dpapi::{MAX_ENVELOPE_BYTES, Purpose, protect_current_user, unprotect_current_user};
use hull_store::{PrivateDataFile, PrivateDataFileSnapshot, prepare_data_root};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};
use std::{fs, io, path::Path};
use zeroize::Zeroizing;

const PURPOSE: Purpose = Purpose::ProviderCredentialSnapshot;
const MAX_PLAINTEXT_BYTES: usize = 1_048_576;
const FILE_NAME: &str = "credentials.json";
const LOCK_NAME: &str = "credentials.lock";

impl CredentialFile {
    pub(in crate::adapters) fn new(data_dir: &Path, namespace: &'static str) -> Self {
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

    pub(in crate::adapters) fn load<T: DeserializeOwned>(
        &self,
        account: &str,
    ) -> Result<Option<T>, OAuthError> {
        let key = self.key(account)?;
        match fs::symlink_metadata(&self.directory) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(OAuthError::with_source(error)),
            Ok(_) => {}
        }
        let root = prepare_data_root(&self.directory).map_err(OAuthError::with_source)?;
        let directory = root
            .try_clone_directory()
            .map_err(OAuthError::with_source)?;
        let file = PrivateDataFile::new(&directory, FILE_NAME).map_err(OAuthError::with_source)?;
        let snapshot = file
            .load(MAX_ENVELOPE_BYTES)
            .map_err(OAuthError::with_source)?;
        decode(&snapshot)
            .map_err(OAuthError::with_source)?
            .remove(&key)
            .map(|value| serde_json::from_value(value).map_err(|_| OAuthError::Other))
            .transpose()
    }

    pub(in crate::adapters) async fn lock(&self) -> Result<CredentialLock, OAuthError> {
        let file = self.clone();
        tokio::task::spawn_blocking(move || file.open_lock())
            .await
            .map_err(OAuthError::with_source)?
    }

    fn open_lock(&self) -> Result<CredentialLock, OAuthError> {
        let root = prepare_data_root(&self.directory).map_err(OAuthError::with_source)?;
        let directory = root
            .try_clone_directory()
            .map_err(OAuthError::with_source)?;
        let file = PrivateDataFile::new(&directory, FILE_NAME).map_err(OAuthError::with_source)?;
        let lock = file.lock(LOCK_NAME).map_err(OAuthError::with_source)?;
        Ok(CredentialLock {
            file: self.clone(),
            lock,
            _guard: root,
        })
    }

    pub(in crate::adapters) fn save<T: Serialize>(
        &self,
        account: &str,
        record: &T,
    ) -> Result<(), OAuthError> {
        self.open_lock()?.save(account, record)
    }

    pub(in crate::adapters) fn remove(&self, account: &str) -> Result<(), OAuthError> {
        self.open_lock()?.remove(account)
    }
}

impl CredentialLock {
    pub(in crate::adapters) fn save<T: Serialize>(
        &self,
        account: &str,
        record: &T,
    ) -> Result<(), OAuthError> {
        let key = self.file.key(account)?;
        let value = serde_json::to_value(record).map_err(|_| OAuthError::Other)?;
        self.update(key, Some(value))
            .map_err(OAuthError::with_source)
    }

    pub(in crate::adapters) fn remove(&self, account: &str) -> Result<(), OAuthError> {
        let key = self.file.key(account)?;
        self.update(key, None).map_err(OAuthError::with_source)
    }

    fn update(&self, key: String, value: Option<Value>) -> io::Result<()> {
        let snapshot = self.lock.snapshot(MAX_ENVELOPE_BYTES)?;
        let mut entries = decode(&snapshot)?;
        match value {
            Some(value) => {
                entries.insert(key, value);
            }
            None if entries.remove(&key).is_none() => return Ok(()),
            None => {}
        }
        let mut encoded = Zeroizing::new(Vec::new());
        serde_json::to_writer(&mut *encoded, &entries).map_err(|_| invalid_snapshot())?;
        let ciphertext = protect_current_user(PURPOSE, &encoded)?;
        self.lock.replace(&snapshot, &ciphertext)
    }
}

fn decode(snapshot: &PrivateDataFileSnapshot) -> io::Result<Map<String, Value>> {
    let Some(envelope) = snapshot.bytes() else {
        return Ok(Map::new());
    };
    let plaintext = unprotect_current_user(PURPOSE, envelope, MAX_PLAINTEXT_BYTES)?;
    serde_json::from_slice(&plaintext).map_err(|_| invalid_snapshot())
}

fn invalid_snapshot() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "provider credential snapshot is invalid",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn windows_credentials_are_encrypted_and_reopen_across_namespaces() {
        let directory = tempfile::tempdir().unwrap();
        let data = directory.path().join("private");
        let keys = CredentialFile::new(&data, "keys");
        let oauth = CredentialFile::new(&data, "oauth");
        assert_eq!(keys.load::<String>("fixture").unwrap(), None);
        assert!(!data.exists());

        let lock = oauth.lock().await.unwrap();
        lock.save("fixture", &"synthetic-refresh-token").unwrap();
        drop(lock);
        keys.save("fixture", &"synthetic-provider-key").unwrap();
        let readback = fs::read(data.join(FILE_NAME)).unwrap();
        assert!(readback.starts_with(b"HULLDPAP"));
        assert!(
            !readback
                .windows(b"synthetic".len())
                .any(|part| part == b"synthetic")
        );
        let reopened = CredentialFile::new(&data, "keys");
        assert_eq!(
            reopened.load::<String>("fixture").unwrap().as_deref(),
            Some("synthetic-provider-key")
        );
        assert_eq!(
            oauth.load::<String>("fixture").unwrap().as_deref(),
            Some("synthetic-refresh-token")
        );
        reopened.remove("fixture").unwrap();
        assert_eq!(keys.load::<String>("fixture").unwrap(), None);
        assert!(oauth.load::<String>("fixture").unwrap().is_some());
    }

    #[test]
    fn windows_legacy_plaintext_is_refused_and_preserved() {
        let directory = tempfile::tempdir().unwrap();
        let data = directory.path().join("private");
        let root = prepare_data_root(&data).unwrap();
        let file = PrivateDataFile::new(&root.try_clone_directory().unwrap(), FILE_NAME).unwrap();
        let lock = file.lock(LOCK_NAME).unwrap();
        let snapshot = lock.snapshot(MAX_ENVELOPE_BYTES).unwrap();
        let original = br#"{"keys/fixture":"synthetic-legacy-key"}"#;
        lock.replace(&snapshot, original).unwrap();
        drop(lock);

        let keys = CredentialFile::new(&data, "keys");
        assert!(keys.load::<String>("fixture").is_err());
        assert!(keys.save("fixture", &"synthetic-new-key").is_err());
        assert!(keys.remove("fixture").is_err());
        assert_eq!(fs::read(data.join(FILE_NAME)).unwrap(), original);
    }
}
