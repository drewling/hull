use std::{borrow::Cow, env, error::Error as StdError, fmt, path::Path, sync::Arc};

use super::{
    credential_file::{CredentialFile, credential_storage_supported},
    oauth_common::OAuthError,
};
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

    /// The raw value, for sending to the service the credential belongs to.
    #[must_use]
    pub fn expose(&self) -> &str {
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
        ProviderError::with_source(FailureKind::Authentication, self)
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

/// A one-preview credential source. It never reads or persists the credential file or environment state.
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

/// User-managed provider API keys in the Hull credential file.
///
/// Values are never returned by this store except through the provider-only `CredentialSource`
/// interface, whose `Secret` type has no public display or debug representation.
#[derive(Clone)]
pub struct CredentialFileStore {
    file: CredentialFile,
}

impl CredentialFileStore {
    /// Opens the API-key section of the credential file under `data_dir`.
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        Self {
            file: CredentialFile::new(data_dir, "provider-api-keys"),
        }
    }

    /// Stores a provider key without returning or logging its value.
    ///
    /// # Errors
    /// Returns a redacted error if the secret is empty or the file cannot be written.
    pub fn set(&self, reference: &CredentialRef, secret: &Secret) -> Result<(), OAuthError> {
        if !credential_storage_supported() {
            return Err(OAuthError::UnsupportedPlatform);
        }
        if secret.expose().trim().is_empty() {
            return Err(OAuthError::Other);
        }
        self.file.save(reference.as_str(), &secret.expose())
    }

    /// Removes a provider key. Clearing an absent entry is successful.
    ///
    /// # Errors
    /// Returns a redacted error if removal fails.
    pub fn clear(&self, reference: &CredentialRef) -> Result<(), OAuthError> {
        if !credential_storage_supported() {
            return Err(OAuthError::UnsupportedPlatform);
        }
        self.file.remove(reference.as_str())
    }

    /// Reports whether a key is saved without returning its value.
    ///
    /// # Errors
    /// Returns a redacted error if the file cannot be read.
    pub fn contains(&self, reference: &CredentialRef) -> Result<bool, OAuthError> {
        if !credential_storage_supported() {
            return Err(OAuthError::UnsupportedPlatform);
        }
        Ok(self.file.load::<String>(reference.as_str())?.is_some())
    }

    /// Reads a saved key without falling back to process environment.
    ///
    /// # Errors
    /// Returns a redacted error if the credential file cannot be read.
    pub fn get(&self, reference: &CredentialRef) -> Result<Option<Secret>, OAuthError> {
        if !credential_storage_supported() {
            return Err(OAuthError::UnsupportedPlatform);
        }
        Ok(self
            .file
            .load::<String>(reference.as_str())?
            .map(Secret::new))
    }
}

impl CredentialSource for CredentialFileStore {
    fn resolve(&self, reference: &CredentialRef) -> Result<Secret, AuthError> {
        self.get(reference)
            .map_err(AuthError::with_source)?
            .ok_or_else(AuthError::unavailable)
    }
}

impl fmt::Debug for CredentialFileStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("CredentialFileStore([REDACTED])")
    }
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::*;

    #[test]
    fn provider_keys_are_stored_cleared_and_never_displayed() {
        let dir = tempfile::tempdir().unwrap();
        let store = CredentialFileStore::new(&dir.path().join("private"));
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

#[cfg(all(test, not(any(unix, windows))))]
mod unsupported_tests {
    use super::*;

    #[test]
    fn file_credentials_fail_closed_while_draft_credentials_remain_in_memory() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("credentials.json");
        std::fs::write(&path, b"synthetic preserved credential bytes").unwrap();
        let store = CredentialFileStore::new(directory.path());
        let reference = CredentialRef::from("synthetic-reference");

        assert!(matches!(
            store.set(&reference, &Secret::new("")),
            Err(OAuthError::UnsupportedPlatform)
        ));
        assert!(matches!(
            store.set(&reference, &Secret::new("synthetic-secret")),
            Err(OAuthError::UnsupportedPlatform)
        ));
        assert!(matches!(
            store.contains(&reference),
            Err(OAuthError::UnsupportedPlatform)
        ));
        assert!(matches!(
            store.get(&reference),
            Err(OAuthError::UnsupportedPlatform)
        ));
        assert!(matches!(
            store.clear(&reference),
            Err(OAuthError::UnsupportedPlatform)
        ));
        let error = match store.resolve(&reference) {
            Err(error) => error,
            Ok(_) => panic!("unsupported file credentials must not resolve"),
        };
        assert!(matches!(
            error
                .source()
                .and_then(|source| source.downcast_ref::<OAuthError>()),
            Some(OAuthError::UnsupportedPlatform)
        ));

        let draft = DraftCredentialSource::new(Arc::new(Secret::new("synthetic-preview")));
        assert_eq!(
            draft.resolve(&reference).unwrap().expose(),
            "synthetic-preview"
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"synthetic preserved credential bytes"
        );
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}
