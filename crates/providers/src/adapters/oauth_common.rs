//! What the Claude and ChatGPT sign-in flows share: one error type and PKCE values.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    error::Error as StdError,
    fmt,
    sync::{Arc, Mutex, OnceLock},
};
use thiserror::Error;
use tokio::sync::Mutex as AsyncMutex;

/// Runs a credential mutation only while its owning operation remains current.
pub type CredentialCommit = Arc<
    dyn Fn(Box<dyn FnOnce() -> Result<(), OAuthError> + Send>) -> Result<(), OAuthError>
        + Send
        + Sync,
>;

/// A redacted sign-in failure. Diagnostics stay in the source chain, never in the message.
#[derive(Clone, Error)]
pub enum OAuthError {
    /// The OAuth endpoint explicitly rejected this request.
    #[error("sign-in failed")]
    Refused {
        status: u16,
        code: Option<&'static str>,
    },
    /// An OAuth or validation step failed.
    #[error("sign-in failed")]
    Other,
    /// The fixed loopback callback port is held by another process.
    #[error("sign-in callback port is in use")]
    CallbackPortInUse,
    /// The user explicitly declined the provider's OAuth consent screen.
    #[error("sign-in was cancelled")]
    UserCancelled,
    /// The returned or pasted state does not belong to this sign-in attempt.
    #[error("sign-in state did not match")]
    StateMismatch,
    /// The pasted text is not a sign-in code.
    #[error("sign-in code was not recognized")]
    InvalidPastedCode,
    /// The token endpoint answered a renewal with something other than a token, such as a captive
    /// portal page, so it judged nothing.
    #[error("sign-in failed")]
    NotAToken(#[source] Arc<serde_json::Error>),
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
    /// Whether the user explicitly declined OAuth consent.
    #[must_use]
    pub const fn is_user_cancelled(&self) -> bool {
        matches!(self, Self::UserCancelled)
    }

    /// Whether the returned or pasted state belongs to a different attempt.
    #[must_use]
    pub const fn is_state_mismatch(&self) -> bool {
        matches!(self, Self::StateMismatch)
    }

    /// Whether the pasted text could not be read as a sign-in code.
    #[must_use]
    pub const fn is_invalid_pasted_code(&self) -> bool {
        matches!(self, Self::InvalidPastedCode)
    }

    /// Whether the provider's token endpoint refused the authorization code.
    #[must_use]
    pub const fn is_exchange_refused(&self) -> bool {
        matches!(self, Self::Refused { .. })
    }

    /// Whether the fixed loopback callback port was already taken.
    #[must_use]
    pub const fn is_callback_port_in_use(&self) -> bool {
        matches!(self, Self::CallbackPortInUse)
    }

    /// The retryable error for a refresh that failed without the sign-in being judged: the
    /// token endpoint was unreachable, busy or broken. `None` means sign in again.
    pub(super) fn temporary_provider_error(&self) -> Option<crate::ProviderError> {
        use crate::ProviderError;
        match self {
            Self::Refused { status: 429, .. } => {
                Some(ProviderError::RateLimited { retry_after: None })
            }
            Self::Refused { status, .. } if *status == 408 || *status >= 500 => {
                Some(ProviderError::Transient)
            }
            Self::NotAToken(_) => Some(ProviderError::with_source(
                crate::FailureKind::Transient,
                self.clone(),
            )),
            Self::OtherCause(cause) => cause
                .downcast_ref::<reqwest::Error>()
                .filter(|error| {
                    error.is_request() || error.is_body() || error.is_decode() || error.is_timeout()
                })
                .map(|_| ProviderError::with_source(crate::FailureKind::Transient, self.clone())),
            _ => None,
        }
    }

    /// The provider error for a token refresh that did not give a token.
    pub(super) fn into_refresh_error(self) -> crate::ProviderError {
        use crate::ProviderError;
        self.temporary_provider_error()
            .unwrap_or_else(|| match self {
                Self::Refused { status, code } => {
                    ProviderError::oauth_refresh_error(status, code.map(str::to_owned))
                }
                source => ProviderError::with_source(crate::FailureKind::Authentication, source),
            })
    }

    pub(super) fn with_source<E>(error: E) -> Self
    where
        E: StdError + Send + Sync + 'static,
    {
        Self::OtherCause(Arc::new(error))
    }
}

/// Records how renewing a saved sign-in ended, so a failed run can be explained afterwards.
/// `failure` is `None` for a renewal that worked. No token or account reaches the log.
pub(super) fn log_renewal(started_at: std::time::Instant, failure: Option<&OAuthError>) {
    let outcome = match failure {
        None => "renewed".to_owned(),
        Some(error) if error.temporary_provider_error().is_some() => "unreachable".to_owned(),
        Some(OAuthError::Refused { status, .. }) => format!("refused_{status}"),
        Some(_) => "unreadable".to_owned(),
    };
    tracing::info!(name: "hull.timing.sign_in_renewal",
        reason = outcome.as_str(),
        elapsed_ms = started_at.elapsed().as_millis(),
        "saved sign-in renewal ended"
    );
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

/// Per-credential in-process lock holding the credential's sign-in epoch.
pub(super) type ProfileLock = AsyncMutex<u64>;
static PROFILE_LOCKS: OnceLock<Mutex<HashMap<String, Arc<ProfileLock>>>> = OnceLock::new();

/// Returns the process-wide lock for one credential key, creating it on first use.
pub(super) fn profile_lock(key: &str) -> Arc<ProfileLock> {
    let mut locks = PROFILE_LOCKS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Arc::clone(
        locks
            .entry(key.to_owned())
            .or_insert_with(|| Arc::new(AsyncMutex::new(0))),
    )
}
