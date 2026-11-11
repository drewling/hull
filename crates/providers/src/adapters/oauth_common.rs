//! What the Claude and ChatGPT sign-in flows share: one error type, PKCE values and a Keychain
//! service that holds one record per account.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use keyring_core::{Entry, api::CredentialStore};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{error::Error as StdError, ffi::OsString, fmt, sync::Arc};
use thiserror::Error;

/// A redacted sign-in failure. Diagnostics stay in the source chain, never in the message.
#[derive(Clone, Error)]
pub enum OAuthError {
    /// A keychain access failure with its original diagnostic retained as a source.
    #[error("sign-in failed")]
    KeychainDeniedCause(#[source] Arc<dyn StdError + Send + Sync>),
    /// An OAuth, validation, or unclassified Keychain operation failed.
    #[error("sign-in failed")]
    Other,
    /// The user explicitly declined the provider's OAuth consent screen.
    #[error("sign-in was cancelled")]
    UserCancelled,
    /// Claude Code has no saved login with inference access on this Mac.
    #[error("No Claude Code login found. Sign in with the claude command first.")]
    NoClaudeCodeLogin,
    /// An operation failure with its original diagnostic retained as a source.
    #[error("sign-in failed")]
    OtherCause(#[source] Arc<dyn StdError + Send + Sync>),
}

impl fmt::Debug for OAuthError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("OAuthError([REDACTED])")
    }
}

impl OAuthError {
    /// Whether the failure came from the Keychain's explicit no-storage-access category.
    #[must_use]
    pub const fn is_keychain_denied(&self) -> bool {
        matches!(self, Self::KeychainDeniedCause(_))
    }

    /// Whether the user explicitly declined OAuth consent.
    #[must_use]
    pub const fn is_user_cancelled(&self) -> bool {
        matches!(self, Self::UserCancelled)
    }

    pub(super) fn from_keyring_error(error: keyring_core::error::Error) -> Self {
        let denied = super::keychain::is_keyring_keychain_access_denied(&error);
        let source: Arc<dyn StdError + Send + Sync> = Arc::new(error);
        if denied {
            Self::KeychainDeniedCause(source)
        } else {
            Self::OtherCause(source)
        }
    }

    pub(super) fn with_source<E>(error: E) -> Self
    where
        E: StdError + Send + Sync + 'static,
    {
        Self::OtherCause(Arc::new(error))
    }
}

pub(super) fn random_value(bytes: usize) -> Result<String, OAuthError> {
    let mut value = vec![0_u8; bytes];
    getrandom::fill(&mut value).map_err(OAuthError::with_source)?;
    Ok(URL_SAFE_NO_PAD.encode(value))
}

pub(super) fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// One Keychain service. Each account holds a password string, usually a JSON record.
#[derive(Clone)]
pub(super) struct KeychainService {
    store: Arc<CredentialStore>,
    service: String,
}

impl KeychainService {
    pub(super) fn open(service: &'static str) -> Result<Self, OAuthError> {
        let service =
            namespaced_service(service, std::env::var_os("HULL_KEYCHAIN_SERVICE_SUFFIX"))?;
        #[cfg(target_os = "macos")]
        {
            let store: Arc<CredentialStore> = apple_native_keyring_store::keychain::Store::new()
                .map_err(OAuthError::from_keyring_error)?;
            Ok(Self { store, service })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = service;
            Err(OAuthError::Other)
        }
    }

    #[cfg(test)]
    pub(super) fn with_store(store: Arc<CredentialStore>, service: &'static str) -> Self {
        Self {
            store,
            service: service.to_owned(),
        }
    }

    fn entry(&self, account: &str) -> Result<Entry, OAuthError> {
        if account.trim().is_empty() {
            return Err(OAuthError::Other);
        }
        self.store
            .build(&self.service, account, None)
            .map_err(OAuthError::from_keyring_error)
    }

    pub(super) fn get(&self, account: &str) -> Result<Option<String>, OAuthError> {
        match self.entry(account)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring_core::error::Error::NoEntry) => Ok(None),
            Err(error) => Err(OAuthError::from_keyring_error(error)),
        }
    }

    pub(super) fn set(&self, account: &str, value: &str) -> Result<(), OAuthError> {
        self.entry(account)?
            .set_password(value)
            .map_err(OAuthError::from_keyring_error)
    }

    pub(super) fn remove(&self, account: &str) -> Result<(), OAuthError> {
        match self.entry(account)?.delete_credential() {
            Ok(()) | Err(keyring_core::error::Error::NoEntry) => Ok(()),
            Err(error) => Err(OAuthError::from_keyring_error(error)),
        }
    }

    pub(super) fn load<T: DeserializeOwned>(&self, account: &str) -> Result<Option<T>, OAuthError> {
        self.get(account)?
            .map(|value| serde_json::from_str(&value).map_err(OAuthError::with_source))
            .transpose()
    }

    pub(super) fn save<T: Serialize>(&self, account: &str, record: &T) -> Result<(), OAuthError> {
        let value = serde_json::to_string(record).map_err(OAuthError::with_source)?;
        self.set(account, &value)
    }
}

fn namespaced_service(service: &str, suffix: Option<OsString>) -> Result<String, OAuthError> {
    let Some(suffix) = suffix else {
        return Ok(service.to_owned());
    };
    let suffix = suffix.into_string().map_err(|_| OAuthError::Other)?;
    if suffix.trim().is_empty() {
        return Err(OAuthError::Other);
    }
    Ok(format!("{service}.{suffix}"))
}

#[cfg(test)]
mod tests;
