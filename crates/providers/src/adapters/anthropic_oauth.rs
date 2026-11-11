use super::oauth_file_lock::{
    OAuthFileLock, ProfileLock, default_lock_root, profile_lock as shared_profile_lock,
};
use super::{
    Secret,
    oauth_callback::wait_for_callback,
    oauth_common::{KeychainService, OAuthError, pkce_challenge, random_value},
    shared::parse_scope_tokens,
    unix_now,
};
use crate::CredentialRef;
use reqwest::{Client, Response, StatusCode};
use serde::{Deserialize, Serialize};
use std::{fmt, path::PathBuf, sync::Arc, time::Duration};
use tokio::{net::TcpListener, sync::OwnedMutexGuard};
use url::Url;

const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const AUTHORIZATION_URL: &str = "https://claude.com/cai/oauth/authorize";
const TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
pub(super) const API_BASE_URL: &str = "https://api.anthropic.com";
const OAUTH_SCOPE: &str = "org:create_api_key user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload";
const REFRESH_SCOPE: &str =
    "user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload";
const OAUTH_BETA: &str = "oauth-2025-04-20";
pub(super) const HULL_USER_AGENT: &str = concat!("Hull/", env!("CARGO_PKG_VERSION"));
const KEYCHAIN_SERVICE: &str = "com.hull.desktop.anthropic-claude-subscription-oauth-v1";
const CALLBACK_PATH: &str = "/callback";
const TOKEN_TIMEOUT: Duration = Duration::from_secs(20);
const EARLY_REFRESH: Duration = Duration::from_secs(60);
const MAX_TOKEN_RESPONSE_BYTES: usize = 32 * 1024;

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
    fn load(&self, reference: &CredentialRef) -> Result<Option<StoredTokens>, OAuthError>;
    fn save(&self, reference: &CredentialRef, tokens: &StoredTokens) -> Result<(), OAuthError>;
    fn remove(&self, reference: &CredentialRef) -> Result<(), OAuthError>;
}

/// Anthropic subscription OAuth tokens stored only in Hull's dedicated Keychain service.
#[derive(Clone)]
pub struct KeychainAnthropicOAuthStore {
    keychain: KeychainService,
}

impl KeychainAnthropicOAuthStore {
    fn new() -> Result<Self, OAuthError> {
        Ok(Self {
            keychain: KeychainService::open(KEYCHAIN_SERVICE)?,
        })
    }

    #[cfg(test)]
    fn with_store(store: Arc<keyring_core::api::CredentialStore>) -> Self {
        Self {
            keychain: KeychainService::with_store(store, KEYCHAIN_SERVICE),
        }
    }
}

impl OAuthStore for KeychainAnthropicOAuthStore {
    fn load(&self, reference: &CredentialRef) -> Result<Option<StoredTokens>, OAuthError> {
        self.keychain.load(reference.as_str())
    }

    fn save(&self, reference: &CredentialRef, tokens: &StoredTokens) -> Result<(), OAuthError> {
        validate_tokens(tokens)?;
        self.keychain.save(reference.as_str(), tokens)
    }

    fn remove(&self, reference: &CredentialRef) -> Result<(), OAuthError> {
        self.keychain.remove(reference.as_str())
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
            // Fixed, checked-in URL literals, not user configuration. Invalid literals are programmer errors.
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

fn profile_lock(reference: &CredentialRef) -> Arc<ProfileLock> {
    shared_profile_lock(reference.as_str())
}

impl AnthropicOAuthSessionManager {
    /// Creates the production session manager backed by Hull's Anthropic Keychain store.
    ///
    /// # Errors
    /// Returns a redacted error if the Keychain or HTTP client cannot be initialized.
    pub fn new() -> Result<Self, OAuthError> {
        let lock_root = default_lock_root().map_err(OAuthError::with_source)?;
        Self::new_with_lock_root(lock_root)
    }

    /// Creates a production session manager whose refresh locks live under `lock_root`.
    ///
    /// # Errors
    /// Returns a redacted error if the Keychain or HTTP client cannot be initialized.
    pub fn new_with_lock_root(lock_root: impl Into<PathBuf>) -> Result<Self, OAuthError> {
        let store = Arc::new(KeychainAnthropicOAuthStore::new()?);
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(HULL_USER_AGENT)
            .connect_timeout(Duration::from_secs(10))
            .timeout(TOKEN_TIMEOUT)
            .build()
            .map_err(OAuthError::with_source)?;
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
    ) -> Result<AnthropicOAuthSignInAttempt, OAuthError> {
        if reference.as_str().trim().is_empty() {
            return Err(OAuthError::Other);
        }
        let epoch = *profile_lock(&reference).lock().await;
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(OAuthError::with_source)?;
        let address = listener.local_addr().map_err(OAuthError::with_source)?;
        let redirect_uri = format!("http://localhost:{}{CALLBACK_PATH}", address.port());
        let state = random_value(32)?;
        let verifier = random_value(64)?;
        let challenge = pkce_challenge(&verifier);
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
    ) -> Result<(), OAuthError> {
        let callback = wait_for_callback(attempt.listener, &attempt.redirect_uri)
            .await
            .ok_or(OAuthError::Other)?;
        if callback.state != attempt.state {
            return Err(OAuthError::Other);
        }
        if callback.error.as_deref() == Some("access_denied") {
            return Err(OAuthError::UserCancelled);
        }
        if callback.error.is_some() {
            return Err(OAuthError::Other);
        }
        let code = callback.code.ok_or(OAuthError::Other)?;
        let lock = profile_lock(&attempt.reference);
        let epoch = Arc::clone(&lock).lock_owned().await;
        if *epoch != attempt.epoch {
            return Err(OAuthError::Other);
        }
        let response = self
            .exchange_code(
                &code,
                &attempt.verifier,
                &attempt.redirect_uri,
                &attempt.state,
            )
            .await?;
        let scopes = parse_scope_tokens(&response.scope);
        if !response.token_type.eq_ignore_ascii_case("bearer")
            || !scopes.iter().any(|scope| scope == "user:inference")
        {
            return Err(OAuthError::Other);
        }
        let expires_at = unix_now()
            .checked_add(response.expires_in)
            .ok_or(OAuthError::Other)?;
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
    ) -> Result<Secret, OAuthError> {
        let lock = profile_lock(reference);
        let guard = Arc::clone(&lock).lock_owned().await;
        let tokens = self.load(reference).await?.ok_or(OAuthError::Other)?;
        validate_tokens(&tokens)?;
        if !tokens.scopes.iter().any(|scope| scope == "user:inference") {
            return Err(OAuthError::Other);
        }
        if tokens.expires_at <= unix_now().saturating_add(EARLY_REFRESH.as_secs()) {
            let file_lock =
                OAuthFileLock::acquire(&self.lock_root, "anthropic", reference.as_str())
                    .await
                    .map_err(OAuthError::with_source)?;
            let tokens = self.load(reference).await?.ok_or(OAuthError::Other)?;
            validate_tokens(&tokens)?;
            if !tokens.scopes.iter().any(|scope| scope == "user:inference") {
                return Err(OAuthError::Other);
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
            .map_err(OAuthError::with_source)?;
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
    ) -> Result<Option<u64>, OAuthError> {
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
    ) -> Result<Secret, OAuthError> {
        let rotated = self.refresh(&tokens.refresh_token).await?;
        if !rotated.token_type.eq_ignore_ascii_case("bearer") || rotated.expires_in == 0 {
            return Err(OAuthError::Other);
        }
        let scopes = rotated
            .scope
            .map_or(tokens.scopes.clone(), |scope| parse_scope_tokens(&scope));
        let refreshed = StoredTokens {
            access_token: rotated.access_token,
            refresh_token: rotated.refresh_token.unwrap_or(tokens.refresh_token),
            expires_at: unix_now()
                .checked_add(rotated.expires_in)
                .ok_or(OAuthError::Other)?,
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
    pub async fn sign_out(&self, reference: &CredentialRef) -> Result<(), OAuthError> {
        let lock = profile_lock(reference);
        let mut epoch = Arc::clone(&lock).lock_owned().await;
        *epoch = epoch.checked_add(1).ok_or(OAuthError::Other)?;
        let _file_lock = OAuthFileLock::acquire(&self.lock_root, "anthropic", reference.as_str())
            .await
            .map_err(OAuthError::with_source)?;
        self.remove_locked(reference, epoch).await
    }

    /// Copies an existing Claude Code login into Hull's own Keychain entry. Calling this is the
    /// user's consent; token values are never logged.
    ///
    /// # Errors
    /// Returns `NoClaudeCodeLogin` when nothing importable exists, else a redacted error.
    pub async fn import_claude_code_login(
        &self,
        reference: &CredentialRef,
    ) -> Result<(), OAuthError> {
        let tokens = tokio::task::spawn_blocking(read_claude_code_login)
            .await
            .map_err(OAuthError::with_source)?
            .ok_or(OAuthError::NoClaudeCodeLogin)?;
        let guard = Arc::clone(&profile_lock(reference)).lock_owned().await;
        self.save_locked(reference, tokens, guard).await
    }

    async fn exchange_code(
        &self,
        code: &str,
        verifier: &str,
        redirect_uri: &str,
        state: &str,
    ) -> Result<AuthCodeResponse, OAuthError> {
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
            .map_err(OAuthError::with_source)?;
        let response = checked_response(response).await?;
        serde_json::from_slice(&response).map_err(OAuthError::with_source)
    }

    async fn refresh(&self, refresh_token: &str) -> Result<RefreshResponse, OAuthError> {
        let response = self
            .client
            .post(self.endpoints.token.clone())
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header("anthropic-beta", OAUTH_BETA)
            .json(&serde_json::json!({
                "grant_type": "refresh_token",
                "refresh_token": refresh_token,
                "client_id": CLIENT_ID,
                "scope": REFRESH_SCOPE,
            }))
            .send()
            .await
            .map_err(OAuthError::with_source)?;
        let response = checked_response(response).await?;
        serde_json::from_slice(&response).map_err(OAuthError::with_source)
    }

    async fn load(&self, reference: &CredentialRef) -> Result<Option<StoredTokens>, OAuthError> {
        let store = Arc::clone(&self.store);
        let reference = reference.clone();
        tokio::task::spawn_blocking(move || store.load(&reference))
            .await
            .map_err(OAuthError::with_source)?
    }

    async fn save_locked(
        &self,
        reference: &CredentialRef,
        tokens: StoredTokens,
        guard: OwnedMutexGuard<u64>,
    ) -> Result<(), OAuthError> {
        let store = Arc::clone(&self.store);
        let reference = reference.clone();
        tokio::task::spawn_blocking(move || {
            let result = store.save(&reference, &tokens);
            drop(guard);
            result
        })
        .await
        .map_err(OAuthError::with_source)?
    }

    async fn remove_locked(
        &self,
        reference: &CredentialRef,
        guard: OwnedMutexGuard<u64>,
    ) -> Result<(), OAuthError> {
        let store = Arc::clone(&self.store);
        let reference = reference.clone();
        tokio::task::spawn_blocking(move || {
            let result = store.remove(&reference);
            drop(guard);
            result
        })
        .await
        .map_err(OAuthError::with_source)?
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

async fn checked_response(response: Response) -> Result<Vec<u8>, OAuthError> {
    if response.status() != StatusCode::OK {
        return Err(OAuthError::Other);
    }
    let mut response = response;
    let mut body = Vec::new();
    while body.len() < MAX_TOKEN_RESPONSE_BYTES {
        let chunk = response.chunk().await.map_err(OAuthError::with_source)?;
        let Some(chunk) = chunk else { break };
        let remaining = MAX_TOKEN_RESPONSE_BYTES.saturating_sub(body.len());
        if chunk.len() > remaining {
            return Err(OAuthError::Other);
        }
        body.extend_from_slice(&chunk);
    }
    if body.len() == MAX_TOKEN_RESPONSE_BYTES {
        return Err(OAuthError::Other);
    }
    Ok(body)
}

/// Reads Claude Code's login from the macOS Keychain, else `~/.claude/.credentials.json`. A
/// Keychain value that does not parse falls through to the file.
fn read_claude_code_login() -> Option<StoredTokens> {
    #[cfg(target_os = "macos")]
    if let Some(tokens) = std::process::Command::new("security")
        .args([
            "find-generic-password",
            "-s",
            "Claude Code-credentials",
            "-w",
        ])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| parse_claude_code_credentials(&output.stdout))
    {
        return Some(tokens);
    }
    let home = std::env::var_os("HOME")?;
    let file = std::fs::read(PathBuf::from(home).join(".claude/.credentials.json")).ok()?;
    parse_claude_code_credentials(&file)
}

/// Accepts the wrapped `{"claudeAiOauth": {...}}` form and the bare form the Keychain stores.
/// `expiresAt` is milliseconds or an RFC 3339 string; missing scopes are accepted as inference.
fn parse_claude_code_credentials(json: &[u8]) -> Option<StoredTokens> {
    let value: serde_json::Value = serde_json::from_slice(json).ok()?;
    let oauth = value.get("claudeAiOauth").unwrap_or(&value);
    let text = |key: &str| oauth.get(key)?.as_str().map(str::to_owned);
    let expires_at = match oauth.get("expiresAt")? {
        serde_json::Value::Number(milliseconds) => milliseconds.as_u64()? / 1000,
        serde_json::Value::String(timestamp) => {
            let timestamp = timestamp.parse::<jiff::Timestamp>().ok()?;
            if timestamp < jiff::Timestamp::UNIX_EPOCH {
                return None;
            }
            u64::try_from(timestamp.as_second()).ok()?
        }
        _ => return None,
    };
    let scopes = match oauth.get("scopes") {
        None | Some(serde_json::Value::Null) => vec!["user:inference".to_owned()],
        Some(serde_json::Value::String(scopes)) => parse_scope_tokens(scopes),
        Some(serde_json::Value::Array(scopes)) => scopes
            .iter()
            .filter_map(|scope| scope.as_str().map(str::to_owned))
            .collect(),
        Some(_) => return None,
    };
    let tokens = StoredTokens {
        access_token: text("accessToken")?,
        refresh_token: text("refreshToken")?,
        expires_at,
        scopes,
    };
    validate_tokens(&tokens).ok()?;
    Some(tokens)
}

fn validate_tokens(tokens: &StoredTokens) -> Result<(), OAuthError> {
    if tokens.access_token.trim().is_empty()
        || tokens.refresh_token.trim().is_empty()
        || tokens.expires_at == 0
        || !tokens.scopes.iter().any(|scope| scope == "user:inference")
    {
        return Err(OAuthError::Other);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
