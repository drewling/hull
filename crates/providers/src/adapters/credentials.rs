use std::{borrow::Cow, env, error::Error as StdError, fmt, sync::Arc};

use crate::{FailureKind, ProviderError};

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
