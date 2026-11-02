use super::Secret;
use super::oauth_file_lock::{OAuthFileLock, default_lock_root};
use crate::CredentialRef;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use keyring_core::{Entry, api::CredentialStore};
use reqwest::{Client, Response, StatusCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    error::Error as StdError,
    fmt,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use thiserror::Error;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{Mutex as AsyncMutex, OwnedMutexGuard},
    time::timeout,
};
use url::Url;

const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const AUTHORIZATION_URL: &str = "https://claude.com/cai/oauth/authorize";
const TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
pub(super) const API_BASE_URL: &str = "https://api.anthropic.com";
const OAUTH_SCOPE: &str = "org:create_api_key user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload";
const OAUTH_BETA: &str = "oauth-2025-04-20";
pub(super) const HULL_USER_AGENT: &str = concat!("Hull/", env!("CARGO_PKG_VERSION"));
const KEYCHAIN_SERVICE: &str = "com.hull.desktop.anthropic-claude-subscription-oauth-v1";
const CALLBACK_PATH: &str = "/callback";
const CALLBACK_TIMEOUT: Duration = Duration::from_secs(300);
const TOKEN_TIMEOUT: Duration = Duration::from_secs(20);
const EARLY_REFRESH: Duration = Duration::from_secs(60);
const MAX_CALLBACK_BYTES: usize = 8 * 1024;
const MAX_TOKEN_RESPONSE_BYTES: usize = 32 * 1024;

/// Redacted error returned by Hull's Anthropic subscription sign-in.
#[derive(Clone, Error)]
pub enum AnthropicOAuthError {
    /// The Keychain reported that its secure storage could not be accessed.
    #[error("Anthropic sign-in failed")]
    KeychainDenied,
    /// A keychain access failure with its original diagnostic retained as a source.
    #[error("Anthropic sign-in failed")]
    KeychainDeniedCause(#[source] Arc<dyn StdError + Send + Sync>),
    /// An OAuth, validation, or unclassified Keychain operation failed.
    #[error("Anthropic sign-in failed")]
    Other,
    /// An operation failure with its original diagnostic retained as a source.
    #[error("Anthropic sign-in failed")]
    OtherCause(#[source] Arc<dyn StdError + Send + Sync>),
}

impl PartialEq for AnthropicOAuthError {
    fn eq(&self, other: &Self) -> bool {
        self.is_keychain_denied() == other.is_keychain_denied()
    }
}

impl Eq for AnthropicOAuthError {}

impl fmt::Debug for AnthropicOAuthError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AnthropicOAuthError([REDACTED])")
    }
}

impl AnthropicOAuthError {
    /// Whether the failure came from the Keychain's explicit no-storage-access category.
    #[must_use]
    pub const fn is_keychain_denied(&self) -> bool {
        matches!(self, Self::KeychainDenied | Self::KeychainDeniedCause(_))
    }

    fn from_keyring_error(error: keyring_core::error::Error) -> Self {
        let denied = super::keychain::is_keyring_keychain_access_denied(&error);
        let source: Arc<dyn StdError + Send + Sync> = Arc::new(error);
        if denied {
            Self::KeychainDeniedCause(source)
        } else {
            Self::OtherCause(source)
        }
    }

    fn with_source<E>(error: E) -> Self
    where
        E: StdError + Send + Sync + 'static,
    {
        Self::OtherCause(Arc::new(error))
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct StoredTokens {
    access_token: String,
    refresh_token: String,
    expires_at: u64,
    scopes: Vec<String>,
}

impl fmt::Debug for StoredTokens {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("StoredTokens([REDACTED])")
    }
}

trait OAuthStore: Send + Sync {
    fn load(&self, reference: &CredentialRef) -> Result<Option<StoredTokens>, AnthropicOAuthError>;
    fn save(
        &self,
        reference: &CredentialRef,
        tokens: &StoredTokens,
    ) -> Result<(), AnthropicOAuthError>;
    fn remove(&self, reference: &CredentialRef) -> Result<(), AnthropicOAuthError>;
}

/// Anthropic subscription OAuth tokens stored only in Hull's dedicated Keychain service.
#[derive(Clone)]
pub struct KeychainAnthropicOAuthStore {
    store: Arc<CredentialStore>,
}

impl KeychainAnthropicOAuthStore {
    /// Opens Hull's Anthropic subscription credential namespace in the macOS login Keychain.
    ///
    /// # Errors
    /// Returns a redacted error if the Keychain backend is unavailable.
    pub fn new() -> Result<Self, AnthropicOAuthError> {
        #[cfg(target_os = "macos")]
        {
            let store: Arc<CredentialStore> = apple_native_keyring_store::keychain::Store::new()
                .map_err(AnthropicOAuthError::from_keyring_error)?;
            Ok(Self { store })
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err(AnthropicOAuthError::Other)
        }
    }

    #[cfg(test)]
    fn with_store(store: Arc<CredentialStore>) -> Self {
        Self { store }
    }

    fn entry(&self, reference: &CredentialRef) -> Result<Entry, AnthropicOAuthError> {
        if reference.as_str().trim().is_empty() {
            return Err(AnthropicOAuthError::Other);
        }
        self.store
            .build(KEYCHAIN_SERVICE, reference.as_str(), None)
            .map_err(AnthropicOAuthError::from_keyring_error)
    }
}

impl OAuthStore for KeychainAnthropicOAuthStore {
    fn load(&self, reference: &CredentialRef) -> Result<Option<StoredTokens>, AnthropicOAuthError> {
        match self.entry(reference)?.get_password() {
            Ok(value) => serde_json::from_str(&value)
                .map(Some)
                .map_err(AnthropicOAuthError::with_source),
            Err(keyring_core::error::Error::NoEntry) => Ok(None),
            Err(error) => Err(AnthropicOAuthError::from_keyring_error(error)),
        }
    }

    fn save(
        &self,
        reference: &CredentialRef,
        tokens: &StoredTokens,
    ) -> Result<(), AnthropicOAuthError> {
        validate_tokens(tokens)?;
        let serialized = serde_json::to_string(tokens).map_err(AnthropicOAuthError::with_source)?;
        self.entry(reference)?
            .set_password(&serialized)
            .map_err(AnthropicOAuthError::from_keyring_error)
    }

    fn remove(&self, reference: &CredentialRef) -> Result<(), AnthropicOAuthError> {
        match self.entry(reference)?.delete_credential() {
            Ok(()) | Err(keyring_core::error::Error::NoEntry) => Ok(()),
            Err(error) => Err(AnthropicOAuthError::from_keyring_error(error)),
        }
    }
}

impl fmt::Debug for KeychainAnthropicOAuthStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("KeychainAnthropicOAuthStore([REDACTED])")
    }
}

#[derive(Clone)]
struct Endpoints {
    authorization: Url,
    token: Url,
}

impl Endpoints {
    fn production() -> Self {
        Self {
            // These are checked-in production URL literals, not project or user configuration.
            authorization: Url::parse(AUTHORIZATION_URL).expect("valid authorization endpoint"),
            token: Url::parse(TOKEN_URL).expect("valid token endpoint"),
        }
    }
}

#[derive(Clone)]
pub struct AnthropicOAuthSessionManager {
    client: Client,
    store: Arc<dyn OAuthStore>,
    endpoints: Endpoints,
    lock_root: PathBuf,
    #[cfg(test)]
    #[allow(dead_code)] // Retains the test TempDir for the manager's lifetime.
    test_lock_root: Option<Arc<tempfile::TempDir>>,
}

impl fmt::Debug for AnthropicOAuthSessionManager {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AnthropicOAuthSessionManager([REDACTED])")
    }
}

type ProfileLock = AsyncMutex<u64>;
static PROFILE_LOCKS: OnceLock<Mutex<HashMap<String, Arc<ProfileLock>>>> = OnceLock::new();

fn profile_lock(reference: &CredentialRef) -> Arc<ProfileLock> {
    let locks = PROFILE_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut locks = locks
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Arc::clone(
        locks
            .entry(reference.as_str().to_owned())
            .or_insert_with(|| Arc::new(AsyncMutex::new(0))),
    )
}

impl AnthropicOAuthSessionManager {
    /// Creates the production session manager backed by Hull's Anthropic Keychain store.
    ///
    /// # Errors
    /// Returns a redacted error if the Keychain or HTTP client cannot be initialized.
    pub fn new() -> Result<Self, AnthropicOAuthError> {
        let lock_root = default_lock_root().map_err(AnthropicOAuthError::with_source)?;
        Self::new_with_lock_root(lock_root)
    }

    /// Creates a production session manager whose refresh locks live under `lock_root`.
    ///
    /// # Errors
    /// Returns a redacted error if the Keychain or HTTP client cannot be initialized.
    pub fn new_with_lock_root(lock_root: impl Into<PathBuf>) -> Result<Self, AnthropicOAuthError> {
        let store = Arc::new(KeychainAnthropicOAuthStore::new()?);
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(HULL_USER_AGENT)
            .connect_timeout(Duration::from_secs(10))
            .timeout(TOKEN_TIMEOUT)
            .build()
            .map_err(AnthropicOAuthError::with_source)?;
        Ok(Self {
            client,
            store,
            endpoints: Endpoints::production(),
            lock_root: lock_root.into(),
            #[cfg(test)]
            test_lock_root: None,
        })
    }

    #[cfg(test)]
    fn with_parts(client: Client, store: Arc<dyn OAuthStore>, endpoints: Endpoints) -> Self {
        let temp_dir = tempfile::Builder::new()
            .prefix("hull-anthropic-oauth-test-locks-")
            .tempdir()
            .expect("isolated Anthropic OAuth lock root");
        let mut manager =
            Self::with_parts_and_lock_root(client, store, endpoints, temp_dir.path().to_path_buf());
        manager.test_lock_root = Some(Arc::new(temp_dir));
        manager
    }

    #[cfg(test)]
    fn with_parts_and_lock_root(
        client: Client,
        store: Arc<dyn OAuthStore>,
        endpoints: Endpoints,
        lock_root: PathBuf,
    ) -> Self {
        Self {
            client,
            store,
            endpoints,
            lock_root,
            #[cfg(test)]
            test_lock_root: None,
        }
    }

    /// Starts a PKCE authorization flow and binds a localhost callback listener.
    ///
    /// # Errors
    /// Returns a redacted error if the account reference is invalid or the listener cannot start.
    pub async fn begin_sign_in(
        &self,
        reference: CredentialRef,
    ) -> Result<AnthropicOAuthSignInAttempt, AnthropicOAuthError> {
        if reference.as_str().trim().is_empty() {
            return Err(AnthropicOAuthError::Other);
        }
        let epoch = *profile_lock(&reference).lock().await;
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(AnthropicOAuthError::with_source)?;
        let address = listener
            .local_addr()
            .map_err(AnthropicOAuthError::with_source)?;
        let redirect_uri = format!("http://localhost:{}{CALLBACK_PATH}", address.port());
        let state = random_value(32)?;
        let verifier = random_value(64)?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let mut authorization_url = self.endpoints.authorization.clone();
        authorization_url
            .query_pairs_mut()
            .append_pair("code", "true")
            .append_pair("client_id", CLIENT_ID)
            .append_pair("redirect_uri", &redirect_uri)
            .append_pair("response_type", "code")
            .append_pair("scope", OAUTH_SCOPE)
            .append_pair("state", &state)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256");
        Ok(AnthropicOAuthSignInAttempt {
            listener,
            reference,
            redirect_uri,
            authorization_url,
            state,
            verifier,
            epoch,
        })
    }

    /// Completes browser consent, validates the callback, exchanges the code, and saves tokens.
    ///
    /// # Errors
    /// Returns a redacted error for an invalid callback, failed token exchange, invalid token
    /// response, or Keychain failure.
    pub async fn complete_sign_in(
        &self,
        attempt: AnthropicOAuthSignInAttempt,
    ) -> Result<(), AnthropicOAuthError> {
        let callback = wait_for_callback(attempt.listener, &attempt.redirect_uri).await?;
        if callback.state != attempt.state || callback.error.is_some() {
            return Err(AnthropicOAuthError::Other);
        }
        let code = callback.code.ok_or(AnthropicOAuthError::Other)?;
        let lock = profile_lock(&attempt.reference);
        let epoch = Arc::clone(&lock).lock_owned().await;
        if *epoch != attempt.epoch {
            return Err(AnthropicOAuthError::Other);
        }
        let response = self
            .exchange_code(
                &code,
                &attempt.verifier,
                &attempt.redirect_uri,
                &attempt.state,
            )
            .await?;
        let scopes = parse_scopes(&response.scope);
        if !response.token_type.eq_ignore_ascii_case("bearer")
            || !scopes.iter().any(|scope| scope == "user:inference")
        {
            return Err(AnthropicOAuthError::Other);
        }
        let expires_at = unix_now()
            .checked_add(response.expires_in)
            .ok_or(AnthropicOAuthError::Other)?;
        let tokens = StoredTokens {
            access_token: response.access_token,
            refresh_token: response.refresh_token,
            expires_at,
            scopes,
        };
        validate_tokens(&tokens)?;
        self.save_locked(&attempt.reference, tokens, epoch).await
    }

    /// Gets a valid user-inference token, refreshing and persisting it before return if needed.
    ///
    /// # Errors
    /// Returns a redacted error if no valid session exists, refresh fails, or Keychain access fails.
    pub async fn valid_access_token(
        &self,
        reference: &CredentialRef,
    ) -> Result<Secret, AnthropicOAuthError> {
        let lock = profile_lock(reference);
        let guard = Arc::clone(&lock).lock_owned().await;
        let tokens = self
            .load(reference)
            .await?
            .ok_or(AnthropicOAuthError::Other)?;
        validate_tokens(&tokens)?;
        if !tokens.scopes.iter().any(|scope| scope == "user:inference") {
            return Err(AnthropicOAuthError::Other);
        }
        if tokens.expires_at <= unix_now().saturating_add(EARLY_REFRESH.as_secs()) {
            let file_lock =
                OAuthFileLock::acquire(&self.lock_root, "anthropic", reference.as_str())
                    .await
                    .map_err(AnthropicOAuthError::with_source)?;
            let tokens = self
                .load(reference)
                .await?
                .ok_or(AnthropicOAuthError::Other)?;
            validate_tokens(&tokens)?;
            if !tokens.scopes.iter().any(|scope| scope == "user:inference") {
                return Err(AnthropicOAuthError::Other);
            }
            if tokens.expires_at > unix_now().saturating_add(EARLY_REFRESH.as_secs()) {
                return Ok(Secret::new(tokens.access_token));
            }
            let manager = self.clone();
            let reference = reference.clone();
            return tokio::spawn(async move {
                manager
                    .refresh_access_token(reference, tokens, guard, file_lock)
                    .await
            })
            .await
            .map_err(AnthropicOAuthError::with_source)?;
        }
        Ok(Secret::new(tokens.access_token))
    }

    /// Return the saved session expiry without refreshing or exposing token material.
    ///
    /// Expired profiles are still reported because they may be refreshable during a request.
    ///
    /// # Errors
    /// Returns a redacted error when Keychain access fails or the saved profile is invalid.
    pub async fn session_expires_at(
        &self,
        reference: &CredentialRef,
    ) -> Result<Option<u64>, AnthropicOAuthError> {
        let Some(tokens) = self.load(reference).await? else {
            return Ok(None);
        };
        validate_tokens(&tokens)?;
        Ok(Some(tokens.expires_at))
    }

    async fn refresh_access_token(
        &self,
        reference: CredentialRef,
        tokens: StoredTokens,
        guard: OwnedMutexGuard<u64>,
        _file_lock: OAuthFileLock,
    ) -> Result<Secret, AnthropicOAuthError> {
        let rotated = self.refresh(&tokens.refresh_token).await?;
        if !rotated.token_type.eq_ignore_ascii_case("bearer") || rotated.expires_in == 0 {
            return Err(AnthropicOAuthError::Other);
        }
        let scopes = rotated
            .scope
            .map_or(tokens.scopes.clone(), |scope| parse_scopes(&scope));
        let refreshed = StoredTokens {
            access_token: rotated.access_token,
            refresh_token: rotated.refresh_token.unwrap_or(tokens.refresh_token),
            expires_at: unix_now()
                .checked_add(rotated.expires_in)
                .ok_or(AnthropicOAuthError::Other)?,
            scopes,
        };
        validate_tokens(&refreshed)?;
        let access_token = refreshed.access_token.clone();
        self.save_locked(&reference, refreshed, guard).await?;
        Ok(Secret::new(access_token))
    }

    /// Removes Hull's locally stored Anthropic subscription tokens.
    ///
    /// # Errors
    /// Returns a redacted error if the Keychain removal fails.
    pub async fn sign_out(&self, reference: &CredentialRef) -> Result<(), AnthropicOAuthError> {
        let lock = profile_lock(reference);
        let mut epoch = Arc::clone(&lock).lock_owned().await;
        *epoch = epoch.checked_add(1).ok_or(AnthropicOAuthError::Other)?;
        let _file_lock = OAuthFileLock::acquire(&self.lock_root, "anthropic", reference.as_str())
            .await
            .map_err(AnthropicOAuthError::with_source)?;
        self.remove_locked(reference, epoch).await
    }

    async fn exchange_code(
        &self,
        code: &str,
        verifier: &str,
        redirect_uri: &str,
        state: &str,
    ) -> Result<AuthCodeResponse, AnthropicOAuthError> {
        let response = self
            .client
            .post(self.endpoints.token.clone())
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .json(&serde_json::json!({
                "grant_type": "authorization_code",
                "code": code,
                "client_id": CLIENT_ID,
                "redirect_uri": redirect_uri,
                "code_verifier": verifier,
                "state": state,
            }))
            .send()
            .await
            .map_err(AnthropicOAuthError::with_source)?;
        let response = checked_response(response).await?;
        serde_json::from_slice(&response).map_err(AnthropicOAuthError::with_source)
    }

    async fn refresh(&self, refresh_token: &str) -> Result<RefreshResponse, AnthropicOAuthError> {
        let response = self
            .client
            .post(self.endpoints.token.clone())
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header("anthropic-beta", OAUTH_BETA)
            .json(&serde_json::json!({
                "grant_type": "refresh_token",
                "refresh_token": refresh_token,
                "client_id": CLIENT_ID,
            }))
            .send()
            .await
            .map_err(AnthropicOAuthError::with_source)?;
        let response = checked_response(response).await?;
        serde_json::from_slice(&response).map_err(AnthropicOAuthError::with_source)
    }

    async fn load(
        &self,
        reference: &CredentialRef,
    ) -> Result<Option<StoredTokens>, AnthropicOAuthError> {
        let store = Arc::clone(&self.store);
        let reference = reference.clone();
        tokio::task::spawn_blocking(move || store.load(&reference))
            .await
            .map_err(AnthropicOAuthError::with_source)?
    }

    async fn save_locked(
        &self,
        reference: &CredentialRef,
        tokens: StoredTokens,
        guard: OwnedMutexGuard<u64>,
    ) -> Result<(), AnthropicOAuthError> {
        let store = Arc::clone(&self.store);
        let reference = reference.clone();
        tokio::task::spawn_blocking(move || {
            let result = store.save(&reference, &tokens);
            drop(guard);
            result
        })
        .await
        .map_err(AnthropicOAuthError::with_source)?
    }

    async fn remove_locked(
        &self,
        reference: &CredentialRef,
        guard: OwnedMutexGuard<u64>,
    ) -> Result<(), AnthropicOAuthError> {
        let store = Arc::clone(&self.store);
        let reference = reference.clone();
        tokio::task::spawn_blocking(move || {
            let result = store.remove(&reference);
            drop(guard);
            result
        })
        .await
        .map_err(AnthropicOAuthError::with_source)?
    }
}

/// A pending Hull-owned browser authorization attempt. Its secrets are never formatted.
pub struct AnthropicOAuthSignInAttempt {
    listener: TcpListener,
    reference: CredentialRef,
    redirect_uri: String,
    authorization_url: Url,
    state: String,
    verifier: String,
    epoch: u64,
}

impl AnthropicOAuthSignInAttempt {
    /// Authorization URL to open in the user's browser for consent.
    #[must_use]
    pub fn authorization_url(&self) -> &Url {
        &self.authorization_url
    }
}

impl fmt::Debug for AnthropicOAuthSignInAttempt {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AnthropicOAuthSignInAttempt([REDACTED])")
    }
}

#[derive(Deserialize)]
struct AuthCodeResponse {
    access_token: String,
    refresh_token: String,
    expires_in: u64,
    token_type: String,
    scope: String,
}

#[derive(Deserialize)]
struct RefreshResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: u64,
    token_type: String,
    scope: Option<String>,
}

async fn checked_response(response: Response) -> Result<Vec<u8>, AnthropicOAuthError> {
    if response.status() != StatusCode::OK {
        return Err(AnthropicOAuthError::Other);
    }
    let mut response = response;
    let mut body = Vec::new();
    while body.len() < MAX_TOKEN_RESPONSE_BYTES {
        let chunk = response
            .chunk()
            .await
            .map_err(AnthropicOAuthError::with_source)?;
        let Some(chunk) = chunk else { break };
        let remaining = MAX_TOKEN_RESPONSE_BYTES.saturating_sub(body.len());
        if chunk.len() > remaining {
            return Err(AnthropicOAuthError::Other);
        }
        body.extend_from_slice(&chunk);
    }
    if body.len() == MAX_TOKEN_RESPONSE_BYTES {
        return Err(AnthropicOAuthError::Other);
    }
    Ok(body)
}

#[derive(Debug, Deserialize)]
struct Callback {
    state: String,
    code: Option<String>,
    error: Option<String>,
}

async fn wait_for_callback(
    listener: TcpListener,
    redirect_uri: &str,
) -> Result<Callback, AnthropicOAuthError> {
    timeout(CALLBACK_TIMEOUT, async move {
        for _ in 0..5 {
            let (mut stream, address) = listener.accept().await.map_err(AnthropicOAuthError::with_source)?;
            if !address.ip().is_loopback() {
                continue;
            }
            let parsed = parse_callback_request(&mut stream, redirect_uri).await;
            let (status, message) = if parsed.is_ok() {
                ("200 OK", "Hull sign-in received. Return to Hull.")
            } else {
                ("400 Bad Request", "Sign-in request rejected.")
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{message}",
                message.len()
            );
            let _ = stream.write_all(reply.as_bytes()).await;
            if let Ok(callback) = parsed {
                return Ok(callback);
            }
        }
        Err(AnthropicOAuthError::Other)
    }).await.map_err(AnthropicOAuthError::with_source)?
}

async fn parse_callback_request(
    stream: &mut TcpStream,
    redirect_uri: &str,
) -> Result<Callback, AnthropicOAuthError> {
    let mut request = Vec::new();
    let mut chunk = [0_u8; 1024];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        let remaining = MAX_CALLBACK_BYTES.saturating_sub(request.len());
        if remaining == 0 {
            return Err(AnthropicOAuthError::Other);
        }
        let read_limit = remaining.min(chunk.len());
        let count = stream
            .read(&mut chunk[..read_limit])
            .await
            .map_err(AnthropicOAuthError::with_source)?;
        if count == 0 || request.len().saturating_add(count) > MAX_CALLBACK_BYTES {
            return Err(AnthropicOAuthError::Other);
        }
        request.extend_from_slice(&chunk[..count]);
    }
    let header_end = request
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or(AnthropicOAuthError::Other)?;
    if header_end + 4 != request.len() {
        return Err(AnthropicOAuthError::Other);
    }
    let headers =
        std::str::from_utf8(&request[..header_end]).map_err(AnthropicOAuthError::with_source)?;
    let mut lines = headers.split("\r\n");
    let first: Vec<_> = lines
        .next()
        .ok_or(AnthropicOAuthError::Other)?
        .split_ascii_whitespace()
        .collect();
    if first.len() != 3 || first[0] != "GET" || first[2] != "HTTP/1.1" {
        return Err(AnthropicOAuthError::Other);
    }
    let redirect = Url::parse(redirect_uri).map_err(AnthropicOAuthError::with_source)?;
    let expected_host = format!(
        "localhost:{}",
        redirect.port().ok_or(AnthropicOAuthError::Other)?
    );
    let mut host_seen = false;
    let mut content_length_seen = false;
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(AnthropicOAuthError::Other)?;
        let value = value.trim();
        if name.eq_ignore_ascii_case("host") {
            if host_seen || !value.eq_ignore_ascii_case(&expected_host) {
                return Err(AnthropicOAuthError::Other);
            }
            host_seen = true;
        } else if name.eq_ignore_ascii_case("content-length") {
            if content_length_seen || value.parse::<u64>().ok() != Some(0) {
                return Err(AnthropicOAuthError::Other);
            }
            content_length_seen = true;
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(AnthropicOAuthError::Other);
        }
    }
    if !host_seen || first[1].starts_with("//") {
        return Err(AnthropicOAuthError::Other);
    }
    let request_url = Url::parse(&format!("http://localhost{}", first[1]))
        .map_err(AnthropicOAuthError::with_source)?;
    if request_url.path() != CALLBACK_PATH {
        return Err(AnthropicOAuthError::Other);
    }
    let mut state = None;
    let mut code = None;
    let mut error = None;
    for (key, value) in request_url.query_pairs() {
        let slot = match key.as_ref() {
            "state" => &mut state,
            "code" => &mut code,
            "error" => &mut error,
            _ => continue,
        };
        if slot.replace(value.into_owned()).is_some() {
            return Err(AnthropicOAuthError::Other);
        }
    }
    Ok(Callback {
        state: state.ok_or(AnthropicOAuthError::Other)?,
        code,
        error,
    })
}

fn random_value(bytes: usize) -> Result<String, AnthropicOAuthError> {
    let mut value = vec![0_u8; bytes];
    getrandom::fill(&mut value).map_err(AnthropicOAuthError::with_source)?;
    Ok(URL_SAFE_NO_PAD.encode(value))
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn parse_scopes(scopes: &str) -> Vec<String> {
    scopes.split_ascii_whitespace().map(str::to_owned).collect()
}

fn validate_tokens(tokens: &StoredTokens) -> Result<(), AnthropicOAuthError> {
    if tokens.access_token.trim().is_empty()
        || tokens.refresh_token.trim().is_empty()
        || tokens.expires_at == 0
        || !tokens.scopes.iter().any(|scope| scope == "user:inference")
    {
        return Err(AnthropicOAuthError::Other);
    }
    Ok(())
}

#[cfg(test)]
#[path = "anthropic_oauth_tests.rs"]
mod tests;
