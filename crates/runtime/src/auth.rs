//! Hull-owned provider authentication orchestration for the command line.
//!
//! OAuth tokens remain in the provider managers' sections of the credential file. This module
//! stores only the opaque credential reference associated with a configured route.

use hull_providers::{
    CredentialRef,
    adapters::{
        AnthropicOAuthSessionManager, OAuthError, OpenAiSiwcSessionManager, PastedCodeSender,
        RevocationOutcome,
    },
};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    future::Future,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, LazyLock, Mutex},
};
use thiserror::Error;

/// Whether this platform enables protected provider credentials and sign-in.
pub use hull_providers::adapters::credential_storage_supported;

const AUTH_FILE: &str = "provider-auth.json";
const AUTH_FILE_VERSION: u32 = 1;
mod metadata;
#[cfg(test)]
use metadata::set_credential;
pub(crate) use metadata::{AuthReceipt, begin_auth_receipt, set_credential_async};
use metadata::{guarded_commit, metadata_worker, remove_credential};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthProvider {
    #[serde(rename = "openai")]
    OpenAi,
    #[serde(rename = "anthropic")]
    Anthropic,
}

impl AuthProvider {
    /// Parse a supported Hull OAuth provider name.
    ///
    /// # Errors
    /// Returns `UnsupportedProvider` for all other names.
    pub fn parse(value: &str) -> Result<Self, AuthError> {
        match value {
            "openai" => Ok(Self::OpenAi),
            "anthropic" => Ok(Self::Anthropic),
            _ => Err(AuthError::UnsupportedProvider(value.to_owned())),
        }
    }

    const fn key(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
        }
    }
}

/// Safe outcome of inspecting one configured OAuth route's local credential state.
///
/// This is a local snapshot, not proof that a provider request will succeed. In particular, an
/// expired access-token timestamp does not establish whether a refresh credential exists or can
/// be used.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum OAuthCredentialObservationState {
    NoSavedSession,
    SavedSession {
        access_token_expires_at_unix_seconds: u64,
        access_token_expired: bool,
    },
    LookupUnavailable {
        reason: CredentialLookupUnavailable,
    },
    Uninspectable {
        reason: CredentialUninspectable,
    },
}

/// Safe, non-secret reason a provider credential lookup could not complete.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialLookupUnavailable {
    UnsupportedPlatform,
    CredentialStateUnavailable,
}

/// Safe reason a route's credential state could not be classified.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialUninspectable {
    InvalidRouteMetadata,
    LocalMetadataUnavailable,
    ProviderLookupUnavailable,
}

/// Route-identified local credential observation from an explicit status request.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct OAuthProfileCredentialObservation {
    pub route_id: String,
    pub provider: AuthProvider,
    pub observed_at_unix_seconds: u64,
    pub state: OAuthCredentialObservationState,
}

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("provider credentials and sign-in are unavailable on this platform")]
    UnsupportedPlatform,
    #[error("unsupported provider '{0}'; choose 'openai' or 'anthropic'")]
    UnsupportedProvider(String),
    #[error("provider authentication failed; try again")]
    Provider,
    #[error("sign-in callback port 1455 is in use")]
    CallbackPortInUse,
    #[error("provider sign-in was denied")]
    SignInDenied,
    #[error("sign-in state did not match this attempt")]
    SignInStateMismatch,
    #[error("sign-in code was not recognized")]
    SignInCodeInvalid,
    #[error("provider refused the sign-in code")]
    SignInExchangeRefused,
    #[error("could not confirm provider sign-out; the route remains saved for retry")]
    LogoutIncomplete,
    #[error("OpenAI local sign-out completed, but remote revocation could not be confirmed")]
    RevocationUnconfirmed,
    #[error("could not open the system browser")]
    Browser,
    #[error("could not open the system browser")]
    BrowserWorker(#[source] tokio::task::JoinError),
    #[error("provider route profile is not configured")]
    ProfileNotConfigured,
    #[error("provider authentication metadata is invalid")]
    InvalidMetadata,
    #[error("provider authentication metadata is invalid")]
    InvalidMetadataJson(#[source] serde_json::Error),
    #[error("provider authentication metadata is invalid")]
    SerializeMetadata(#[source] serde_json::Error),
    #[error("could not update provider authentication metadata")]
    MetadataIo,
    #[error("could not update provider authentication metadata")]
    MetadataIoCause(#[source] std::io::Error),
    #[error("could not update provider authentication metadata")]
    MetadataWorker(#[source] tokio::task::JoinError),
}

#[derive(Serialize, Deserialize)]
struct AuthMetadata {
    version: u32,
    profiles: BTreeMap<String, AuthProfile>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthProfile {
    provider: String,
    credential_ref: String,
}

fn read_metadata(data_dir: &Path) -> Result<AuthMetadata, AuthError> {
    match fs::read(data_dir.join(AUTH_FILE)) {
        Ok(bytes) => {
            let metadata: AuthMetadata =
                serde_json::from_slice(&bytes).map_err(AuthError::InvalidMetadataJson)?;
            if metadata.version != AUTH_FILE_VERSION {
                return Err(AuthError::InvalidMetadata);
            }
            Ok(metadata)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(AuthMetadata {
            version: AUTH_FILE_VERSION,
            profiles: BTreeMap::new(),
        }),
        Err(error) => Err(AuthError::MetadataIoCause(error)),
    }
}

fn profile_key(route_profile: &str) -> Result<&str, AuthError> {
    if route_profile.is_empty()
        || route_profile.len() > 128
        || !route_profile
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(AuthError::ProfileNotConfigured);
    }
    Ok(route_profile)
}

/// Resolve only the opaque Hull profile reference for a configured OAuth route.
///
/// This is crate-private so host route loading can select the provider adapter without exposing
/// credential material or inventing a second credential resolver.
pub(crate) fn route_credential_reference(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
) -> Result<Option<CredentialRef>, AuthError> {
    let key = profile_key(route_profile)?;
    let Some(profile) = read_metadata(data_dir)?.profiles.remove(key) else {
        return Ok(None);
    };
    if profile.provider != provider.key() || profile.credential_ref.trim().is_empty() {
        return Err(AuthError::InvalidMetadata);
    }
    Ok(Some(CredentialRef::from(profile.credential_ref.as_str())))
}

/// Checks whether local route metadata contains an opaque credential reference.
///
/// This does not read the credential file.
///
/// # Errors
/// Returns an error if the local credential metadata is invalid or unavailable.
pub fn credential_reference_configured(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
) -> Result<bool, AuthError> {
    route_credential_reference(data_dir, provider, route_profile)
        .map(|reference| reference.is_some())
}

async fn credential_for_async(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
) -> Result<Option<CredentialRef>, AuthError> {
    let data_dir = data_dir.to_owned();
    let route_profile = route_profile.to_owned();
    metadata_worker(move || route_credential_reference(&data_dir, provider, &route_profile)).await
}

// Keep diagnostics to fixed stage/class fields; never format OAuth causes or request data.
fn log_auth_failure(stage: &'static str, error_class: &'static str) {
    tracing::warn!(stage, error_class, "provider sign-in step failed");
}

fn complete_failure(error: &OAuthError) -> AuthError {
    if error.is_user_cancelled() {
        AuthError::SignInDenied
    } else if error.is_state_mismatch() {
        AuthError::SignInStateMismatch
    } else if error.is_invalid_pasted_code() {
        AuthError::SignInCodeInvalid
    } else if error.is_exchange_refused() {
        log_auth_failure("complete", "refused");
        AuthError::SignInExchangeRefused
    } else {
        provider_auth_failure("complete", error)
    }
}

fn provider_auth_failure(stage: &'static str, _error: &OAuthError) -> AuthError {
    if matches!(_error, OAuthError::UnsupportedPlatform) {
        return AuthError::UnsupportedPlatform;
    }
    log_auth_failure(stage, "other");
    AuthError::Provider
}

/// Run the provider-owned OAuth browser flow, then atomically bind the resulting reference to a
/// route profile. The authorization URL and all tokens are intentionally never printed.
///
/// # Errors
/// Returns a redacted error for credential, provider, browser, profile, or metadata failures.
pub async fn login(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
) -> Result<(), AuthError> {
    if !credential_storage_supported() {
        return Err(AuthError::UnsupportedPlatform);
    }
    let receipt = &begin_auth_receipt(data_dir, route_profile)?;
    let existing = credential_for_async(data_dir, provider, route_profile)
        .await
        .inspect_err(|_| log_auth_failure("metadata", "read_failed"))?;
    let credential = match provider {
        AuthProvider::OpenAi => {
            let sessions = Arc::new(
                OpenAiSiwcSessionManager::new(data_dir)
                    .map_err(|error| provider_auth_failure("manager", &error))?,
            );
            let attempt = sessions.begin_sign_in(existing).await.map_err(|error| {
                if error.is_callback_port_in_use() {
                    AuthError::CallbackPortInUse
                } else {
                    provider_auth_failure("begin", &error)
                }
            })?;
            open_browser(attempt.authorization_url().as_str()).await?;
            sessions
                .complete_sign_in(attempt, Some(guarded_commit(receipt)))
                .await
                .map_err(|error| complete_failure(&error))?
        }
        AuthProvider::Anthropic => {
            let reference = existing.unwrap_or_else(|| CredentialRef::from(route_profile));
            login_anthropic(data_dir, route_profile, &reference, guarded_commit(receipt)).await?;
            reference
        }
    };
    set_credential_async(data_dir, provider, route_profile, &credential, receipt)
        .await
        .inspect_err(|_| log_auth_failure("metadata", "write_failed"))
}

/// Anthropic sign-ins waiting for the browser, by route, so a pasted code can finish one.
static WAITING_SIGN_INS: LazyLock<Mutex<HashMap<String, PastedCodeSender>>> =
    LazyLock::new(Mutex::default);

fn waiting_sign_ins() -> std::sync::MutexGuard<'static, HashMap<String, PastedCodeSender>> {
    WAITING_SIGN_INS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct WaitingSignIn(String);

impl Drop for WaitingSignIn {
    fn drop(&mut self) {
        waiting_sign_ins().remove(&self.0);
    }
}

/// Finishes the Anthropic sign-in waiting on this route with text pasted from the browser: the
/// `code#state` shown by the console or the address of the redirect page. Returns false when no
/// sign-in is waiting or it already received a code. The outcome arrives through `login`.
pub fn submit_sign_in_code(route_profile: &str, text: String) -> bool {
    let sender = waiting_sign_ins().get(route_profile).cloned();
    sender.is_some_and(|sender| sender.submit(text))
}

async fn login_anthropic(
    data_dir: &Path,
    route_profile: &str,
    reference: &CredentialRef,
    commit: hull_providers::adapters::CredentialCommit,
) -> Result<(), AuthError> {
    let sessions = Arc::new(
        AnthropicOAuthSessionManager::new(data_dir)
            .map_err(|error| provider_auth_failure("manager", &error))?,
    );
    let attempt = sessions
        .begin_sign_in(reference.clone())
        .await
        .map_err(|error| provider_auth_failure("begin", &error))?;
    waiting_sign_ins().insert(route_profile.to_owned(), attempt.code_sender());
    let _waiting = WaitingSignIn(route_profile.to_owned());
    open_browser(attempt.authorization_url().as_str()).await?;
    sessions
        .complete_sign_in(attempt, Some(commit))
        .await
        .map_err(|error| complete_failure(&error))?;
    Ok(())
}

/// Observe local credential state for one explicitly identified OAuth route.
///
/// The lookup is read-only and never refreshes credentials or makes a provider request. Errors
/// that can be safely classified are returned in the observation rather than aborting a status
/// listing. The route and observation time travel with the result so callers can discard a stale
/// snapshot after route configuration changes.
pub async fn observe_oauth_profile_credentials(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
) -> OAuthProfileCredentialObservation {
    let observed_at_unix_seconds = unix_time_seconds();
    let safe_route_id = match profile_key(route_profile) {
        Ok(route_profile) => route_profile.to_owned(),
        Err(_) => "<invalid-route>".to_owned(),
    };
    if !credential_storage_supported() {
        return OAuthProfileCredentialObservation {
            route_id: safe_route_id,
            provider,
            observed_at_unix_seconds,
            state: OAuthCredentialObservationState::LookupUnavailable {
                reason: CredentialLookupUnavailable::UnsupportedPlatform,
            },
        };
    }
    let state = match credential_for_async(data_dir, provider, route_profile).await {
        Ok(None) => OAuthCredentialObservationState::NoSavedSession,
        Err(error) => classify_auth_error(&error),
        Ok(Some(reference)) => {
            let expires_at = match provider {
                AuthProvider::OpenAi => match OpenAiSiwcSessionManager::new(data_dir) {
                    Ok(manager) => manager.session_expires_at(&reference).await,
                    Err(error) => Err(error),
                },
                AuthProvider::Anthropic => match AnthropicOAuthSessionManager::new(data_dir) {
                    Ok(manager) => manager.session_expires_at(&reference).await,
                    Err(error) => Err(error),
                },
            };
            match expires_at {
                Ok(None) => OAuthCredentialObservationState::NoSavedSession,
                Ok(Some(expires_at)) => session_state(expires_at, observed_at_unix_seconds),
                Err(_) => OAuthCredentialObservationState::LookupUnavailable {
                    reason: CredentialLookupUnavailable::CredentialStateUnavailable,
                },
            }
        }
    };
    OAuthProfileCredentialObservation {
        route_id: safe_route_id,
        provider,
        observed_at_unix_seconds,
        state,
    }
}

fn classify_auth_error(error: &AuthError) -> OAuthCredentialObservationState {
    let reason = match error {
        AuthError::ProfileNotConfigured
        | AuthError::InvalidMetadata
        | AuthError::InvalidMetadataJson(_) => CredentialUninspectable::InvalidRouteMetadata,
        AuthError::MetadataIo | AuthError::MetadataIoCause(_) | AuthError::MetadataWorker(_) => {
            CredentialUninspectable::LocalMetadataUnavailable
        }
        _ => CredentialUninspectable::ProviderLookupUnavailable,
    };
    OAuthCredentialObservationState::Uninspectable { reason }
}

fn session_state(expires_at: u64, observed_at: u64) -> OAuthCredentialObservationState {
    OAuthCredentialObservationState::SavedSession {
        access_token_expires_at_unix_seconds: expires_at,
        access_token_expired: expires_at <= observed_at,
    }
}

fn unix_time_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

/// Sign out only the selected route profile and remove its opaque local reference.
///
/// # Errors
/// Returns a redacted error for credential, provider, profile, or metadata failures.
pub async fn logout(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
) -> Result<(), AuthError> {
    if !credential_storage_supported() {
        return Err(AuthError::UnsupportedPlatform);
    }
    let data_dir = data_dir.to_owned();
    let route_profile = route_profile.to_owned();
    let sign_out_data_dir = data_dir.clone();
    let task = spawn_logout_operation(
        data_dir,
        provider,
        route_profile,
        move |reference, commit| async move {
            match provider {
                AuthProvider::OpenAi => {
                    let outcome = OpenAiSiwcSessionManager::new(&sign_out_data_dir)
                        .map_err(|_| AuthError::Provider)?
                        .sign_out(&reference, Some(commit))
                        .await
                        .map_err(|_| AuthError::Provider)?;
                    if outcome == RevocationOutcome::NotConfirmed {
                        return Err(AuthError::RevocationUnconfirmed);
                    }
                }
                AuthProvider::Anthropic => {
                    AnthropicOAuthSessionManager::new(&sign_out_data_dir)
                        .map_err(|_| AuthError::Provider)?
                        .sign_out(&reference, Some(commit))
                        .await
                        .map_err(|_| AuthError::Provider)?;
                }
            }
            Ok(())
        },
    );
    task.await.map_err(AuthError::MetadataWorker)?
}

fn spawn_logout_operation<F, Fut>(
    data_dir: PathBuf,
    provider: AuthProvider,
    route_profile: String,
    sign_out: F,
) -> tokio::task::JoinHandle<Result<(), AuthError>>
where
    F: FnOnce(CredentialRef, hull_providers::adapters::CredentialCommit) -> Fut + Send + 'static,
    Fut: Future<Output = Result<(), AuthError>> + Send + 'static,
{
    let receipt = begin_auth_receipt(&data_dir, &route_profile);
    tokio::spawn(async move {
        logout_operation(data_dir, provider, route_profile, receipt?, sign_out).await
    })
}

async fn logout_operation<F, Fut>(
    data_dir: PathBuf,
    provider: AuthProvider,
    route_profile: String,
    receipt: AuthReceipt,
    sign_out: F,
) -> Result<(), AuthError>
where
    F: FnOnce(CredentialRef, hull_providers::adapters::CredentialCommit) -> Fut,
    Fut: Future<Output = Result<(), AuthError>>,
{
    let Some(reference) = credential_for_async(&data_dir, provider, &route_profile).await? else {
        return Ok(());
    };
    let outcome = sign_out(reference, guarded_commit(&receipt)).await;
    if matches!(outcome, Err(AuthError::RevocationUnconfirmed) | Ok(())) {
        metadata_worker(move || remove_credential(&data_dir, &route_profile, &receipt)).await?;
    }
    outcome.map_err(|error| match error {
        AuthError::RevocationUnconfirmed => error,
        _ => AuthError::LogoutIncomplete,
    })
}

async fn open_browser(url: &str) -> Result<(), AuthError> {
    open_browser_with(url.to_owned(), launch_browser).await
}

async fn open_browser_with<F>(url: String, launch: F) -> Result<(), AuthError>
where
    F: FnOnce(&str) -> Result<bool, std::io::Error> + Send + 'static,
{
    tokio::task::spawn_blocking(move || launch(&url))
        .await
        .map_err(AuthError::BrowserWorker)
        .and_then(|result| result.map_err(|_| AuthError::Browser))
        .and_then(|launched| launched.then_some(()).ok_or(AuthError::Browser))
        .inspect_err(|_| log_auth_failure("browser", "browser_open_failed"))
}

pub(crate) fn launch_browser(url: &str) -> Result<bool, std::io::Error> {
    let mut command = Command::new("open");
    let status = command
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    Ok(status.success())
}

#[cfg(test)]
mod tests;

#[cfg(all(test, not(unix)))]
mod unsupported_platform_tests {
    use super::*;

    #[tokio::test]
    async fn unsupported_auth_does_not_start_sign_in_or_change_metadata() {
        let directory = tempfile::tempdir().unwrap();
        let metadata = directory.path().join(AUTH_FILE);
        std::fs::write(&metadata, b"synthetic invalid metadata").unwrap();
        let route = format!("unsupported-auth-{}", hull_core::RunId::new());
        for provider in [AuthProvider::OpenAi, AuthProvider::Anthropic] {
            assert!(matches!(
                login(directory.path(), provider, &route).await,
                Err(AuthError::UnsupportedPlatform)
            ));
            assert!(matches!(
                logout(directory.path(), provider, &route).await,
                Err(AuthError::UnsupportedPlatform)
            ));
            let observation =
                observe_oauth_profile_credentials(directory.path(), provider, &route)
                    .await;
            assert!(matches!(
                observation.state,
                OAuthCredentialObservationState::LookupUnavailable {
                    reason: CredentialLookupUnavailable::UnsupportedPlatform
                }
            ));
        }
        assert_eq!(
            std::fs::read(&metadata).unwrap(),
            b"synthetic invalid metadata"
        );
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
        assert!(!waiting_sign_ins().contains_key(&route));
    }
}
