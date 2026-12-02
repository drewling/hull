//! Hull-owned provider authentication orchestration for the command line.
//!
//! OAuth tokens remain in the provider managers' dedicated Keychain namespaces. This module
//! stores only the opaque credential reference associated with a configured route.

use hull_providers::{
    CredentialRef,
    adapters::{
        AnthropicOAuthSessionManager, OAuthError, OpenAiSiwcSessionManager, RevocationOutcome,
    },
};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{
    collections::BTreeMap,
    fs,
    future::Future,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, PoisonError},
};
use thiserror::Error;

/// Shown to the user when Claude Code has no login to import.
pub const NO_CLAUDE_CODE_LOGIN_MESSAGE: &str =
    "No Claude Code login found on this Mac. Sign in with the claude command first.";
const AUTH_FILE: &str = "provider-auth.json";
const AUTH_FILE_VERSION: u32 = 1;
struct MetadataState {
    operations: Vec<(PathBuf, String, Arc<()>)>,
}
static METADATA_WRITE_LOCK: Mutex<MetadataState> = Mutex::new(MetadataState {
    operations: Vec::new(),
});

#[derive(Clone)]
pub(crate) struct AuthReceipt {
    data_dir: PathBuf,
    profile: String,
    operation: Arc<()>,
}

impl std::fmt::Debug for AuthReceipt {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("AuthReceipt([REDACTED])")
    }
}
impl PartialEq for AuthReceipt {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.operation, &other.operation)
    }
}
impl Eq for AuthReceipt {}

pub(crate) fn begin_auth_receipt(data_dir: &Path, profile: &str) -> Result<AuthReceipt, AuthError> {
    let profile = profile_key(profile)?.to_owned();
    let mut state = METADATA_WRITE_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let operation = Arc::new(());
    state
        .operations
        .retain(|(dir, key, _)| dir != data_dir || key != &profile);
    state
        .operations
        .push((data_dir.to_path_buf(), profile.clone(), operation.clone()));
    Ok(AuthReceipt {
        data_dir: data_dir.to_owned(),
        profile,
        operation,
    })
}

fn guarded_commit(receipt: &AuthReceipt) -> hull_providers::adapters::CredentialCommit {
    let receipt = receipt.clone();
    Arc::new(move |mutation| {
        let state = METADATA_WRITE_LOCK.lock().map_err(|_| OAuthError::Other)?;
        if !state.is_current(&receipt) {
            return Err(OAuthError::Other);
        }
        mutation()
    })
}

impl MetadataState {
    fn is_current(&self, receipt: &AuthReceipt) -> bool {
        self.operations.iter().any(|(dir, key, operation)| {
            dir == &receipt.data_dir
                && key == &receipt.profile
                && Arc::ptr_eq(operation, &receipt.operation)
        })
    }
}

pub(crate) fn with_saved_receipt<T>(
    receipt: &AuthReceipt,
    provider: AuthProvider,
    credential: &CredentialRef,
    operation: impl FnOnce() -> Option<T>,
) -> Option<T> {
    let state = METADATA_WRITE_LOCK.lock().ok()?;
    if !state.is_current(receipt)
        || route_credential_reference(&receipt.data_dir, provider, &receipt.profile)
            .ok()?
            .as_ref()
            != Some(credential)
    {
        return None;
    }
    operation()
}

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

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("unsupported provider '{0}'; choose 'openai' or 'anthropic'")]
    UnsupportedProvider(String),
    #[error("provider authentication failed; check Keychain access and try again")]
    Provider,
    #[error(
        "No default Keychain is available. Set a default Keychain in Keychain Access, then try again."
    )]
    NoDefaultKeychain,
    #[error("provider sign-in was cancelled")]
    SignInCancelled,
    #[error("{}", NO_CLAUDE_CODE_LOGIN_MESSAGE)]
    NoClaudeCodeLogin,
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
    #[error("could not update provider authentication metadata")]
    MetadataSave {
        provider: AuthProvider,
        credential: CredentialRef,
        #[source]
        source: Box<AuthError>,
    },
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

/// Binds the credential reference to a route profile, re-reading the file so other profiles are
/// kept.
fn set_credential(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
    credential_ref: &CredentialRef,
    receipt: Option<&AuthReceipt>,
) -> Result<(), AuthError> {
    let key = profile_key(route_profile)?.to_owned();
    let mut state = METADATA_WRITE_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(receipt) = receipt {
        if receipt.data_dir != data_dir || receipt.profile != key || !state.is_current(receipt) {
            return Err(AuthError::MetadataIo);
        }
    } else {
        state
            .operations
            .retain(|(dir, profile, _)| dir != data_dir || profile != &key);
    }
    let mut metadata = read_metadata(data_dir)?;
    metadata.profiles.insert(
        key,
        AuthProfile {
            provider: provider.key().to_owned(),
            credential_ref: credential_ref.as_str().to_owned(),
        },
    );
    write_metadata(data_dir, &metadata)
}

fn remove_credential(
    data_dir: &Path,
    route_profile: &str,
    receipt: &AuthReceipt,
) -> Result<(), AuthError> {
    let key = profile_key(route_profile)?;
    let state = METADATA_WRITE_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if receipt.data_dir != data_dir || receipt.profile != key || !state.is_current(receipt) {
        return Err(AuthError::MetadataIo);
    }
    let mut metadata = read_metadata(data_dir)?;
    metadata.profiles.remove(key);
    write_metadata(data_dir, &metadata)
}

fn write_metadata(data_dir: &Path, metadata: &AuthMetadata) -> Result<(), AuthError> {
    let bytes = serde_json::to_vec(metadata).map_err(AuthError::SerializeMetadata)?;
    crate::host_config::write_atomically(&data_dir.join(AUTH_FILE), &bytes)
        .map_err(AuthError::MetadataIoCause)
}

pub(crate) async fn set_credential_async(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
    credential_ref: &CredentialRef,
    receipt: &AuthReceipt,
) -> Result<(), AuthError> {
    let data_dir = data_dir.to_owned();
    let route_profile = route_profile.to_owned();
    let credential_ref = credential_ref.as_str().to_owned();
    let receipt = receipt.clone();
    metadata_worker(move || {
        let credential_ref = CredentialRef::from(credential_ref.as_str());
        set_credential(
            &data_dir,
            provider,
            &route_profile,
            &credential_ref,
            Some(&receipt),
        )
    })
    .await
}

// Keep diagnostics to fixed stage/class fields; never format OAuth causes or request data.
fn log_auth_failure(stage: &'static str, error_class: &'static str) {
    tracing::warn!(stage, error_class, "provider sign-in step failed");
}

fn provider_auth_failure(stage: &'static str, error: &OAuthError) -> AuthError {
    let error_class = if error.is_no_default_keychain() {
        "no_default_keychain"
    } else if error.is_keychain_denied() {
        "keychain_access_denied"
    } else {
        "other"
    };
    log_auth_failure(stage, error_class);
    if error.is_no_default_keychain() {
        AuthError::NoDefaultKeychain
    } else {
        AuthError::Provider
    }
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
    import_claude_code: bool,
) -> Result<(), AuthError> {
    let receipt = begin_auth_receipt(data_dir, route_profile)?;
    login_with_receipt(
        data_dir,
        provider,
        route_profile,
        import_claude_code,
        &receipt,
    )
    .await
    .map(|_| ())
}

pub(crate) async fn login_with_receipt(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
    import_claude_code: bool,
    receipt: &AuthReceipt,
) -> Result<CredentialRef, AuthError> {
    let existing = credential_for_async(data_dir, provider, route_profile)
        .await
        .inspect_err(|_| log_auth_failure("metadata", "read_failed"))?;
    let credential = match provider {
        AuthProvider::OpenAi => {
            let sessions = Arc::new(
                OpenAiSiwcSessionManager::new_with_lock_root(data_dir.join("oauth-refresh-locks"))
                    .map_err(|error| provider_auth_failure("manager", &error))?,
            );
            let attempt = sessions
                .begin_sign_in(existing.clone())
                .await
                .map_err(|error| provider_auth_failure("begin", &error))?;
            open_browser(attempt.authorization_url().as_str()).await?;
            sessions
                .complete_sign_in(attempt, Some(guarded_commit(receipt)))
                .await
                .map_err(|error| {
                    if error.is_user_cancelled() {
                        AuthError::SignInCancelled
                    } else {
                        provider_auth_failure("complete", &error)
                    }
                })?
        }
        AuthProvider::Anthropic => {
            let reference = existing
                .clone()
                .unwrap_or_else(|| CredentialRef::from(route_profile));
            login_anthropic(
                data_dir,
                &reference,
                import_claude_code,
                guarded_commit(receipt),
            )
            .await?;
            reference
        }
    };
    set_credential_async(data_dir, provider, route_profile, &credential, receipt)
        .await
        .map_err(|source| {
            log_auth_failure("metadata", "write_failed");
            AuthError::MetadataSave {
                provider,
                credential: credential.clone(),
                source: Box::new(source),
            }
        })?;
    Ok(credential)
}

async fn login_anthropic(
    data_dir: &Path,
    reference: &CredentialRef,
    import_claude_code: bool,
    commit: hull_providers::adapters::CredentialCommit,
) -> Result<(), AuthError> {
    let sessions = Arc::new(
        AnthropicOAuthSessionManager::new_with_lock_root(data_dir.join("oauth-refresh-locks"))
            .map_err(|error| provider_auth_failure("manager", &error))?,
    );
    if import_claude_code {
        sessions
            .import_claude_code_login(reference, Some(commit))
            .await
            .map_err(|error| match error {
                OAuthError::NoClaudeCodeLogin => AuthError::NoClaudeCodeLogin,
                error => provider_auth_failure("import", &error),
            })?;
    } else {
        let attempt = sessions
            .begin_sign_in(reference.clone())
            .await
            .map_err(|error| provider_auth_failure("begin", &error))?;
        open_browser(attempt.authorization_url().as_str()).await?;
        sessions
            .complete_sign_in(attempt, Some(commit))
            .await
            .map_err(|error| {
                if error.is_user_cancelled() {
                    AuthError::SignInCancelled
                } else {
                    provider_auth_failure("complete", &error)
                }
            })?;
    }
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
        move |reference, commit| async move {
            match provider {
                AuthProvider::OpenAi => {
                    let outcome = OpenAiSiwcSessionManager::new_with_lock_root(
                        sign_out_data_dir.join("oauth-refresh-locks"),
                    )
                    .map_err(|_| AuthError::Provider)?
                    .sign_out(&reference, Some(commit))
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

fn launch_browser(url: &str) -> Result<bool, std::io::Error> {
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
