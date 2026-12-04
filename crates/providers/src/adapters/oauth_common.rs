//! What the Claude and ChatGPT sign-in flows share: one error type, PKCE values and a Keychain
//! service that holds one record per account.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use keyring_core::{Entry, api::CredentialStore};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{error::Error as StdError, fmt, sync::Arc};
use thiserror::Error;

/// Runs a credential mutation only while its owning operation remains current.
pub type CredentialCommit = Arc<
    dyn Fn(Box<dyn FnOnce() -> Result<(), OAuthError> + Send>) -> Result<(), OAuthError>
        + Send
        + Sync,
>;

/// A redacted sign-in failure. Diagnostics stay in the source chain, never in the message.
#[derive(Clone, Error)]
pub enum OAuthError {
    /// A keychain access failure with its original diagnostic retained as a source.
    #[error("sign-in failed")]
    KeychainDeniedCause(#[source] Arc<dyn StdError + Send + Sync>),
    /// Security.framework reports that the User default Keychain does not exist.
    #[error("sign-in failed")]
    NoDefaultKeychainCause(#[source] Arc<dyn StdError + Send + Sync>),
    /// The OAuth endpoint explicitly rejected this request.
    #[error("sign-in failed")]
    Refused {
        status: u16,
        code: Option<&'static str>,
    },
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

    /// Whether Security.framework reports that no default Keychain exists.
    #[must_use]
    pub const fn is_no_default_keychain(&self) -> bool {
        matches!(self, Self::NoDefaultKeychainCause(_))
    }

    /// Whether the user explicitly declined OAuth consent.
    #[must_use]
    pub const fn is_user_cancelled(&self) -> bool {
        matches!(self, Self::UserCancelled)
    }

    pub(super) fn from_keyring_error(error: keyring_core::error::Error) -> Self {
        if let Some(status) = super::keychain::security_status(&error) {
            tracing::warn!(status, "provider Keychain access failed");
        }
        let no_default_keychain = super::keychain::is_keyring_no_default_keychain(&error);
        let denied = super::keychain::is_keyring_keychain_access_denied(&error);
        let source: Arc<dyn StdError + Send + Sync> = Arc::new(error);
        if no_default_keychain {
            Self::NoDefaultKeychainCause(source)
        } else if denied {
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

pub(super) async fn oauth_http_error(mut response: reqwest::Response) -> OAuthError {
    let status = response.status().as_u16();
    let mut body = Vec::new();
    while body.len() < 16 * 1024 {
        let Ok(Some(chunk)) = response.chunk().await else {
            break;
        };
        if chunk.len() > 16 * 1024 - body.len() {
            break;
        }
        body.extend_from_slice(&chunk);
    }
    let value = serde_json::from_slice::<serde_json::Value>(&body).ok();
    let code = value
        .as_ref()
        .and_then(|value| value.get("error"))
        .and_then(|error| {
            error
                .as_str()
                .or_else(|| error.get("type").and_then(serde_json::Value::as_str))
        });
    let code = match code {
        Some("invalid_grant") => Some("invalid_grant"),
        Some("invalid_client") => Some("invalid_client"),
        Some("invalid_request") => Some("invalid_request"),
        Some("unauthorized_client") => Some("unauthorized_client"),
        Some("access_denied") => Some("access_denied"),
        _ => None,
    };
    OAuthError::Refused { status, code }
}

pub(super) fn token_expiry(expires_in: u64) -> Result<u64, OAuthError> {
    super::unix_now()
        .checked_add(expires_in)
        .ok_or(OAuthError::Other)
}

pub(super) fn random_value(bytes: usize) -> Result<String, OAuthError> {
    let mut value = vec![0_u8; bytes];
    getrandom::fill(&mut value).map_err(OAuthError::with_source)?;
    Ok(URL_SAFE_NO_PAD.encode(value))
}

pub(super) fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn keychain_service_name(service: &str) -> Result<String, OAuthError> {
    let suffix = match std::env::var("HULL_KEYCHAIN_SERVICE_SUFFIX") {
        Ok(suffix) => Some(suffix),
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => return Err(OAuthError::Other),
    };
    append_service_suffix(service, suffix.as_deref())
}

fn append_service_suffix(service: &str, suffix: Option<&str>) -> Result<String, OAuthError> {
    match suffix {
        None => Ok(service.to_owned()),
        Some("") => Err(OAuthError::Other),
        Some(suffix) => Ok(format!("{service}.{suffix}")),
    }
}

/// One Keychain service. Each account holds a password string, usually a JSON record.
#[derive(Clone)]
pub(super) struct KeychainService {
    store: Arc<CredentialStore>,
    service: String,
}

impl KeychainService {
    pub(super) fn open(service: &'static str) -> Result<Self, OAuthError> {
        let service = keychain_service_name(service)?;
        let store: Arc<CredentialStore> = apple_native_keyring_store::keychain::Store::new()
            .map_err(OAuthError::from_keyring_error)?;
        Ok(Self { store, service })
    }

    #[cfg(any(test, feature = "test-support"))]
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

#[cfg(test)]
mod tests {
    use super::append_service_suffix;

    #[test]
    fn suffix_namespaces_each_hull_owned_keychain_service_without_changing_defaults() {
        let services = [
            super::super::openai_siwc::KEYCHAIN_SERVICE,
            super::super::anthropic_oauth::KEYCHAIN_SERVICE,
        ];
        for service in services {
            assert!(matches!(
                append_service_suffix(service, None),
                Ok(name) if name == service
            ));
            assert!(matches!(
                append_service_suffix(service, Some("capture")),
                Ok(name) if name == format!("{service}.capture")
            ));
            assert!(append_service_suffix(service, Some("")).is_err());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn no_default_keychain_status_keeps_a_redacted_specific_class() {
        let error =
            super::OAuthError::from_keyring_error(keyring_core::error::Error::PlatformFailure(
                Box::new(security_framework::base::Error::from_code(
                    super::super::keychain::ERR_SEC_NO_DEFAULT_KEYCHAIN,
                )),
            ));

        assert!(error.is_no_default_keychain());
        assert!(!error.is_keychain_denied());
        assert_eq!(error.to_string(), "sign-in failed");
        assert_eq!(format!("{error:?}"), "OAuthError([REDACTED])");
    }
}
