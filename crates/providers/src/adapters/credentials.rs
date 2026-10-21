use crate::CredentialRef;
use std::{env, fmt};

/// Resolves a local credential reference without exposing the underlying value in diagnostics.
pub trait CredentialSource: Send + Sync {
    /// Resolve a credential reference into a secret value.
    ///
    /// # Errors
    /// Returns [`AuthError`] when the credential is unavailable.
    fn resolve(&self, reference: &CredentialRef) -> Result<Secret, AuthError>;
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
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("credential unavailable (key_REDACTED)")]
pub struct AuthError;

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
}

impl CredentialSource for EnvCredentialSource {
    fn resolve(&self, _reference: &CredentialRef) -> Result<Secret, AuthError> {
        env::var(self.variable)
            .ok()
            .filter(|value| !value.trim().is_empty())
            .map(Secret::new)
            .ok_or(AuthError)
    }
}

impl fmt::Debug for EnvCredentialSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("EnvCredentialSource([REDACTED])")
    }
}
