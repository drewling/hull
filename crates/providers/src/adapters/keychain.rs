use super::{AuthError, CredentialSource, Secret};
use crate::CredentialRef;
use keyring_core::{Entry, api::CredentialStore};
use std::{fmt, sync::Arc};

const HULL_KEYCHAIN_SERVICE: &str = "com.hull.desktop.provider-api-keys";

/// A safe, non-specific failure from saving or deleting a provider API key.
#[derive(Clone, Copy, Eq, PartialEq, thiserror::Error)]
#[error("provider credential operation failed (key_REDACTED)")]
pub struct CredentialStoreError;

impl fmt::Debug for CredentialStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("CredentialStoreError([REDACTED])")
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
            let store: Arc<CredentialStore> =
                apple_native_keyring_store::keychain::Store::new()
                    .map_err(|_| CredentialStoreError)?;
            Ok(Self { store })
        }

        #[cfg(not(target_os = "macos"))]
        {
            Err(CredentialStoreError)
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
        api_key: Secret,
    ) -> Result<(), CredentialStoreError> {
        if reference.as_str().is_empty() || api_key.expose().trim().is_empty() {
            return Err(CredentialStoreError);
        }

        self.entry(reference)?
            .set_password(api_key.expose())
            .map_err(|_| CredentialStoreError)
    }

    /// Remove the API key for a route credential reference.
    ///
    /// Removing a missing key is successful, so callers can safely clear a
    /// provider credential without first checking whether one exists.
    ///
    /// # Errors
    /// Returns a redacted error if the Keychain operation fails.
    pub fn remove_api_key(
        &self,
        reference: &CredentialRef,
    ) -> Result<(), CredentialStoreError> {
        if reference.as_str().is_empty() {
            return Err(CredentialStoreError);
        }

        match self.entry(reference)?.delete_credential() {
            Ok(()) | Err(keyring_core::error::Error::NoEntry) => Ok(()),
            Err(_) => Err(CredentialStoreError),
        }
    }

    fn entry(&self, reference: &CredentialRef) -> Result<Entry, CredentialStoreError> {
        if reference.as_str().is_empty() {
            return Err(CredentialStoreError);
        }

        self.store
            .build(HULL_KEYCHAIN_SERVICE, reference.as_str(), None)
            .map_err(|_| CredentialStoreError)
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
                    .map_err(|_| CredentialStoreError)
            })
            .map_err(|_| AuthError)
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
