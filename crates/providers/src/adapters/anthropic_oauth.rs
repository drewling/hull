use super::{
    Secret,
    credential_file::{CredentialFile, CredentialLock},
    oauth_callback::wait_for_callback,
    oauth_common::{
        OAuthError, ProfileLock, pkce_challenge, profile_lock as shared_profile_lock, random_value,
        token_expiry,
    },
    shared::parse_scope_tokens,
    unix_now,
};
use crate::CredentialRef;
use reqwest::{Client, Response, StatusCode};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{OwnedMutexGuard, oneshot},
};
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
const CREDENTIAL_NAMESPACE: &str = "anthropic-oauth";
const CALLBACK_PATH: &str = "/callback";
const TOKEN_TIMEOUT: Duration = Duration::from_secs(20);
const EARLY_REFRESH: Duration = Duration::from_secs(60);
const MAX_TOKEN_RESPONSE_BYTES: usize = 32 * 1024;
const MAX_PASTED_CODE_CHARS: usize = 4096;

fn log_session_lifetime(expires_at: u64, refresh_attempted: bool) {
    let seconds_remaining = i128::from(expires_at) - i128::from(unix_now());
    tracing::info!(
        provider = "anthropic",
        seconds_remaining = %seconds_remaining,
        refresh_attempted,
        "provider OAuth lifetime at use"
    );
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

/// Anthropic subscription OAuth tokens in the Hull credential file.
#[derive(Clone)]
pub struct FileAnthropicOAuthStore {
    file: CredentialFile,
}

impl FileAnthropicOAuthStore {
    fn new(data_dir: &Path) -> Self {
        Self {
            file: CredentialFile::new(data_dir, CREDENTIAL_NAMESPACE),
        }
    }
}

impl FileAnthropicOAuthStore {
    fn load(&self, reference: &CredentialRef) -> Result<Option<StoredTokens>, OAuthError> {
        self.file.load(reference.as_str())
    }

    async fn lock(&self) -> Result<CredentialLock, OAuthError> {
        self.file.lock().await
    }
}

impl fmt::Debug for FileAnthropicOAuthStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FileAnthropicOAuthStore([REDACTED])")
    }
}

#[derive(Clone)]
struct Endpoints {
    authorization: Url,
    token: Url,
}

impl Endpoints {
    fn production() -> Result<Self, OAuthError> {
        Ok(Self {
            authorization: Url::parse(AUTHORIZATION_URL).map_err(OAuthError::with_source)?,
            token: Url::parse(TOKEN_URL).map_err(OAuthError::with_source)?,
        })
    }
}

#[derive(Clone)]
pub struct AnthropicOAuthSessionManager {
    client: Client,
    store: FileAnthropicOAuthStore,
    endpoints: Endpoints,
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
    /// Creates a production session manager that keeps its tokens in the credential file under
    /// `data_dir`.
    ///
    /// # Errors
    /// Returns a redacted error if the HTTP client cannot be initialized.
    pub fn new(data_dir: &Path) -> Result<Self, OAuthError> {
        let store = FileAnthropicOAuthStore::new(data_dir);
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
            endpoints: Endpoints::production()?,
        })
    }

    /// Starts a PKCE authorization flow and binds a localhost callback listener.
    ///
    /// # Errors
    /// Returns a redacted error if the account reference is invalid or the listener cannot start.
    pub async fn begin_sign_in(
        &self,
        reference: CredentialRef,
    ) -> Result<AnthropicOAuthSignInAttempt, OAuthError> {
        if !super::credential_file::credential_storage_supported() {
            return Err(OAuthError::UnsupportedPlatform);
        }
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
        let (pasted_sender, pasted_code) = oneshot::channel();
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
            pasted_code,
            pasted_sender: PastedCodeSender(Arc::new(Mutex::new(Some(pasted_sender)))),
        })
    }

    /// Completes browser consent, validates the callback, exchanges the code, and saves tokens.
    ///
    /// # Errors
    /// Returns a redacted error for an invalid callback, failed token exchange, invalid token
    /// response, or credential file failure.
    pub async fn complete_sign_in(
        &self,
        attempt: AnthropicOAuthSignInAttempt,
        commit: Option<super::CredentialCommit>,
    ) -> Result<(), OAuthError> {
        if !super::credential_file::credential_storage_supported() {
            return Err(OAuthError::UnsupportedPlatform);
        }
        let AnthropicOAuthSignInAttempt {
            listener,
            reference,
            redirect_uri,
            state,
            verifier,
            epoch: attempt_epoch,
            pasted_code,
            ..
        } = attempt;
        // The callback listener and a pasted code race; the loser is dropped with this scope.
        let code = tokio::select! {
            callback = wait_for_callback(listener, &redirect_uri) => {
                callback_code(callback.ok_or(OAuthError::Other)?, &state)?
            }
            pasted = pasted_code_text(pasted_code) => pasted_authorization_code(&pasted, &state)?,
        };
        let lock = profile_lock(&reference);
        let epoch = Arc::clone(&lock).lock_owned().await;
        if *epoch != attempt_epoch {
            return Err(OAuthError::Other);
        }
        let response = self
            .exchange_code(&code, &verifier, &redirect_uri, &state)
            .await?;
        let scopes = parse_scope_tokens(&response.scope);
        if !response.token_type.eq_ignore_ascii_case("bearer")
            || !scopes.iter().any(|scope| scope == "user:inference")
        {
            return Err(OAuthError::Other);
        }
        let expires_at = token_expiry(response.expires_in)?;
        let tokens = StoredTokens {
            access_token: response.access_token,
            refresh_token: response.refresh_token,
            expires_at,
            scopes,
        };
        validate_tokens(&tokens)?;
        let lock = self.store.lock().await?;
        self.save_locked(lock, &reference, tokens, epoch, commit)
            .await
    }

    /// Gets a valid user-inference token, refreshing and persisting it before return if needed.
    ///
    /// # Errors
    /// Returns a redacted error if no valid session exists, refresh fails, or the credential file cannot be read.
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
            let file_lock = self.store.lock().await?;
            let tokens = self.load(reference).await?.ok_or(OAuthError::Other)?;
            validate_tokens(&tokens)?;
            if !tokens.scopes.iter().any(|scope| scope == "user:inference") {
                return Err(OAuthError::Other);
            }
            if tokens.expires_at > unix_now().saturating_add(EARLY_REFRESH.as_secs()) {
                log_session_lifetime(tokens.expires_at, false);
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
        log_session_lifetime(tokens.expires_at, false);
        Ok(Secret::new(tokens.access_token))
    }

    /// Return the saved session expiry without refreshing or exposing token material.
    ///
    /// Expired profiles are still reported because they may be refreshable during a request.
    ///
    /// # Errors
    /// Returns a redacted error when the credential file cannot be read or the saved profile is invalid.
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
        file_lock: CredentialLock,
    ) -> Result<Secret, OAuthError> {
        log_session_lifetime(tokens.expires_at, true);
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
            expires_at: token_expiry(rotated.expires_in)?,
            scopes,
        };
        validate_tokens(&refreshed)?;
        let access_token = refreshed.access_token.clone();
        self.save_locked(file_lock, &reference, refreshed, guard, None)
            .await?;
        Ok(Secret::new(access_token))
    }

    /// Removes Hull's locally stored Anthropic subscription tokens.
    ///
    /// # Errors
    /// Returns a redacted error if the credential file cannot be written.
    pub async fn sign_out(
        &self,
        reference: &CredentialRef,
        commit: Option<super::CredentialCommit>,
    ) -> Result<(), OAuthError> {
        let lock = profile_lock(reference);
        let epoch = Arc::clone(&lock).lock_owned().await;
        let file_lock = self.store.lock().await?;
        self.remove_locked(file_lock, reference, epoch, commit)
            .await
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
        let store = self.store.clone();
        let reference = reference.clone();
        tokio::task::spawn_blocking(move || store.load(&reference))
            .await
            .map_err(OAuthError::with_source)?
    }

    async fn save_locked(
        &self,
        lock: CredentialLock,
        reference: &CredentialRef,
        tokens: StoredTokens,
        guard: OwnedMutexGuard<u64>,
        commit: Option<super::CredentialCommit>,
    ) -> Result<(), OAuthError> {
        let reference = reference.clone();
        tokio::task::spawn_blocking(move || {
            let action = Box::new(move || {
                validate_tokens(&tokens)?;
                lock.save(reference.as_str(), &tokens)
            });
            let result = if let Some(commit) = commit {
                commit(action)
            } else {
                action()
            };
            drop(guard);
            result
        })
        .await
        .map_err(OAuthError::with_source)?
    }

    async fn remove_locked(
        &self,
        lock: CredentialLock,
        reference: &CredentialRef,
        mut guard: OwnedMutexGuard<u64>,
        commit: Option<super::CredentialCommit>,
    ) -> Result<(), OAuthError> {
        let reference = reference.clone();
        tokio::task::spawn_blocking(move || {
            let action: Box<dyn FnOnce() -> Result<(), OAuthError> + Send> = Box::new(move || {
                *guard = guard.checked_add(1).ok_or(OAuthError::Other)?;
                lock.remove(reference.as_str())
            });
            if let Some(commit) = commit {
                commit(action)
            } else {
                action()
            }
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
    pasted_code: oneshot::Receiver<String>,
    pasted_sender: PastedCodeSender,
}

impl AnthropicOAuthSignInAttempt {
    /// Authorization URL to open in the user's browser for consent.
    #[must_use]
    pub fn authorization_url(&self) -> &Url {
        &self.authorization_url
    }

    /// Handle for finishing this attempt with a code pasted from the browser.
    #[must_use]
    pub fn code_sender(&self) -> PastedCodeSender {
        self.pasted_sender.clone()
    }
}

/// Delivers one pasted code to its sign-in attempt. Only the first submission is used.
#[derive(Clone)]
pub struct PastedCodeSender(Arc<Mutex<Option<oneshot::Sender<String>>>>);

impl PastedCodeSender {
    /// Hands the pasted text to the waiting attempt. Returns false when it already received a
    /// code or has finished.
    pub fn submit(&self, text: String) -> bool {
        let sender = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        sender.is_some_and(|sender| sender.send(text).is_ok())
    }
}

impl fmt::Debug for PastedCodeSender {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PastedCodeSender([REDACTED])")
    }
}

async fn pasted_code_text(receiver: oneshot::Receiver<String>) -> String {
    match receiver.await {
        Ok(text) => text,
        // Every sender is gone, so no code can arrive; leave the callback to finish the attempt.
        Err(_) => std::future::pending().await,
    }
}

fn callback_code(
    callback: super::oauth_callback::Callback,
    state: &str,
) -> Result<String, OAuthError> {
    if callback.state != state {
        return Err(OAuthError::StateMismatch);
    }
    if callback.error.as_deref() == Some("access_denied") {
        return Err(OAuthError::UserCancelled);
    }
    if callback.error.is_some() {
        return Err(OAuthError::Other);
    }
    callback.code.ok_or(OAuthError::Other)
}

/// Reads the authorization code from the full address of the redirect page or from the
/// `code#state` text the console shows, and checks its state against this attempt.
fn pasted_authorization_code(text: &str, state: &str) -> Result<String, OAuthError> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > MAX_PASTED_CODE_CHARS {
        return Err(OAuthError::InvalidPastedCode);
    }
    let (code, pasted_state) = if text.contains("://") {
        let url = Url::parse(text).map_err(|_| OAuthError::InvalidPastedCode)?;
        let (mut code, mut state, mut error) = (None, None, None);
        for (key, value) in url.query_pairs() {
            match key.as_ref() {
                "code" => code = Some(value.into_owned()),
                "state" => state = Some(value.into_owned()),
                "error" => error = Some(value.into_owned()),
                _ => {}
            }
        }
        if error.as_deref() == Some("access_denied") {
            return Err(OAuthError::UserCancelled);
        }
        (code, state)
    } else {
        text.split_once('#').map_or((None, None), |(code, state)| {
            (Some(code.to_owned()), Some(state.to_owned()))
        })
    };
    let present = |value: Option<String>| value.filter(|value| !value.trim().is_empty());
    let (Some(code), Some(pasted_state)) = (present(code), present(pasted_state)) else {
        return Err(OAuthError::InvalidPastedCode);
    };
    if pasted_state != state {
        return Err(OAuthError::StateMismatch);
    }
    Ok(code)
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
        return Err(super::oauth_common::oauth_http_error(response).await);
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
