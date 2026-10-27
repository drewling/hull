use super::{AuthError, CredentialSource, Secret};
use crate::CredentialRef;
use keyring_core::{Entry, api::CredentialStore};
use std::{error::Error as StdError, fmt, sync::Arc};

const HULL_KEYCHAIN_SERVICE: &str = "com.hull.desktop.provider-api-keys";

#[cfg(target_os = "macos")]
/// Security.framework's `errSecInteractionNotAllowed` status code.
const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25308;

/// A safe, non-specific failure from saving or deleting a provider API key.
#[derive(Clone)]
pub struct CredentialStoreError {
    source: Option<Arc<dyn StdError + Send + Sync>>,
}

impl CredentialStoreError {
    fn unavailable() -> Self {
        Self { source: None }
    }

    fn with_source<E>(source: E) -> Self
    where
        E: StdError + Send + Sync + 'static,
    {
        Self {
            source: Some(Arc::new(source)),
        }
    }

    fn is_keychain_access_denied(&self) -> bool {
        let Some(source) = self
            .source
            .as_deref()
            .and_then(|source| source.downcast_ref::<keyring_core::error::Error>())
        else {
            return false;
        };
        is_keyring_keychain_access_denied(source)
    }
}

pub(crate) fn is_keyring_keychain_access_denied(error: &keyring_core::error::Error) -> bool {
    match error {
        keyring_core::error::Error::NoStorageAccess(_) => true,
        keyring_core::error::Error::PlatformFailure(source) => {
            #[cfg(target_os = "macos")]
            {
                source
                    .downcast_ref::<security_framework::base::Error>()
                    .is_some_and(|error| error.code() == ERR_SEC_INTERACTION_NOT_ALLOWED)
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = source;
                false
            }
        }
        _ => false,
    }
}

impl PartialEq for CredentialStoreError {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for CredentialStoreError {}

impl fmt::Debug for CredentialStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("CredentialStoreError([REDACTED])")
    }
}

impl fmt::Display for CredentialStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("provider credential operation failed (key_REDACTED)")
    }
}

impl StdError for CredentialStoreError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.source
            .as_deref()
            .map(|source| source as &(dyn StdError + 'static))
    }
}

/// Hull-owned credential source backed by the user's macOS login Keychain.
///
/// Credential references are used as Keychain account names. API-key values are
/// accepted as [`Secret`] and never included in errors or diagnostic formatting.
#[derive(Clone)]
pub struct KeychainCredentialStore {
    store: Arc<CredentialStore>,
}

impl KeychainCredentialStore {
    /// Open Hull's provider-credential namespace in the user's login Keychain.
    ///
    /// # Errors
    /// Returns a redacted error if the platform Keychain cannot be opened. On
    /// non-macOS platforms, returns the same error because this backend is
    /// intentionally macOS-only in this release.
    pub fn new() -> Result<Self, CredentialStoreError> {
        #[cfg(target_os = "macos")]
        {
            let store: Arc<CredentialStore> = apple_native_keyring_store::keychain::Store::new()
                .map_err(CredentialStoreError::with_source)?;
            Ok(Self { store })
        }

        #[cfg(not(target_os = "macos"))]
        {
            Err(CredentialStoreError::unavailable())
        }
    }

    /// Save or replace the API key associated with a route credential reference.
    ///
    /// # Errors
    /// Returns a redacted error when the reference is empty, the key is blank,
    /// or the Keychain write fails.
    pub fn save_api_key(
        &self,
        reference: &CredentialRef,
        api_key: &Secret,
    ) -> Result<(), CredentialStoreError> {
        if reference.as_str().is_empty() || api_key.expose().trim().is_empty() {
            return Err(CredentialStoreError::unavailable());
        }

        self.entry(reference)?
            .set_password(api_key.expose())
            .map_err(CredentialStoreError::with_source)
    }

    /// Remove the API key for a route credential reference.
    ///
    /// Removing a missing key is successful, so callers can safely clear a
    /// provider credential without first checking whether one exists.
    ///
    /// # Errors
    /// Returns a redacted error if the Keychain operation fails.
    pub fn remove_api_key(&self, reference: &CredentialRef) -> Result<(), CredentialStoreError> {
        if reference.as_str().is_empty() {
            return Err(CredentialStoreError::unavailable());
        }

        match self.entry(reference)?.delete_credential() {
            Ok(()) | Err(keyring_core::error::Error::NoEntry) => Ok(()),
            Err(error) => Err(CredentialStoreError::with_source(error)),
        }
    }

    fn entry(&self, reference: &CredentialRef) -> Result<Entry, CredentialStoreError> {
        if reference.as_str().is_empty() {
            return Err(CredentialStoreError::unavailable());
        }

        self.store
            .build(HULL_KEYCHAIN_SERVICE, reference.as_str(), None)
            .map_err(CredentialStoreError::with_source)
    }

    #[cfg(test)]
    fn with_store(store: Arc<CredentialStore>) -> Self {
        Self { store }
    }
}

impl CredentialSource for KeychainCredentialStore {
    fn resolve(&self, reference: &CredentialRef) -> Result<Secret, AuthError> {
        self.entry(reference)
            .and_then(|entry| {
                entry
                    .get_password()
                    .map(Secret::new)
                    .map_err(CredentialStoreError::with_source)
            })
            .map_err(|error| {
                let denied = error.is_keychain_access_denied();
                AuthError::with_source_and_keychain_access_denied(error, denied)
            })
    }
}

impl fmt::Debug for KeychainCredentialStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("KeychainCredentialStore([REDACTED])")
    }
}

#[cfg(test)]
#[path = "keychain_tests.rs"]
mod tests;
