//! Windows DPAPI-backed MCP OAuth credentials.
//!
//! The protected record binds credentials to the endpoint that issued them.

use super::{credential_leaf_from_hash, endpoint_hash};
use async_trait::async_trait;
use hull_dpapi::{Purpose, protect_current_user, unprotect_current_user};
use hull_store::{DataRootGuard, PrivateDataFile, prepare_data_root};
use rmcp::transport::auth::{AuthError, CredentialStore, StoredCredentials};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const MAX_CREDENTIAL_PLAINTEXT: usize = 256 * 1024;
const MAX_CREDENTIAL_ENVELOPE: usize = 512 * 1024;
const RECORD_VERSION: u8 = 1;

#[derive(Clone)]
pub(crate) struct WindowsCredentialStore {
    auth_directory: PathBuf,
    endpoint_hash: String,
}

struct BoundFile {
    // Keep pinned ancestry alive as long as the PrivateDataFile handle is used.
    _root_guard: DataRootGuard,
    file: PrivateDataFile,
    lock_leaf: String,
}

#[derive(Serialize, Deserialize)]
struct CredentialRecord {
    version: u8,
    endpoint_hash: String,
    payload: CredentialPayload,
    /// Absent in earlier records. Kept inside the same DPAPI envelope as its client ID.
    #[serde(default)]
    client_secret: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "state", content = "credentials", rename_all = "snake_case")]
enum CredentialPayload {
    Active(StoredCredentials),
    Cleared,
}

impl WindowsCredentialStore {
    /// Defers root creation and handle binding until a read, write, or clear actually needs it.
    pub(crate) fn new(auth_directory: &Path, endpoint: &str) -> Self {
        Self {
            auth_directory: auth_directory.to_path_buf(),
            endpoint_hash: endpoint_hash(endpoint),
        }
    }

    fn read(&self) -> io::Result<Option<StoredCredentials>> {
        let Some(record) = self.read_record()? else {
            return Ok(None);
        };
        Ok(match record.payload {
            CredentialPayload::Active(credentials) => Some(credentials),
            CredentialPayload::Cleared => None,
        })
    }

    fn read_record(&self) -> io::Result<Option<CredentialRecord>> {
        let Some(bound) = self.bind_existing_root()? else {
            return Ok(None);
        };
        let snapshot = bound.file.load(MAX_CREDENTIAL_ENVELOPE)?;
        snapshot
            .bytes()
            .map(|envelope| decode_record(envelope, &self.endpoint_hash))
            .transpose()
    }

    fn save_record(&self, payload: CredentialPayload) -> io::Result<()> {
        let bound = self.bind_root()?;
        let lock = bound.file.lock(&bound.lock_leaf)?;
        let snapshot = lock.snapshot(MAX_CREDENTIAL_ENVELOPE)?;
        let old = snapshot
            .bytes()
            .map(|bytes| decode_record(bytes, &self.endpoint_hash))
            .transpose()?;
        // Refreshes preserve a client secret only while the client identity is unchanged.
        let client_secret = match (&old, &payload) {
            (Some(old), CredentialPayload::Active(new))
                if active_client_id(&old.payload) == Some(new.client_id.as_str()) =>
            {
                old.client_secret.clone()
            }
            _ => None,
        };
        let envelope = encode_record(&self.endpoint_hash, payload, client_secret)?;
        lock.replace(&snapshot, &envelope)
    }

    fn client_secret(&self, expected_client_id: &str) -> io::Result<Option<String>> {
        let Some(record) = self.read_record()? else {
            return Ok(None);
        };
        Ok(
            (active_client_id(&record.payload) == Some(expected_client_id))
                .then_some(record.client_secret)
                .flatten(),
        )
    }

    fn set_client_secret(
        &self,
        expected_client_id: &str,
        secret: Option<String>,
    ) -> io::Result<()> {
        let bound = self.bind_root()?;
        let lock = bound.file.lock(&bound.lock_leaf)?;
        let snapshot = lock.snapshot(MAX_CREDENTIAL_ENVELOPE)?;
        let bytes = snapshot.bytes().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "OAuth credentials were not saved")
        })?;
        let mut record = decode_record(bytes, &self.endpoint_hash)?;
        if active_client_id(&record.payload) != Some(expected_client_id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "OAuth client changed during sign-in",
            ));
        }
        record.client_secret = secret;
        let envelope = encode_record(&self.endpoint_hash, record.payload, record.client_secret)?;
        lock.replace(&snapshot, &envelope)
    }

    fn clear_existing(&self) -> io::Result<()> {
        let Some(bound) = self.bind_existing_root()? else {
            return Ok(());
        };
        // No credential leaf means clear is a no-op and must not create even a lock file.
        if bound.file.load(MAX_CREDENTIAL_ENVELOPE)?.bytes().is_none() {
            return Ok(());
        }
        let envelope = encode_record(&self.endpoint_hash, CredentialPayload::Cleared, None)?;
        let lock = bound.file.lock(&bound.lock_leaf)?;
        let snapshot = lock.snapshot(MAX_CREDENTIAL_ENVELOPE)?;
        if let Some(existing) = snapshot.bytes() {
            let _ = decode_record(existing, &self.endpoint_hash)?;
            lock.replace(&snapshot, &envelope)?;
        }
        Ok(())
    }

    fn bind_existing_root(&self) -> io::Result<Option<BoundFile>> {
        match fs::symlink_metadata(&self.auth_directory) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
            Ok(metadata) if metadata.is_dir() => self.bind_root().map(Some),
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "MCP credential root is not a directory",
            )),
        }
    }

    fn bind_root(&self) -> io::Result<BoundFile> {
        let root_guard = prepare_data_root(&self.auth_directory)?;
        let root = root_guard.try_clone_directory()?;
        let leaf = credential_leaf_from_hash(&self.endpoint_hash);
        let file = PrivateDataFile::new(&root, &leaf)?;
        Ok(BoundFile {
            _root_guard: root_guard,
            file,
            lock_leaf: format!("{leaf}.lock"),
        })
    }
}

fn encode_record(
    endpoint_hash: &str,
    payload: CredentialPayload,
    client_secret: Option<String>,
) -> io::Result<Vec<u8>> {
    let mut plaintext = Zeroizing::new(Vec::new());
    serde_json::to_writer(
        &mut *plaintext,
        &CredentialRecord {
            version: RECORD_VERSION,
            endpoint_hash: endpoint_hash.to_owned(),
            payload,
            client_secret,
        },
    )
    .map_err(io::Error::other)?;
    if plaintext.is_empty() || plaintext.len() > MAX_CREDENTIAL_PLAINTEXT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "credential record exceeds its size bound",
        ));
    }
    let envelope = protect_current_user(Purpose::McpOAuthCredential, &plaintext)?;
    if envelope.is_empty() || envelope.len() > MAX_CREDENTIAL_ENVELOPE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "credential envelope exceeds its size bound",
        ));
    }
    Ok(envelope)
}

fn decode_record(envelope: &[u8], expected_endpoint_hash: &str) -> io::Result<CredentialRecord> {
    let plaintext = unprotect_current_user(
        Purpose::McpOAuthCredential,
        envelope,
        MAX_CREDENTIAL_PLAINTEXT,
    )?;
    let record: CredentialRecord = serde_json::from_slice(&plaintext).map_err(io::Error::other)?;
    if record.version != RECORD_VERSION || record.endpoint_hash != expected_endpoint_hash {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "credential record version or endpoint does not match",
        ));
    }
    Ok(record)
}

fn active_client_id(payload: &CredentialPayload) -> Option<&str> {
    match payload {
        CredentialPayload::Active(credentials) => Some(&credentials.client_id),
        CredentialPayload::Cleared => None,
    }
}

fn store_error(error: &io::Error) -> AuthError {
    AuthError::CredentialStoreError(format!("MCP credential store failed ({:?})", error.kind()))
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, AuthError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| AuthError::CredentialStoreError("MCP credential task failed".into()))?
        .map_err(|error| store_error(&error))
}

pub(super) async fn client_secret(
    auth_directory: &Path,
    endpoint: &str,
    expected_client_id: &str,
) -> Result<Option<String>, AuthError> {
    let store = WindowsCredentialStore::new(auth_directory, endpoint);
    let client_id = expected_client_id.to_owned();
    blocking(move || store.client_secret(&client_id)).await
}

pub(super) async fn set_client_secret(
    auth_directory: &Path,
    endpoint: &str,
    expected_client_id: &str,
    secret: Option<String>,
) -> Result<(), AuthError> {
    let store = WindowsCredentialStore::new(auth_directory, endpoint);
    let client_id = expected_client_id.to_owned();
    blocking(move || store.set_client_secret(&client_id, secret)).await
}

#[async_trait]
impl CredentialStore for WindowsCredentialStore {
    async fn load(&self) -> Result<Option<StoredCredentials>, AuthError> {
        let store = self.clone();
        blocking(move || store.read()).await
    }

    async fn save(&self, credentials: StoredCredentials) -> Result<(), AuthError> {
        let store = self.clone();
        blocking(move || store.save_record(CredentialPayload::Active(credentials))).await
    }

    async fn clear(&self) -> Result<(), AuthError> {
        let store = self.clone();
        blocking(move || store.clear_existing()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_dpapi::protect_current_user;

    fn synthetic_credentials() -> StoredCredentials {
        StoredCredentials::new(
            "synthetic-client-id".to_owned(),
            None,
            vec!["synthetic-scope".to_owned()],
            Some(1),
        )
        .with_issuer(Some("https://issuer.invalid".to_owned()))
    }

    fn store(root: &Path, endpoint: &str) -> WindowsCredentialStore {
        WindowsCredentialStore::new(&root.join("mcp-auth"), endpoint)
    }

    fn write_unchecked(store: &WindowsCredentialStore, envelope: &[u8]) {
        let bound = store.bind_root().unwrap();
        let lock = bound.file.lock(&bound.lock_leaf).unwrap();
        let snapshot = lock.snapshot(MAX_CREDENTIAL_ENVELOPE).unwrap();
        lock.replace(&snapshot, envelope).unwrap();
    }

    fn stored_bytes(store: &WindowsCredentialStore) -> Vec<u8> {
        store
            .bind_existing_root()
            .unwrap()
            .unwrap()
            .file
            .load(MAX_CREDENTIAL_ENVELOPE)
            .unwrap()
            .bytes()
            .unwrap()
            .to_vec()
    }

    #[tokio::test]
    async fn absent_read_and_clear_do_not_create_the_auth_directory() {
        let scratch = tempfile::tempdir().unwrap();
        let auth_directory = scratch.path().join("missing-auth");
        let store = WindowsCredentialStore::new(&auth_directory, "https://mcp.invalid/api");
        assert!(store.load().await.unwrap().is_none());
        store.clear().await.unwrap();
        assert!(!auth_directory.exists());

        let existing_root = scratch.path().join("existing-auth");
        let _guard = prepare_data_root(&existing_root).unwrap();
        let store = WindowsCredentialStore::new(&existing_root, "https://mcp.invalid/api");
        assert!(store.load().await.unwrap().is_none());
        store.clear().await.unwrap();
        assert_eq!(fs::read_dir(existing_root).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn synthetic_credentials_round_trip_as_ciphertext_and_clear_to_none() {
        let scratch = tempfile::tempdir().unwrap();
        let store = store(scratch.path(), "https://mcp.invalid/api");
        store.save(synthetic_credentials()).await.unwrap();

        let bytes = stored_bytes(&store);
        assert!(
            !bytes
                .windows(b"synthetic-client-id".len())
                .any(|window| window == b"synthetic-client-id")
        );
        let loaded = store.load().await.unwrap().unwrap();
        assert_eq!(loaded.client_id, "synthetic-client-id");
        assert_eq!(loaded.issuer.as_deref(), Some("https://issuer.invalid"));

        store.clear().await.unwrap();
        assert!(store.load().await.unwrap().is_none());
        let tombstone = stored_bytes(&store);
        assert!(
            !tombstone
                .windows(b"\"state\":\"cleared\"".len())
                .any(|window| window == b"\"state\":\"cleared\"")
        );
    }

    #[tokio::test]
    async fn client_secret_is_dpapi_protected_and_only_preserved_for_the_same_client() {
        let scratch = tempfile::tempdir().unwrap();
        let store = store(scratch.path(), "https://mcp.invalid/api");
        store.save(synthetic_credentials()).await.unwrap();
        store
            .set_client_secret(
                "synthetic-client-id",
                Some("synthetic-confidential-secret".to_owned()),
            )
            .unwrap();

        let envelope = stored_bytes(&store);
        assert!(
            !envelope
                .windows(b"synthetic-confidential-secret".len())
                .any(|window| window == b"synthetic-confidential-secret")
        );
        assert_eq!(
            store
                .client_secret("synthetic-client-id")
                .unwrap()
                .as_deref(),
            Some("synthetic-confidential-secret")
        );
        assert_eq!(store.client_secret("different-client-id").unwrap(), None);
        assert!(
            store
                .set_client_secret("different-client-id", None)
                .is_err()
        );
        assert_eq!(
            store
                .client_secret("synthetic-client-id")
                .unwrap()
                .as_deref(),
            Some("synthetic-confidential-secret")
        );

        store
            .save(StoredCredentials::new(
                "synthetic-client-id".to_owned(),
                None,
                vec!["refreshed-scope".to_owned()],
                Some(2),
            ))
            .await
            .unwrap();
        assert_eq!(
            store
                .client_secret("synthetic-client-id")
                .unwrap()
                .as_deref(),
            Some("synthetic-confidential-secret")
        );
        store
            .save(StoredCredentials::new(
                "replacement-client-id".to_owned(),
                None,
                vec!["new-scope".to_owned()],
                Some(3),
            ))
            .await
            .unwrap();
        assert_eq!(store.client_secret("replacement-client-id").unwrap(), None);
    }

    #[test]
    fn legacy_dpapi_record_without_client_secret_deserializes_as_none() {
        let legacy = serde_json::json!({
            "version": RECORD_VERSION,
            "endpoint_hash": endpoint_hash("https://mcp.invalid/api"),
            "payload": {"state": "active", "credentials": {
                "client_id": "synthetic-client-id", "granted_scopes": []
            }}
        });
        let record: CredentialRecord = serde_json::from_value(legacy).unwrap();
        assert!(record.client_secret.is_none());
    }

    #[test]
    fn endpoint_keys_are_stable_and_distinct() {
        assert_eq!(
            endpoint_hash("https://mcp.invalid/api"),
            endpoint_hash("https://mcp.invalid/api")
        );
        assert_ne!(
            endpoint_hash("https://mcp.invalid/api"),
            endpoint_hash("https://mcp.invalid/other")
        );
        assert_eq!(
            credential_leaf_from_hash(&endpoint_hash("https://mcp.invalid/api")),
            credential_leaf_from_hash(&endpoint_hash("https://mcp.invalid/api"))
        );
    }

    #[tokio::test]
    async fn copied_endpoint_envelope_is_rejected_and_preserved() {
        let scratch = tempfile::tempdir().unwrap();
        let first = store(scratch.path(), "https://mcp.invalid/first");
        let second = store(scratch.path(), "https://mcp.invalid/second");
        first.save(synthetic_credentials()).await.unwrap();
        let first_envelope = stored_bytes(&first);
        write_unchecked(&second, &first_envelope);

        assert!(matches!(
            second.load().await,
            Err(AuthError::CredentialStoreError(_))
        ));
        assert!(matches!(
            second.save(synthetic_credentials()).await,
            Err(AuthError::CredentialStoreError(_))
        ));
        assert!(matches!(
            second.clear().await,
            Err(AuthError::CredentialStoreError(_))
        ));
        assert_eq!(stored_bytes(&second), first_envelope);
    }

    #[tokio::test]
    async fn plaintext_and_wrong_dpapi_purpose_are_rejected_and_preserved() {
        let scratch = tempfile::tempdir().unwrap();
        let store = store(scratch.path(), "https://mcp.invalid/api");
        for envelope in [
            br#"{"client_id":"synthetic-plaintext"}"#.to_vec(),
            protect_current_user(
                Purpose::TaskResultCursorKey,
                b"synthetic wrong-purpose payload",
            )
            .unwrap(),
        ] {
            write_unchecked(&store, &envelope);
            assert!(matches!(
                store.load().await,
                Err(AuthError::CredentialStoreError(_))
            ));
            assert!(matches!(
                store.save(synthetic_credentials()).await,
                Err(AuthError::CredentialStoreError(_))
            ));
            assert!(matches!(
                store.clear().await,
                Err(AuthError::CredentialStoreError(_))
            ));
            assert_eq!(stored_bytes(&store), envelope);
        }
    }
}
