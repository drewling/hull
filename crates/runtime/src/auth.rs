//! Hull-owned provider authentication orchestration for the command line.
//!
//! OAuth tokens remain in the provider managers' dedicated Keychain namespaces. This module
//! stores only the opaque credential reference associated with a configured route.

use hull_providers::{
    CredentialRef,
    adapters::{AnthropicOAuthSessionManager, OpenAiSiwcSessionManager, RevocationOutcome},
};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    future::Future,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use thiserror::Error;

const AUTH_FILE: &str = "provider-auth.json";
const AUTH_FILE_VERSION: u32 = 1;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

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

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuthStatus {
    pub provider: AuthProvider,
    pub signed_in: bool,
    pub expires_at_unix_seconds: Option<u64>,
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
    KeychainAccessDenied,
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

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AuthCommand {
    Login {
        provider: AuthProvider,
        route: Option<String>,
    },
    Status {
        check: bool,
    },
    Logout {
        provider: AuthProvider,
        route: Option<String>,
    },
}

/// Parses only the `hull auth` command family. Provider selection is exact and never infers
/// credentials from a shell environment variable.
///
/// # Errors
/// Returns an error when the command does not match the supported auth grammar.
pub fn parse_args(args: &[String]) -> Result<AuthCommand, AuthError> {
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["auth", "status"] => Ok(AuthCommand::Status { check: false }),
        ["auth", "status", "--check"] => Ok(AuthCommand::Status { check: true }),
        ["auth", "login"] => Err(AuthError::MissingProvider { command: "login" }),
        ["auth", "login", provider] => Ok(AuthCommand::Login {
            provider: AuthProvider::parse(provider)?,
            route: None,
        }),
        ["auth", "login", provider, "--route", route] => Ok(AuthCommand::Login {
            provider: AuthProvider::parse(provider)?,
            route: Some((*route).to_owned()),
        }),
        ["auth", "logout"] => Err(AuthError::MissingProvider { command: "logout" }),
        ["auth", "logout", provider] => Ok(AuthCommand::Logout {
            provider: AuthProvider::parse(provider)?,
            route: None,
        }),
        ["auth", "logout", provider, "--route", route] => Ok(AuthCommand::Logout {
            provider: AuthProvider::parse(provider)?,
            route: Some((*route).to_owned()),
        }),
        _ => Err(AuthError::Usage),
    }
}

#[derive(Debug, Error)]
pub enum AuthError {
    #[error(
        "Usage: hull auth login PROVIDER [--route ID] | auth logout PROVIDER [--route ID] | auth status [--check]"
    )]
    Usage,
    #[error("missing provider for `hull auth {command}`; choose `openai` or `anthropic`")]
    MissingProvider { command: &'static str },
    #[error("unsupported provider '{0}'; choose 'openai' or 'anthropic'")]
    UnsupportedProvider(String),
    #[error("provider authentication failed; check Keychain access and try again")]
    Provider,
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
    #[error("provider settings changed during sign-in; review the selected route")]
    CredentialChanged,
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
#[serde(deny_unknown_fields)]
struct AuthMetadata {
    version: u32,
    #[serde(default)]
    revision: u64,
    profiles: BTreeMap<String, AuthProfile>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthProfile {
    provider: String,
    credential_ref: String,
}

fn metadata_path(data_dir: &Path) -> PathBuf {
    data_dir.join(AUTH_FILE)
}

fn read_metadata(data_dir: &Path) -> Result<AuthMetadata, AuthError> {
    match fs::read(metadata_path(data_dir)) {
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
            revision: 0,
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
    credential_snapshot(data_dir, provider, route_profile).map(|(credential, _)| credential)
}

/// Checks whether local route metadata contains an opaque credential reference.
///
/// This does not access the provider's credential store or Keychain.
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

fn credential_snapshot(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
) -> Result<(Option<CredentialRef>, u64), AuthError> {
    let key = profile_key(route_profile)?;
    let metadata = read_metadata(data_dir)?;
    let Some(profile) = metadata.profiles.get(key) else {
        return Ok((None, metadata.revision));
    };
    if profile.provider != provider.key() || profile.credential_ref.trim().is_empty() {
        return Err(AuthError::InvalidMetadata);
    }
    Ok((
        Some(CredentialRef::from(profile.credential_ref.as_str())),
        metadata.revision,
    ))
}

async fn credential_snapshot_async(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
) -> Result<(Option<CredentialRef>, u64), AuthError> {
    let data_dir = data_dir.to_owned();
    let route_profile = route_profile.to_owned();
    metadata_worker(move || credential_snapshot(&data_dir, provider, &route_profile)).await
}

async fn metadata_worker<T, F>(operation: F) -> Result<T, AuthError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, AuthError> + Send + 'static,
{
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(AuthError::MetadataWorker)?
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

#[cfg(test)]
fn set_credential(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
    credential_ref: &CredentialRef,
) -> Result<(), AuthError> {
    let _lock = crate::provider_connection::lock_provider_routes(data_dir)
        .map_err(AuthError::MetadataIoCause)?;
    let key = profile_key(route_profile)?.to_owned();
    let mut metadata = read_metadata(data_dir)?;
    metadata.profiles.insert(
        key,
        AuthProfile {
            provider: provider.key().to_owned(),
            credential_ref: credential_ref.as_str().to_owned(),
        },
    );
    write_metadata(data_dir, &mut metadata)
}

fn set_credential_if_unchanged(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
    expected: Option<&CredentialRef>,
    expected_revision: u64,
    credential_ref: &CredentialRef,
) -> Result<(), AuthError> {
    let _lock = crate::provider_connection::lock_provider_routes(data_dir)
        .map_err(AuthError::MetadataIoCause)?;
    let key = profile_key(route_profile)?.to_owned();
    let mut metadata = read_metadata(data_dir)?;
    if metadata.revision != expected_revision {
        return Err(AuthError::CredentialChanged);
    }
    let matches_expected = match (metadata.profiles.get(&key), expected) {
        (None, None) => true,
        (Some(profile), Some(expected)) => {
            profile.provider == provider.key() && profile.credential_ref == expected.as_str()
        }
        _ => false,
    };
    if !matches_expected {
        return Err(AuthError::CredentialChanged);
    }
    metadata.profiles.insert(
        key,
        AuthProfile {
            provider: provider.key().to_owned(),
            credential_ref: credential_ref.as_str().to_owned(),
        },
    );
    write_metadata(data_dir, &mut metadata)
}

fn write_metadata(data_dir: &Path, metadata: &mut AuthMetadata) -> Result<(), AuthError> {
    metadata.revision = metadata
        .revision
        .checked_add(1)
        .ok_or(AuthError::InvalidMetadata)?;
    let bytes = serde_json::to_vec(metadata).map_err(AuthError::SerializeMetadata)?;
    fs::create_dir_all(data_dir).map_err(AuthError::MetadataIoCause)?;
    let destination = metadata_path(data_dir);
    let temporary = data_dir.join(format!(
        ".{AUTH_FILE}.tmp-{}-{}",
        std::process::id(),
        TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| {
        let mut file = options
            .open(&temporary)
            .map_err(AuthError::MetadataIoCause)?;
        file.write_all(&bytes).map_err(AuthError::MetadataIoCause)?;
        file.sync_all().map_err(AuthError::MetadataIoCause)?;
        fs::rename(&temporary, &destination).map_err(AuthError::MetadataIoCause)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
async fn set_credential_async(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
    credential_ref: &CredentialRef,
) -> Result<(), AuthError> {
    let data_dir = data_dir.to_owned();
    let route_profile = route_profile.to_owned();
    let credential_ref = credential_ref.as_str().to_owned();
    metadata_worker(move || {
        let credential_ref = CredentialRef::from(credential_ref.as_str());
        set_credential(&data_dir, provider, &route_profile, &credential_ref)
    })
    .await
}

async fn set_credential_if_unchanged_async(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
    expected: Option<CredentialRef>,
    expected_revision: u64,
    credential_ref: &CredentialRef,
) -> Result<(), AuthError> {
    let data_dir = data_dir.to_owned();
    let route_profile = route_profile.to_owned();
    let credential_ref = credential_ref.as_str().to_owned();
    metadata_worker(move || {
        let credential_ref = CredentialRef::from(credential_ref.as_str());
        set_credential_if_unchanged(
            &data_dir,
            provider,
            &route_profile,
            expected.as_ref(),
            expected_revision,
            &credential_ref,
        )
    })
    .await
}

#[cfg(test)]
fn remove_credential(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
    expected: &CredentialRef,
    expected_revision: u64,
) -> Result<(), AuthError> {
    let _lock = crate::provider_connection::lock_provider_routes(data_dir)
        .map_err(AuthError::MetadataIoCause)?;
    remove_credential_locked(
        data_dir,
        provider,
        route_profile,
        expected,
        expected_revision,
    )
}

fn remove_credential_locked(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
    expected: &CredentialRef,
    expected_revision: u64,
) -> Result<(), AuthError> {
    let key = profile_key(route_profile)?.to_owned();
    let mut metadata = read_metadata(data_dir)?;
    if metadata.revision != expected_revision {
        return Err(AuthError::CredentialChanged);
    }
    if !metadata.profiles.get(&key).is_some_and(|profile| {
        profile.provider == provider.key() && profile.credential_ref == expected.as_str()
    }) {
        return Err(AuthError::CredentialChanged);
    }
    metadata.profiles.remove(&key);
    write_metadata(data_dir, &mut metadata)
}

#[cfg(test)]
async fn remove_credential_async(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
    credential_ref: &CredentialRef,
    expected_revision: u64,
) -> Result<(), AuthError> {
    let data_dir = data_dir.to_owned();
    let route_profile = route_profile.to_owned();
    let credential_ref = credential_ref.to_owned();
    metadata_worker(move || {
        remove_credential(
            &data_dir,
            provider,
            &route_profile,
            &credential_ref,
            expected_revision,
        )
    })
    .await
}

/// Run the provider-owned OAuth browser flow, then atomically bind the resulting reference to a
/// route profile. The authorization URL and all tokens are intentionally never printed.
///
/// # Errors
/// Returns a redacted error for Keychain, provider, browser, profile, or metadata failures.
pub async fn login(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
) -> Result<(), AuthError> {
    let (existing, expected_revision) =
        credential_snapshot_async(data_dir, provider, route_profile).await?;
    let credential = match provider {
        AuthProvider::OpenAi => {
            let sessions = Arc::new(
                OpenAiSiwcSessionManager::new_with_lock_root(data_dir.join("oauth-refresh-locks"))
                    .map_err(|_| AuthError::Provider)?,
            );
            let attempt = sessions
                .begin_sign_in(existing.clone())
                .await
                .map_err(|_| AuthError::Provider)?;
            open_browser(attempt.authorization_url().as_str()).await?;
            sessions
                .complete_sign_in(attempt)
                .await
                .map_err(|_| AuthError::Provider)?
        }
        AuthProvider::Anthropic => {
            let sessions = Arc::new(
                AnthropicOAuthSessionManager::new_with_lock_root(
                    data_dir.join("oauth-refresh-locks"),
                )
                .map_err(|_| AuthError::Provider)?,
            );
            let reference = existing
                .clone()
                .unwrap_or_else(|| CredentialRef::from(route_profile));
            let attempt = sessions
                .begin_sign_in(reference.clone())
                .await
                .map_err(|_| AuthError::Provider)?;
            open_browser(attempt.authorization_url().as_str()).await?;
            sessions
                .complete_sign_in(attempt)
                .await
                .map_err(|_| AuthError::Provider)?;
            reference
        }
    };
    set_credential_if_unchanged_async(
        data_dir,
        provider,
        route_profile,
        existing,
        expected_revision,
        &credential,
    )
    .await
}

/// Read local session expiry without refreshing or printing account/token data.
///
/// # Errors
/// Returns a redacted error for Keychain, provider, profile, or metadata failures.
pub async fn status(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
) -> Result<AuthStatus, AuthError> {
    let credential = credential_for_async(data_dir, provider, route_profile).await?;
    let expires_at_unix_seconds = match (provider, credential.as_ref()) {
        (AuthProvider::OpenAi, Some(reference)) => Some(
            OpenAiSiwcSessionManager::new_with_lock_root(data_dir.join("oauth-refresh-locks"))
                .map_err(|_| AuthError::Provider)?
                .session_expires_at(reference)
                .await
                .map_err(|_| AuthError::Provider)?,
        )
        .flatten(),
        (AuthProvider::Anthropic, Some(reference)) => Some(
            AnthropicOAuthSessionManager::new_with_lock_root(data_dir.join("oauth-refresh-locks"))
                .map_err(|_| AuthError::Provider)?
                .session_expires_at(reference)
                .await
                .map_err(|_| AuthError::Provider)?,
        )
        .flatten(),
        (_, None) => None,
    };
    Ok(AuthStatus {
        provider,
        signed_in: expires_at_unix_seconds.is_some(),
        expires_at_unix_seconds,
    })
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
    let state = match credential_for_async(data_dir, provider, route_profile).await {
        Ok(None) => OAuthCredentialObservationState::NoSavedSession,
        Err(error) => classify_auth_error(&error),
        Ok(Some(reference)) => {
            let result = match provider {
                AuthProvider::OpenAi => {
                    let manager = OpenAiSiwcSessionManager::new_with_lock_root(
                        data_dir.join("oauth-refresh-locks"),
                    );
                    match manager {
                        Ok(manager) => manager
                            .session_expires_at(&reference)
                            .await
                            .map_err(|error| error.is_keychain_denied()),
                        Err(_) => Err(false),
                    }
                }
                AuthProvider::Anthropic => {
                    let manager = AnthropicOAuthSessionManager::new_with_lock_root(
                        data_dir.join("oauth-refresh-locks"),
                    );
                    match manager {
                        Ok(manager) => manager
                            .session_expires_at(&reference)
                            .await
                            .map_err(|error| error.is_keychain_denied()),
                        Err(_) => Err(false),
                    }
                }
            };
            match result {
                Ok(None) => OAuthCredentialObservationState::NoSavedSession,
                Ok(Some(expires_at)) => session_state(expires_at, observed_at_unix_seconds),
                Err(keychain_denied) => classify_lookup_error(keychain_denied),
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

fn classify_lookup_error(keychain_denied: bool) -> OAuthCredentialObservationState {
    if keychain_denied {
        OAuthCredentialObservationState::LookupUnavailable {
            reason: CredentialLookupUnavailable::KeychainAccessDenied,
        }
    } else {
        OAuthCredentialObservationState::LookupUnavailable {
            reason: CredentialLookupUnavailable::CredentialStateUnavailable,
        }
    }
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
/// Returns a redacted error for Keychain, provider, profile, or metadata failures.
pub async fn logout(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
) -> Result<(), AuthError> {
    let data_dir = data_dir.to_owned();
    let route_profile = route_profile.to_owned();
    let sign_out_data_dir = data_dir.clone();
    let task = spawn_logout_operation(
        data_dir,
        provider,
        route_profile,
        move |reference| async move {
            match provider {
                AuthProvider::OpenAi => {
                    let outcome = OpenAiSiwcSessionManager::new_with_lock_root(
                        sign_out_data_dir.join("oauth-refresh-locks"),
                    )
                    .map_err(|_| AuthError::Provider)?
                    .sign_out(&reference)
                    .await
                    .map_err(|_| AuthError::Provider)?;
                    if outcome == RevocationOutcome::NotConfirmed {
                        return Err(AuthError::RevocationUnconfirmed);
                    }
                }
                AuthProvider::Anthropic => {
                    AnthropicOAuthSessionManager::new_with_lock_root(
                        sign_out_data_dir.join("oauth-refresh-locks"),
                    )
                    .map_err(|_| AuthError::Provider)?
                    .sign_out(&reference)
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
    F: FnOnce(CredentialRef) -> Fut + Send + 'static,
    Fut: Future<Output = Result<(), AuthError>> + Send + 'static,
{
    tokio::spawn(async move { logout_operation(data_dir, provider, route_profile, sign_out).await })
}

async fn logout_operation<F, Fut>(
    data_dir: PathBuf,
    provider: AuthProvider,
    route_profile: String,
    sign_out: F,
) -> Result<(), AuthError>
where
    F: FnOnce(CredentialRef) -> Fut,
    Fut: Future<Output = Result<(), AuthError>>,
{
    let data_dir_for_lock = data_dir.clone();
    let route_profile_for_lock = route_profile.clone();
    let (reference, expected_revision, lock) = metadata_worker(move || {
        let lock = crate::provider_connection::lock_provider_routes(&data_dir_for_lock)
            .map_err(AuthError::MetadataIoCause)?;
        let (reference, revision) =
            credential_snapshot(&data_dir_for_lock, provider, &route_profile_for_lock)?;
        Ok((reference, revision, lock))
    })
    .await?;
    let Some(reference) = reference else {
        return Ok(());
    };
    let sign_out_result = sign_out(reference.clone()).await;
    match sign_out_result {
        Err(AuthError::RevocationUnconfirmed) => {
            metadata_worker(move || {
                let _lock = lock;
                remove_credential_locked(
                    &data_dir,
                    provider,
                    &route_profile,
                    &reference,
                    expected_revision,
                )
            })
            .await?;
            Err(AuthError::RevocationUnconfirmed)
        }
        Err(_) => Err(AuthError::LogoutIncomplete),
        Ok(()) => {
            metadata_worker(move || {
                let _lock = lock;
                remove_credential_locked(
                    &data_dir,
                    provider,
                    &route_profile,
                    &reference,
                    expected_revision,
                )
            })
            .await
        }
    }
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
        .map_err(AuthError::BrowserWorker)?
        .map_err(|_| AuthError::Browser)?
        .then_some(())
        .ok_or(AuthError::Browser)
}

fn launch_browser(url: &str) -> Result<bool, std::io::Error> {
    #[cfg(target_os = "macos")]
    let mut command = Command::new("open");
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = Command::new("rundll32.exe");
        command.arg("url.dll,FileProtocolHandler");
        command
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = Command::new("xdg-open");
    let status = command
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    Ok(status.success())
}

#[cfg(test)]
mod tests {
    use super::{
        AuthCommand, AuthError, AuthProvider, CredentialLookupUnavailable, CredentialUninspectable,
        OAuthCredentialObservationState, OAuthProfileCredentialObservation, classify_auth_error,
        classify_lookup_error, credential_for_async, credential_reference_configured,
        metadata_worker, observe_oauth_profile_credentials, open_browser_with, parse_args,
        read_metadata, remove_credential_async, route_credential_reference, session_state,
        set_credential, set_credential_async, set_credential_if_unchanged, spawn_logout_operation,
    };
    use hull_providers::CredentialRef;

    #[test]
    fn provider_parser_accepts_only_supported_names() {
        assert_eq!(AuthProvider::parse("openai").unwrap(), AuthProvider::OpenAi);
        assert_eq!(
            AuthProvider::parse("anthropic").unwrap(),
            AuthProvider::Anthropic
        );
        assert!(matches!(
            AuthProvider::parse("other"),
            Err(AuthError::UnsupportedProvider(provider)) if provider == "other"
        ));
    }

    #[test]
    fn auth_parser_explains_usage_and_missing_provider() {
        let usage = parse_args(&["auth".into()]).unwrap_err();
        assert_eq!(
            usage.to_string(),
            "Usage: hull auth login PROVIDER [--route ID] | auth logout PROVIDER [--route ID] | auth status [--check]"
        );
        assert!(crate::cli::is_usage_error(&usage.to_string()));

        let missing = parse_args(&["auth".into(), "login".into()]).unwrap_err();
        assert_eq!(
            missing.to_string(),
            "missing provider for `hull auth login`; choose `openai` or `anthropic`"
        );
        assert!(crate::cli::is_usage_error(&missing.to_string()));

        let missing_logout = parse_args(&["auth".into(), "logout".into()]).unwrap_err();
        assert_eq!(
            missing_logout.to_string(),
            "missing provider for `hull auth logout`; choose `openai` or `anthropic`"
        );

        let unsupported =
            parse_args(&["auth".into(), "login".into(), "unknown".into()]).unwrap_err();
        assert_eq!(
            unsupported.to_string(),
            "unsupported provider 'unknown'; choose 'openai' or 'anthropic'"
        );
        assert!(!crate::cli::is_usage_error(&unsupported.to_string()));
    }

    #[tokio::test]
    async fn explicit_observation_reports_missing_session_with_route_identity() {
        let directory = tempfile::tempdir().unwrap();
        let observation =
            observe_oauth_profile_credentials(directory.path(), AuthProvider::OpenAi, "route-a")
                .await;

        assert_eq!(observation.route_id, "route-a");
        assert_eq!(observation.provider, AuthProvider::OpenAi);
        assert!(observation.observed_at_unix_seconds > 0);
        assert_eq!(
            observation.state,
            OAuthCredentialObservationState::NoSavedSession
        );
    }

    #[tokio::test]
    async fn cancelling_logout_waiter_does_not_skip_metadata_cleanup() {
        let directory = tempfile::tempdir().unwrap();
        let reference = CredentialRef::from("logout-cancellation-reference");
        set_credential(
            directory.path(),
            AuthProvider::Anthropic,
            "route-a",
            &reference,
        )
        .unwrap();

        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (finish_tx, finish_rx) = tokio::sync::oneshot::channel();
        let task = spawn_logout_operation(
            directory.path().to_owned(),
            AuthProvider::Anthropic,
            "route-a".to_owned(),
            move |actual_reference| async move {
                assert_eq!(actual_reference, reference);
                let _ = started_tx.send(());
                let _ = finish_rx.await;
                Ok(())
            },
        );

        started_rx.await.unwrap();
        drop(task);
        let _ = finish_tx.send(());

        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if credential_for_async(directory.path(), AuthProvider::Anthropic, "route-a")
                    .await
                    .unwrap()
                    .is_none()
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("detached logout should remove the local metadata mapping");
    }

    #[tokio::test]
    async fn logout_provider_error_preserves_mapping_for_retry() {
        let directory = tempfile::tempdir().unwrap();
        let reference = CredentialRef::from("logout-partial-reference");
        set_credential(
            directory.path(),
            AuthProvider::Anthropic,
            "route-a",
            &reference,
        )
        .unwrap();

        let result = spawn_logout_operation(
            directory.path().to_owned(),
            AuthProvider::Anthropic,
            "route-a".to_owned(),
            |_| async { Err(AuthError::Provider) },
        )
        .await
        .unwrap();

        assert!(matches!(result, Err(AuthError::LogoutIncomplete)));
        assert_eq!(
            route_credential_reference(directory.path(), AuthProvider::Anthropic, "route-a")
                .unwrap(),
            Some(reference)
        );
    }

    #[tokio::test]
    async fn unconfirmed_openai_revocation_clears_route_and_reports_uncertainty() {
        let directory = tempfile::tempdir().unwrap();
        let reference = CredentialRef::from("revocation-unconfirmed-reference");
        set_credential(
            directory.path(),
            AuthProvider::OpenAi,
            "route-a",
            &reference,
        )
        .unwrap();

        let result = spawn_logout_operation(
            directory.path().to_owned(),
            AuthProvider::OpenAi,
            "route-a".to_owned(),
            |_| async { Err(AuthError::RevocationUnconfirmed) },
        )
        .await
        .unwrap();

        assert!(matches!(result, Err(AuthError::RevocationUnconfirmed)));
        assert!(
            route_credential_reference(directory.path(), AuthProvider::OpenAi, "route-a")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn expired_access_token_does_not_claim_session_or_refresh_is_unusable() {
        assert_eq!(
            session_state(9, 10),
            OAuthCredentialObservationState::SavedSession {
                access_token_expires_at_unix_seconds: 9,
                access_token_expired: true,
            }
        );
        assert_eq!(
            session_state(11, 10),
            OAuthCredentialObservationState::SavedSession {
                access_token_expires_at_unix_seconds: 11,
                access_token_expired: false,
            }
        );
    }

    #[test]
    fn credential_lookup_failures_keep_safe_distinctions() {
        assert_eq!(
            classify_lookup_error(true),
            OAuthCredentialObservationState::LookupUnavailable {
                reason: CredentialLookupUnavailable::KeychainAccessDenied,
            }
        );
        assert_eq!(
            classify_lookup_error(false),
            OAuthCredentialObservationState::LookupUnavailable {
                reason: CredentialLookupUnavailable::CredentialStateUnavailable,
            }
        );
        assert_eq!(
            classify_auth_error(&AuthError::InvalidMetadata),
            OAuthCredentialObservationState::Uninspectable {
                reason: CredentialUninspectable::InvalidRouteMetadata,
            }
        );
    }

    #[test]
    fn observation_serialization_excludes_credentials_and_marks_expired_access_only() {
        let observation = OAuthProfileCredentialObservation {
            route_id: "route-a".to_owned(),
            provider: AuthProvider::Anthropic,
            observed_at_unix_seconds: 20,
            state: session_state(19, 20),
        };
        let value = serde_json::to_value(observation).unwrap();
        let text = value.to_string();

        assert_eq!(value["route_id"], "route-a");
        assert_eq!(value["observed_at_unix_seconds"], 20);
        assert_eq!(value["state"]["state"], "saved_session");
        assert_eq!(value["state"]["access_token_expired"], true);
        assert!(!text.contains("refresh_token"));
        assert!(!text.contains("opaque-client-ref"));
        assert!(!text.contains("refresh-token-value"));
    }

    #[test]
    fn auth_command_parser_handles_login_status_logout_and_route_selection() {
        assert_eq!(
            parse_args(&["auth".into(), "login".into(), "openai".into()]).unwrap(),
            AuthCommand::Login {
                provider: AuthProvider::OpenAi,
                route: None,
            }
        );
        assert_eq!(
            parse_args(&[
                "auth".into(),
                "login".into(),
                "anthropic".into(),
                "--route".into(),
                "claude-main".into(),
            ])
            .unwrap(),
            AuthCommand::Login {
                provider: AuthProvider::Anthropic,
                route: Some("claude-main".into()),
            }
        );
        assert_eq!(
            parse_args(&["auth".into(), "status".into()]).unwrap(),
            AuthCommand::Status { check: false }
        );
        assert_eq!(
            parse_args(&["auth".into(), "status".into(), "--check".into()]).unwrap(),
            AuthCommand::Status { check: true }
        );
        assert!(parse_args(&["auth".into(), "login".into(), "unknown".into()]).is_err());
        assert!(parse_args(&["auth".into(), "status".into(), "openai".into()]).is_err());
    }

    #[test]
    fn credential_reference_status_reads_only_local_metadata() {
        let directory = tempfile::tempdir().unwrap();
        assert!(
            !credential_reference_configured(directory.path(), AuthProvider::OpenAi, "route-a")
                .unwrap()
        );

        set_credential(
            directory.path(),
            AuthProvider::OpenAi,
            "route-a",
            &CredentialRef::from("opaque-client-ref"),
        )
        .unwrap();
        assert!(
            credential_reference_configured(directory.path(), AuthProvider::OpenAi, "route-a")
                .unwrap()
        );
    }

    #[test]
    fn auth_metadata_keeps_opaque_refs_per_route_profile() {
        let directory = tempfile::tempdir().unwrap();
        let reference = CredentialRef::from("opaque-client-ref");
        set_credential(
            directory.path(),
            AuthProvider::OpenAi,
            "route-a",
            &reference,
        )
        .unwrap();
        assert_eq!(
            route_credential_reference(directory.path(), AuthProvider::OpenAi, "route-a")
                .unwrap()
                .unwrap()
                .as_str(),
            "opaque-client-ref"
        );
        assert!(
            route_credential_reference(directory.path(), AuthProvider::Anthropic, "route-a")
                .is_err()
        );
        assert!(
            route_credential_reference(directory.path(), AuthProvider::OpenAi, "route-b")
                .unwrap()
                .is_none()
        );
        let bytes = std::fs::read(directory.path().join("provider-auth.json")).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(!text.contains("access_token"));
        assert!(!text.contains("refresh_token"));
    }

    #[test]
    fn stale_oauth_completion_cannot_replace_a_newer_route_reference() {
        let directory = tempfile::tempdir().unwrap();
        let first = CredentialRef::from("first-reference");
        let stale_completion = CredentialRef::from("stale-completion-reference");
        let other_profile = CredentialRef::from("other-profile-reference");
        set_credential(directory.path(), AuthProvider::OpenAi, "route-a", &first).unwrap();
        let expected_revision = read_metadata(directory.path()).unwrap().revision;
        // Rebinding the same opaque reference still advances metadata identity.
        set_credential(directory.path(), AuthProvider::OpenAi, "route-a", &first).unwrap();
        set_credential(
            directory.path(),
            AuthProvider::Anthropic,
            "route-b",
            &other_profile,
        )
        .unwrap();

        let result = set_credential_if_unchanged(
            directory.path(),
            AuthProvider::OpenAi,
            "route-a",
            Some(&first),
            expected_revision,
            &stale_completion,
        );

        assert!(matches!(result, Err(AuthError::CredentialChanged)));
        assert_eq!(
            route_credential_reference(directory.path(), AuthProvider::OpenAi, "route-a")
                .unwrap()
                .as_ref(),
            Some(&first)
        );
        assert_eq!(
            route_credential_reference(directory.path(), AuthProvider::Anthropic, "route-b")
                .unwrap()
                .as_ref(),
            Some(&other_profile)
        );
    }

    #[test]
    fn missing_metadata_is_empty_and_unknown_versions_are_rejected() {
        let directory = tempfile::tempdir().unwrap();
        assert!(read_metadata(directory.path()).unwrap().profiles.is_empty());
        std::fs::write(
            directory.path().join("provider-auth.json"),
            r#"{"version":9,"profiles":{}}"#,
        )
        .unwrap();
        assert!(matches!(
            read_metadata(directory.path()),
            Err(AuthError::InvalidMetadata)
        ));
    }

    #[test]
    fn malformed_auth_metadata_retains_parse_cause_without_changing_message() {
        use std::error::Error as _;

        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("provider-auth.json"), b"not json").unwrap();

        let Err(error) = read_metadata(directory.path()) else {
            panic!("malformed auth metadata should be rejected");
        };
        assert_eq!(
            error.to_string(),
            "provider authentication metadata is invalid"
        );
        assert!(
            error
                .source()
                .is_some_and(|source| { source.downcast_ref::<serde_json::Error>().is_some() })
        );
    }

    #[test]
    fn auth_metadata_io_retains_cause_without_changing_message() {
        use std::error::Error as _;

        let directory = tempfile::tempdir().unwrap();
        let not_a_directory = directory.path().join("file");
        std::fs::write(&not_a_directory, b"file").unwrap();

        let Err(error) = read_metadata(&not_a_directory) else {
            panic!("a file used as the data directory should fail");
        };
        assert_eq!(
            error.to_string(),
            "could not update provider authentication metadata"
        );
        assert!(
            error
                .source()
                .is_some_and(|source| source.downcast_ref::<std::io::Error>().is_some())
        );
    }

    #[tokio::test]
    async fn async_auth_metadata_round_trips_local_opaque_reference() {
        let directory = tempfile::tempdir().unwrap();
        let reference = CredentialRef::from("local-opaque-ref");

        set_credential_async(
            directory.path(),
            AuthProvider::OpenAi,
            "route-local",
            &reference,
        )
        .await
        .unwrap();
        assert_eq!(
            credential_for_async(directory.path(), AuthProvider::OpenAi, "route-local")
                .await
                .unwrap()
                .unwrap()
                .as_str(),
            "local-opaque-ref"
        );
        let expected_revision = read_metadata(directory.path()).unwrap().revision;
        remove_credential_async(
            directory.path(),
            AuthProvider::OpenAi,
            "route-local",
            &reference,
            expected_revision,
        )
        .await
        .unwrap();
        assert!(
            credential_for_async(directory.path(), AuthProvider::OpenAi, "route-local")
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn auth_worker_panic_retains_join_source_and_sanitized_text() {
        use std::error::Error as _;

        let error = metadata_worker::<(), _>(|| panic!("worker detail must remain internal"))
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "could not update provider authentication metadata"
        );
        assert!(
            error
                .source()
                .is_some_and(|source| source.downcast_ref::<tokio::task::JoinError>().is_some())
        );
    }

    #[tokio::test]
    async fn browser_worker_uses_injected_local_launcher_and_sanitizes_failure() {
        open_browser_with("https://example.invalid".to_owned(), |url| {
            assert_eq!(url, "https://example.invalid");
            Ok(true)
        })
        .await
        .unwrap();

        let error = open_browser_with("ignored".to_owned(), |_| {
            Err(std::io::Error::other("local launcher detail"))
        })
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "could not open the system browser");
    }
}
