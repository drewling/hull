use std::{
    borrow::Cow,
    env,
    error::Error as StdError,
    fmt,
    sync::{Arc, OnceLock},
};

use super::oauth_common::{KeychainService, OAuthError};
use crate::{CredentialRef, FailureKind, ProviderError};

/// Resolves a local credential reference without exposing the underlying value in diagnostics.
pub trait CredentialSource: Send + Sync {
    /// Resolve a credential reference into a secret value.
    ///
    /// # Errors
    /// Returns [`AuthError`] when the credential is unavailable.
    fn resolve(&self, reference: &crate::CredentialRef) -> Result<Secret, AuthError>;
}

/// An API credential whose contents are intentionally absent from `Debug` and `Display`.
pub struct Secret(String);

impl Secret {
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

/// A credential lookup failure that never contains provider or secret material.
#[derive(Clone)]
pub struct AuthError {
    source: Option<Arc<dyn StdError + Send + Sync>>,
}

impl AuthError {
    /// Create a credential lookup error when no underlying error is available.
    #[must_use]
    pub const fn unavailable() -> Self {
        Self { source: None }
    }

    pub(crate) fn with_source<E>(source: E) -> Self
    where
        E: StdError + Send + Sync + 'static,
    {
        Self {
            source: Some(Arc::new(source)),
        }
    }

    pub(crate) fn into_provider_error(self) -> ProviderError {
        if self
            .source
            .as_deref()
            .and_then(|source| source.downcast_ref::<OAuthError>())
            .is_some_and(OAuthError::is_keychain_denied)
        {
            ProviderError::KeychainAccessDenied
        } else {
            ProviderError::with_source(FailureKind::Authentication, self)
        }
    }
}

impl fmt::Debug for AuthError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AuthError([REDACTED])")
    }
}

impl fmt::Display for AuthError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("credential unavailable (key_REDACTED)")
    }
}

impl StdError for AuthError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.source
            .as_deref()
            .map(|source| source as &(dyn StdError + 'static))
    }
}

/// Development/test credential lookup through an explicitly selected environment variable.
pub struct EnvCredentialSource {
    variable: Cow<'static, str>,
}

impl EnvCredentialSource {
    #[must_use]
    pub const fn anthropic() -> Self {
        Self {
            variable: Cow::Borrowed("ANTHROPIC_API_KEY"),
        }
    }

    #[must_use]
    pub const fn openai() -> Self {
        Self {
            variable: Cow::Borrowed("OPENAI_API_KEY"),
        }
    }

    #[must_use]
    pub const fn openrouter() -> Self {
        Self {
            variable: Cow::Borrowed("OPENROUTER_API_KEY"),
        }
    }
}

impl EnvCredentialSource {
    /// Reads the key from the environment variable a route names.
    #[must_use]
    pub fn named(variable: impl Into<String>) -> Self {
        Self {
            variable: Cow::Owned(variable.into()),
        }
    }
}

impl CredentialSource for EnvCredentialSource {
    fn resolve(&self, _reference: &crate::CredentialRef) -> Result<Secret, AuthError> {
        let value = env::var(&*self.variable).map_err(AuthError::with_source)?;
        if value.trim().is_empty() {
            return Err(AuthError::unavailable());
        }
        Ok(Secret::new(value))
    }
}

impl fmt::Debug for EnvCredentialSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("EnvCredentialSource([REDACTED])")
    }
}

/// A one-preview credential source. It never reads or persists Keychain or environment state.
pub struct DraftCredentialSource {
    secret: Arc<Secret>,
}

impl DraftCredentialSource {
    #[must_use]
    pub fn new(secret: Arc<Secret>) -> Self {
        Self { secret }
    }
}

impl CredentialSource for DraftCredentialSource {
    fn resolve(&self, _reference: &CredentialRef) -> Result<Secret, AuthError> {
        Ok(Secret::new(self.secret.expose().to_owned()))
    }
}

impl fmt::Debug for DraftCredentialSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DraftCredentialSource([REDACTED])")
    }
}

const API_KEY_KEYCHAIN_SERVICE: &str = "com.hull.desktop.provider-api-keys-v1";

/// Keychain access for user-managed provider API keys.
///
/// Values are never returned by this store except through the provider-only `CredentialSource`
/// interface, whose `Secret` type has no public display or debug representation.
pub struct KeychainCredentialStore {
    keychain: KeychainService,
}

impl KeychainCredentialStore {
    /// Opens Hull's dedicated API-key Keychain service.
    ///
    /// # Errors
    /// Returns a redacted Keychain error when the service cannot be opened.
    pub fn open() -> Result<Self, OAuthError> {
        Ok(Self {
            keychain: KeychainService::open(API_KEY_KEYCHAIN_SERVICE)?,
        })
    }

    /// Stores a provider key without returning or logging its value.
    ///
    /// # Errors
    /// Returns a redacted error if the secret is empty or Keychain persistence fails.
    pub fn set(&self, reference: &CredentialRef, secret: &Secret) -> Result<(), OAuthError> {
        if secret.expose().trim().is_empty() {
            return Err(OAuthError::Other);
        }
        self.keychain.set(reference.as_str(), secret.expose())
    }

    /// Removes a provider key. Clearing an absent entry is successful.
    ///
    /// # Errors
    /// Returns a redacted Keychain error if removal fails.
    pub fn clear(&self, reference: &CredentialRef) -> Result<(), OAuthError> {
        self.keychain.remove(reference.as_str())
    }

    /// Reports whether a key is saved without returning its value.
    ///
    /// # Errors
    /// Returns a redacted Keychain error if the entry cannot be read.
    pub fn contains(&self, reference: &CredentialRef) -> Result<bool, OAuthError> {
        self.keychain
            .get(reference.as_str())
            .map(|secret| secret.is_some())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn with_store(store: Arc<keyring_core::api::CredentialStore>) -> Self {
        Self {
            keychain: KeychainService::with_store(store, API_KEY_KEYCHAIN_SERVICE),
        }
    }
}

impl CredentialSource for KeychainCredentialStore {
    fn resolve(&self, reference: &CredentialRef) -> Result<Secret, AuthError> {
        self.keychain
            .get(reference.as_str())
            .map_err(AuthError::with_source)?
            .map(Secret::new)
            .ok_or_else(AuthError::unavailable)
    }
}

impl fmt::Debug for KeychainCredentialStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("KeychainCredentialStore([REDACTED])")
    }
}

/// Lazily resolves only Hull-managed keys from its dedicated Keychain service.
pub(crate) struct KeychainCredentialSource {
    keychain: OnceLock<Result<KeychainCredentialStore, OAuthError>>,
}

impl KeychainCredentialSource {
    pub(crate) fn new() -> Self {
        Self {
            keychain: OnceLock::new(),
        }
    }
}

impl CredentialSource for KeychainCredentialSource {
    fn resolve(&self, reference: &CredentialRef) -> Result<Secret, AuthError> {
        match self.keychain.get_or_init(KeychainCredentialStore::open) {
            Ok(store) => store.resolve(reference),
            Err(error) => Err(AuthError::with_source(error.clone())),
        }
    }
}

impl fmt::Debug for KeychainCredentialSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("KeychainCredentialSource([REDACTED])")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keyring_core::{api::CredentialStore, mock};

    #[test]
    fn provider_key_denial_is_distinct_from_missing_and_other_failures() {
        let backend: Arc<CredentialStore> = mock::Store::new().expect("create memory Keychain");
        let store = KeychainCredentialStore::with_store(Arc::clone(&backend));
        let denied = CredentialRef::from("synthetic-denied");
        backend
            .build(API_KEY_KEYCHAIN_SERVICE, denied.as_str(), None)
            .unwrap()
            .as_any()
            .downcast_ref::<mock::Cred>()
            .unwrap()
            .set_error(keyring_core::error::Error::NoStorageAccess(Box::new(
                std::io::Error::other("synthetic"),
            )));
        assert!(matches!(
            store.resolve(&denied).err().unwrap().into_provider_error(),
            ProviderError::KeychainAccessDenied
        ));
        let missing = CredentialRef::from("synthetic-missing");
        assert_eq!(
            store
                .resolve(&missing)
                .err()
                .unwrap()
                .into_provider_error()
                .failure_kind(),
            FailureKind::Authentication
        );
        let other = AuthError::with_source(OAuthError::Other).into_provider_error();
        assert_eq!(other.failure_kind(), FailureKind::Authentication);
    }

    #[test]
    fn provider_keys_are_stored_cleared_and_never_displayed() {
        let backend: Arc<CredentialStore> = mock::Store::new().expect("create memory Keychain");
        let store = KeychainCredentialStore::with_store(backend);
        let reference = CredentialRef::from("synthetic-provider-ref");
        let secret = Secret::new("synthetic-api-key");

        assert!(!store.contains(&reference).unwrap());
        store.set(&reference, &secret).unwrap();
        assert!(store.contains(&reference).unwrap());
        assert_eq!(
            store.resolve(&reference).unwrap().expose(),
            "synthetic-api-key"
        );
        assert!(!format!("{store:?}").contains("synthetic-api-key"));
        store.clear(&reference).unwrap();
        assert!(!store.contains(&reference).unwrap());
        assert!(store.resolve(&reference).is_err());
    }
}
