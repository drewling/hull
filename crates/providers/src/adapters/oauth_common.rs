//! What the Claude and ChatGPT sign-in flows share: one error type and PKCE values.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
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
    /// The OAuth endpoint explicitly rejected this request.
    #[error("sign-in failed")]
    Refused {
        status: u16,
        code: Option<&'static str>,
    },
    /// An OAuth or validation step failed.
    #[error("sign-in failed")]
    Other,
    /// The user explicitly declined the provider's OAuth consent screen.
    #[error("sign-in was cancelled")]
    UserCancelled,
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
