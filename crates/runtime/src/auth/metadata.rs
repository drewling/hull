use super::*;
use std::sync::{Mutex, PoisonError};

pub(super) async fn metadata_worker<T, F>(operation: F) -> Result<T, AuthError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, AuthError> + Send + 'static,
{
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(AuthError::MetadataWorker)?
}

pub(super) struct MetadataState {
    pub(super) operations: Vec<(PathBuf, String, Arc<()>)>,
}
pub(super) static METADATA_WRITE_LOCK: Mutex<MetadataState> = Mutex::new(MetadataState {
    operations: Vec::new(),
});

#[derive(Clone)]
pub(crate) struct AuthReceipt {
    pub(super) data_dir: PathBuf,
    pub(super) profile: String,
    operation: Arc<()>,
}

impl std::fmt::Debug for AuthReceipt {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("AuthReceipt([REDACTED])")
    }
}
impl PartialEq for AuthReceipt {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.operation, &other.operation)
    }
}
impl Eq for AuthReceipt {}

pub(crate) fn begin_auth_receipt(data_dir: &Path, profile: &str) -> Result<AuthReceipt, AuthError> {
    let profile = profile_key(profile)?.to_owned();
    let mut state = METADATA_WRITE_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let operation = Arc::new(());
    state
        .operations
        .retain(|(dir, key, _)| dir != data_dir || key != &profile);
    state
        .operations
        .push((data_dir.to_path_buf(), profile.clone(), operation.clone()));
    Ok(AuthReceipt {
        data_dir: data_dir.to_owned(),
        profile,
        operation,
    })
}

pub(super) fn guarded_commit(receipt: &AuthReceipt) -> hull_providers::adapters::CredentialCommit {
    let receipt = receipt.clone();
    Arc::new(move |mutation| {
        let state = METADATA_WRITE_LOCK.lock().map_err(|_| OAuthError::Other)?;
        if !state.is_current(&receipt) {
            return Err(OAuthError::Other);
        }
        mutation()
    })
}

impl MetadataState {
    pub(super) fn is_current(&self, receipt: &AuthReceipt) -> bool {
        self.operations.iter().any(|(dir, key, operation)| {
            dir == &receipt.data_dir
                && key == &receipt.profile
                && Arc::ptr_eq(operation, &receipt.operation)
        })
    }
}

pub(crate) fn with_saved_receipt<T>(
    receipt: &AuthReceipt,
    provider: AuthProvider,
    credential: &CredentialRef,
    operation: impl FnOnce() -> Option<T>,
) -> Option<T> {
    let state = METADATA_WRITE_LOCK.lock().ok()?;
    if !state.is_current(receipt)
        || route_credential_reference(&receipt.data_dir, provider, &receipt.profile)
            .ok()?
            .as_ref()
            != Some(credential)
    {
        return None;
    }
    operation()
}

/// Binds the credential reference to a route profile, re-reading the file so other profiles are
/// kept.
pub(super) fn set_credential(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
    credential_ref: &CredentialRef,
    receipt: Option<&AuthReceipt>,
) -> Result<(), AuthError> {
    let key = profile_key(route_profile)?.to_owned();
    let mut state = METADATA_WRITE_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(receipt) = receipt {
        if receipt.data_dir != data_dir || receipt.profile != key || !state.is_current(receipt) {
            return Err(AuthError::MetadataIo);
        }
    } else {
        state
            .operations
            .retain(|(dir, profile, _)| dir != data_dir || profile != &key);
    }
    let mut metadata = read_metadata(data_dir)?;
    metadata.profiles.insert(
        key,
        AuthProfile {
            provider: provider.key().to_owned(),
            credential_ref: credential_ref.as_str().to_owned(),
        },
    );
    write_metadata(data_dir, &metadata)
}

pub(super) fn remove_credential(
    data_dir: &Path,
    route_profile: &str,
    receipt: &AuthReceipt,
) -> Result<(), AuthError> {
    let key = profile_key(route_profile)?;
    let state = METADATA_WRITE_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if receipt.data_dir != data_dir || receipt.profile != key || !state.is_current(receipt) {
        return Err(AuthError::MetadataIo);
    }
    let mut metadata = read_metadata(data_dir)?;
    metadata.profiles.remove(key);
    write_metadata(data_dir, &metadata)
}

fn write_metadata(data_dir: &Path, metadata: &AuthMetadata) -> Result<(), AuthError> {
    let bytes = serde_json::to_vec(metadata).map_err(AuthError::SerializeMetadata)?;
    crate::host_config::write_atomically(&data_dir.join(AUTH_FILE), &bytes)
        .map_err(AuthError::MetadataIoCause)
}

pub(crate) async fn set_credential_async(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
    credential_ref: &CredentialRef,
    receipt: &AuthReceipt,
) -> Result<(), AuthError> {
    let data_dir = data_dir.to_owned();
    let route_profile = route_profile.to_owned();
    let credential_ref = credential_ref.as_str().to_owned();
    let receipt = receipt.clone();
    metadata_worker(move || {
        let credential_ref = CredentialRef::from(credential_ref.as_str());
        set_credential(
            &data_dir,
            provider,
            &route_profile,
            &credential_ref,
            Some(&receipt),
        )
    })
    .await
}
