use std::{env, error::Error as StdError, fmt, sync::Arc};

use crate::{ProviderError, ProviderErrorClass};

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
    keychain_access_denied: bool,
}

impl AuthError {
    /// Create a credential lookup error when no underlying error is available.
    #[must_use]
    pub const fn unavailable() -> Self {
        Self {
            source: None,
            keychain_access_denied: false,
        }
    }

    pub(crate) fn with_source<E>(source: E) -> Self
    where
        E: StdError + Send + Sync + 'static,
    {
        Self {
            source: Some(Arc::new(source)),
            keychain_access_denied: false,
        }
    }

    pub(crate) fn with_source_and_keychain_access_denied<E>(source: E, denied: bool) -> Self
    where
        E: StdError + Send + Sync + 'static,
    {
        Self {
            source: Some(Arc::new(source)),
            keychain_access_denied: denied,
        }
    }

    pub(crate) const fn is_keychain_access_denied(&self) -> bool {
        self.keychain_access_denied
    }

    pub(crate) fn into_provider_error(self) -> ProviderError {
        let class = if self.is_keychain_access_denied() {
            ProviderErrorClass::CredentialStateUnavailable
        } else {
            ProviderErrorClass::Authentication
        };
        ProviderError::with_source(class, self)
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
    variable: &'static str,
}

impl EnvCredentialSource {
    #[must_use]
    pub const fn anthropic() -> Self {
        Self {
            variable: "ANTHROPIC_API_KEY",
        }
    }

    #[must_use]
    pub const fn openai() -> Self {
        Self {
            variable: "OPENAI_API_KEY",
        }
    }

    #[must_use]
    pub const fn openrouter() -> Self {
        Self {
            variable: "OPENROUTER_API_KEY",
        }
    }
}

impl CredentialSource for EnvCredentialSource {
    fn resolve(&self, _reference: &crate::CredentialRef) -> Result<Secret, AuthError> {
        let value = env::var(self.variable).map_err(AuthError::with_source)?;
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
