mod begin_diagnostics;

use super::oauth_file_lock::{OAuthFileLock, ProfileLock, profile_lock as shared_profile_lock};
use super::{
    Secret,
    oauth_callback::wait_for_callback,
    oauth_common::{KeychainService, OAuthError, pkce_challenge, random_value, token_expiry},
    shared::parse_scope_tokens,
    unix_now,
};
use crate::CredentialRef;
use begin_diagnostics::{BeginFailureStep, record_begin_failure};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header, jwk::JwkSet};
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{collections::BTreeSet, fmt, path::PathBuf, sync::Arc, time::Duration};
use tokio::{net::TcpListener, sync::Mutex as AsyncMutex};
use url::Url;

const AUTHORIZATION_ENDPOINT: &str = "https://auth.openai.com/api/accounts/authorize";
const TOKEN_ENDPOINT: &str = "https://auth.openai.com/api/accounts/oauth/token";
const JWKS_ENDPOINT: &str = "https://auth.openai.com/.well-known/jwks.json";
const DISCOVERY_ENDPOINT: &str = "https://auth.openai.com/.well-known/openid-configuration";
const ISSUER: &str = "https://auth.openai.com";
const RESOURCE: &str = "https://api.openai.com/v1";
const CALLBACK_PATH: &str = "/auth/callback";
const TOKEN_TIMEOUT: Duration = Duration::from_secs(20);
const EARLY_REFRESH: Duration = Duration::from_secs(60);
const REQUIRED_SCOPES: [&str; 2] = ["resource.invoke", "chatgpt.tokens.use.direct"];
const IDENTITY_SCOPES: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
pub(super) const KEYCHAIN_SERVICE: &str = "com.hull.desktop.openai-siwc";
const HOST_ID_ACCOUNT: &str = "ext-agent-host-id";

/// Result of signing out. A failed remote revoke still clears local tokens.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RevocationOutcome {
    Confirmed,
    NotConfirmed,
}

/// Hull-owned `OpenAI` `ChatGPT` plan credentials stored in a dedicated Keychain service.
///
/// The record is one Keychain password per registered `OpenAI` client ID. It includes
/// the issued client ID, validated account identity, OAuth tokens, grants and expiry.
#[derive(Clone)]
pub struct KeychainOpenAiSiwcStore {
    keychain: KeychainService,
}

impl KeychainOpenAiSiwcStore {
    fn new() -> Result<Self, OAuthError> {
        Ok(Self {
            keychain: KeychainService::open(KEYCHAIN_SERVICE)?,
        })
    }

    fn load_host_id(&self) -> Result<Option<String>, OAuthError> {
        Ok(self
            .keychain
            .get(HOST_ID_ACCOUNT)?
            .filter(|value| !value.trim().is_empty()))
    }

    fn save_host_id(&self, host_id: &str) -> Result<(), OAuthError> {
        self.keychain.set(HOST_ID_ACCOUNT, host_id)
    }

    fn load_profile(&self, reference: &CredentialRef) -> Result<Option<StoredProfile>, OAuthError> {
        self.keychain.load(&profile_account(reference))
    }

    fn save_profile(
        &self,
        reference: &CredentialRef,
        profile: &StoredProfile,
    ) -> Result<(), OAuthError> {
        self.keychain.save(&profile_account(reference), profile)
    }
}

impl fmt::Debug for KeychainOpenAiSiwcStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("KeychainOpenAiSiwcStore([REDACTED])")
    }
}

fn profile_account(reference: &CredentialRef) -> String {
    format!("profile:{}", reference.as_str())
}

/// Provider-owned SIWC sign-in, token refresh and Keychain persistence.
#[derive(Clone)]
pub struct OpenAiSiwcSessionManager {
    inner: Arc<ManagerInner>,
}

struct ManagerInner {
    client: Client,
    store: KeychainOpenAiSiwcStore,
    endpoints: Endpoints,
    host_id_lock: AsyncMutex<()>,
    lock_root: PathBuf,
}

fn profile_lock(reference: &CredentialRef) -> Arc<ProfileLock> {
    shared_profile_lock(&profile_account(reference))
}

#[derive(Clone)]
struct Endpoints {
    authorization: Url,
    token: Url,
    jwks: Url,
    discovery: Url,
}

impl Endpoints {
    fn production() -> Result<Self, OAuthError> {
        Ok(Self {
            authorization: Url::parse(AUTHORIZATION_ENDPOINT).map_err(OAuthError::with_source)?,
            token: Url::parse(TOKEN_ENDPOINT).map_err(OAuthError::with_source)?,
            jwks: Url::parse(JWKS_ENDPOINT).map_err(OAuthError::with_source)?,
            discovery: Url::parse(DISCOVERY_ENDPOINT).map_err(OAuthError::with_source)?,
        })
    }
}

impl OpenAiSiwcSessionManager {
    /// Create a production manager with refresh locks stored under `lock_root`.
    ///
    /// # Errors
    /// Returns an error when the Keychain store or HTTP client cannot be initialized.
    pub fn new_with_lock_root(lock_root: impl Into<PathBuf>) -> Result<Self, OAuthError> {
        let store = KeychainOpenAiSiwcStore::new()?;
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(TOKEN_TIMEOUT)
            .build()
            .map_err(OAuthError::with_source)?;
        Ok(Self {
            inner: Arc::new(ManagerInner {
                client,
                store,
                endpoints: Endpoints::production()?,
                host_id_lock: AsyncMutex::new(()),
                lock_root: lock_root.into(),
            }),
        })
    }

    /// Start a new authorization-code flow. Pass a saved reference to reauthorize
    /// that registration, or `None` to add a new `ChatGPT` account/workspace.
    ///
    /// # Errors
    /// Returns an error if the existing registration cannot be loaded or the loopback
    /// callback listener cannot be created.
    pub async fn begin_sign_in(
        &self,
        existing: Option<CredentialRef>,
    ) -> Result<OpenAiSiwcSignInAttempt, OAuthError> {
        let (saved, epoch) = if let Some(reference) = existing.as_ref() {
            let guard = profile_lock(reference).lock_owned().await;
            let saved = self
                .load_profile(reference)
                .await
                .map_err(|error| record_begin_failure(BeginFailureStep::ProfileRead, error))?
                .ok_or_else(|| {
                    record_begin_failure(BeginFailureStep::ProfileMissing, OAuthError::Other)
                })?;
            (Some(saved), *guard)
        } else {
            (None, 0)
        };
        let host_id = self.host_id().await?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.map_err(|error| {
            record_begin_failure(
                BeginFailureStep::LoopbackBind,
                OAuthError::with_source(error),
            )
        })?;
        let address = listener.local_addr().map_err(|error| {
            record_begin_failure(
                BeginFailureStep::LoopbackAddress,
                OAuthError::with_source(error),
            )
        })?;
        if !address.ip().is_loopback() {
            return Err(record_begin_failure(
                BeginFailureStep::LoopbackValidation,
                OAuthError::Other,
            ));
        }
        let redirect_uri = format!("http://127.0.0.1:{}{CALLBACK_PATH}", address.port());
        let state = random_value(32)
            .map_err(|error| record_begin_failure(BeginFailureStep::Entropy, error))?;
        let nonce = random_value(32)
            .map_err(|error| record_begin_failure(BeginFailureStep::Entropy, error))?;
        let verifier = random_value(32)
            .map_err(|error| record_begin_failure(BeginFailureStep::Entropy, error))?;
        let challenge = pkce_challenge(&verifier);

        let client_id = saved
            .as_ref()
            .map_or("dynamic_agent_client", |profile| profile.client_id.as_str());
        let mut authorization_url = self.inner.endpoints.authorization.clone();
        {
            let mut query = authorization_url.query_pairs_mut();
            query
                .append_pair("client_id", client_id)
                .append_pair("ext_agent_host_id", &host_id)
                .append_pair("response_type", "code")
                .append_pair("redirect_uri", &redirect_uri)
                .append_pair("scope", IDENTITY_SCOPES)
                .append_pair("resource", RESOURCE)
                .append_pair("state", &state)
                .append_pair("nonce", &nonce)
                .append_pair("code_challenge_method", "S256")
                .append_pair("code_challenge", &challenge);
            if let Some(profile) = saved.as_ref() {
                if !profile.id_token.is_empty() {
                    query.append_pair("id_token_hint", &profile.id_token);
                }
                if let Some(email) = profile.email.as_deref() {
                    query.append_pair("login_hint", email);
                }
            } else {
                query.append_pair("agent_name_hint", "Hull");
            }
        }
        Ok(OpenAiSiwcSignInAttempt {
            listener,
            authorization_url,
            redirect_uri,
            state,
            nonce,
            verifier,
            host_id,
            epoch,
            saved,
        })
    }

    /// Complete a pending authorization after the user approves it in the system browser.
    /// All credentials remain in memory until state, signature, issuer, audience, expiry,
    /// nonce, identity and plan-use scopes have been validated.
    ///
    /// # Errors
    /// Returns a redacted error if callback validation, token exchange, identity validation,
    /// scope validation, or Keychain persistence fails.
    pub async fn complete_sign_in(
        &self,
        attempt: OpenAiSiwcSignInAttempt,
        commit: Option<super::CredentialCommit>,
    ) -> Result<CredentialRef, OAuthError> {
        if let Some(saved) = attempt.saved.as_ref() {
            let reference = CredentialRef::from(saved.client_id.as_str());
            if *profile_lock(&reference).lock().await != attempt.epoch {
                return Err(OAuthError::Other);
            }
        }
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
        let client_id = match (attempt.saved.as_ref(), callback.client_id.as_deref()) {
            (Some(saved), Some(returned)) if returned != saved.client_id => {
                return Err(OAuthError::Other);
            }
            (Some(saved), _) => saved.client_id.clone(),
            (None, Some(returned))
                if !returned.trim().is_empty() && returned != "dynamic_agent_client" =>
            {
                returned.to_owned()
            }
            (None, _) => return Err(OAuthError::Other),
        };
        let response: TokenResponse = self
            .token_request(&[
                ("grant_type", "authorization_code"),
                ("client_id", &client_id),
                ("code", &code),
                ("code_verifier", &attempt.verifier),
                ("redirect_uri", &attempt.redirect_uri),
                ("resource", RESOURCE),
            ])
            .await?;
        validate_access_token(
            &response.access_token,
            &response.token_type,
            response.expires_in,
        )?;
        validate_token_value(&response.refresh_token)?;
        validate_token_value(&response.id_token)?;
        let grants = parse_scope_tokens(&response.scope).into_iter().collect();
        require_plan_scopes(&grants)?;
        let identity = self
            .validate_id_token(&response.id_token, &client_id, &attempt.nonce)
            .await?;
        if let Some(saved) = attempt.saved.as_ref()
            && saved.subject != identity.subject
        {
            return Err(OAuthError::Other);
        }
        let reference = CredentialRef::from(client_id.as_str());
        let account_id = super::model_list::codex_account_id(&response.id_token)
            .or_else(|| super::model_list::codex_account_id(&response.access_token));
        let profile = StoredProfile {
            account_id,
            client_id,
            subject: identity.subject,
            email: identity.email,
            access_token: response.access_token,
            refresh_token: response.refresh_token,
            id_token: response.id_token,
            expires_at: token_expiry(response.expires_in)?,
            scopes: grants.into_iter().collect(),
            host_id: attempt.host_id,
        };
        let guard = profile_lock(&reference).lock_owned().await;
        if attempt.saved.is_some() && *guard != attempt.epoch {
            return Err(OAuthError::Other);
        }
        self.save_profile_locked(reference.clone(), profile, guard, commit, true)
            .await?;
        Ok(reference)
    }

    /// Return a currently valid access token, refreshing and persisting rotated tokens first.
    /// Returns `None` only when no profile exists for the reference.
    ///
    /// # Errors
    /// Returns a redacted authentication error if the stored session is invalid or refresh
    /// fails.
    pub async fn valid_access_token(
        &self,
        reference: &CredentialRef,
    ) -> Result<Option<(Secret, Option<String>)>, OAuthError> {
        let guard = profile_lock(reference).lock_owned().await;
        let Some(profile) = self.load_profile(reference).await? else {
            return Ok(None);
        };
        validate_stored_profile(&profile)?;
        if profile.expires_at > unix_now().saturating_add(EARLY_REFRESH.as_secs()) {
            tracing::info!(
                provider = "openai",
                remaining_seconds = profile.expires_at.saturating_sub(unix_now()),
                refresh_attempted = false,
                "provider token lifetime"
            );
            return Ok(Some(profile.into_access_token()));
        }
        let file_lock = OAuthFileLock::acquire(&self.inner.lock_root, "openai", reference.as_str())
            .await
            .map_err(OAuthError::with_source)?;
        let Some(profile) = self.load_profile(reference).await? else {
            return Ok(None);
        };
        validate_stored_profile(&profile)?;
        if profile.expires_at > unix_now().saturating_add(EARLY_REFRESH.as_secs()) {
            tracing::info!(
                provider = "openai",
                remaining_seconds = profile.expires_at.saturating_sub(unix_now()),
                refresh_attempted = false,
                "provider token lifetime"
            );
            return Ok(Some(profile.into_access_token()));
        }
        tracing::info!(
            provider = "openai",
            remaining_seconds = profile.expires_at.saturating_sub(unix_now()),
            refresh_attempted = true,
            "provider token lifetime"
        );
        let manager = self.clone();
        let reference = reference.clone();
        tokio::spawn(async move {
            manager
                .refresh_access_token(reference, profile, guard, file_lock)
                .await
        })
        .await
        .map_err(OAuthError::with_source)?
        .map(Some)
    }

    /// Return the saved session expiry without refreshing or exposing token material.
    ///
    /// `None` means there is no usable locally saved profile for this reference. Expired
    /// profiles are still reported because they may be refreshable during a request.
    ///
    /// # Errors
    /// Returns a redacted error when Keychain access fails or the saved profile is invalid.
    pub async fn session_expires_at(
        &self,
        reference: &CredentialRef,
    ) -> Result<Option<u64>, OAuthError> {
        let Some(profile) = self.load_profile(reference).await? else {
            return Ok(None);
        };
        if profile.access_token.is_empty()
            || profile.refresh_token.is_empty()
            || profile.expires_at == 0
        {
            return Ok(None);
        }
        validate_stored_profile(&profile)?;
        Ok(Some(profile.expires_at))
    }

    async fn refresh_access_token(
        &self,
        reference: CredentialRef,
        mut profile: StoredProfile,
        guard: tokio::sync::OwnedMutexGuard<u64>,
        _file_lock: OAuthFileLock,
    ) -> Result<(Secret, Option<String>), OAuthError> {
        let response: RefreshResponse = self
            .token_request(&[
                ("grant_type", "refresh_token"),
                ("client_id", profile.client_id.as_str()),
                ("refresh_token", profile.refresh_token.as_str()),
                ("resource", RESOURCE),
            ])
            .await?;
        validate_access_token(
            &response.access_token,
            &response.token_type,
            response.expires_in,
        )?;
        if let Some(scopes) = response.scope.as_deref() {
            let scopes = parse_scope_tokens(scopes).into_iter().collect();
            require_plan_scopes(&scopes)?;
            profile.scopes = scopes.into_iter().collect();
        }
        profile.access_token = response.access_token;
        if let Some(refresh_token) = response.refresh_token {
            validate_token_value(&refresh_token)?;
            profile.refresh_token = refresh_token;
        }
        profile.expires_at = token_expiry(response.expires_in)?;
        if profile.account_id.is_none() {
            profile.account_id = super::model_list::codex_account_id(&profile.id_token)
                .or_else(|| super::model_list::codex_account_id(&profile.access_token));
        }
        let token = Secret::new(profile.access_token.clone());
        let account = profile.account_id.clone();
        self.save_profile_locked(reference, profile, guard, None, false)
            .await?;
        Ok((token, account))
    }

    /// Revoke the renewable session, then clear local tokens even if remote revocation fails.
    ///
    /// # Errors
    /// Returns an error if the local session cannot be read or removed. Remote revocation
    /// failure is represented by [`RevocationOutcome::NotConfirmed`].
    pub async fn sign_out(
        &self,
        reference: &CredentialRef,
        commit: Option<super::CredentialCommit>,
    ) -> Result<RevocationOutcome, OAuthError> {
        let lock = profile_lock(reference);
        let guard = lock.lock_owned().await;
        let _file_lock =
            OAuthFileLock::acquire(&self.inner.lock_root, "openai", reference.as_str())
                .await
                .map_err(OAuthError::with_source)?;
        let Some(mut profile) = self.load_profile(reference).await? else {
            return Ok(RevocationOutcome::Confirmed);
        };
        let refresh_token = std::mem::take(&mut profile.refresh_token);
        let client_id = profile.client_id.clone();
        profile.access_token.clear();
        profile.id_token.clear();
        self.save_profile_locked(reference.clone(), profile, guard, commit, true)
            .await?;
        let endpoint = self.revocation_endpoint().await.ok();
        let revoked = if let Some(endpoint) = endpoint {
            self.inner
                .client
                .post(endpoint)
                .form(&[
                    ("token", refresh_token.as_str()),
                    ("token_type_hint", "refresh_token"),
                    ("client_id", client_id.as_str()),
                ])
                .send()
                .await
                .is_ok_and(|response| response.status() == StatusCode::OK)
        } else {
            false
        };
        Ok(if revoked {
            RevocationOutcome::Confirmed
        } else {
            RevocationOutcome::NotConfirmed
        })
    }

    async fn host_id(&self) -> Result<String, OAuthError> {
        let _guard = self.inner.host_id_lock.lock().await;
        if let Some(host_id) = self
            .load_host_id()
            .await
            .map_err(|error| record_begin_failure(BeginFailureStep::KeychainRead, error))?
        {
            return Ok(host_id);
        }
        let host_id = random_host_id()
            .map_err(|error| record_begin_failure(BeginFailureStep::Entropy, error))?;
        self.save_host_id(host_id.clone())
            .await
            .map_err(|error| record_begin_failure(BeginFailureStep::KeychainWrite, error))?;
        Ok(host_id)
    }

    async fn token_request<T>(&self, form: &[(&str, &str)]) -> Result<T, OAuthError>
    where
        T: DeserializeOwned,
    {
        let response = self
            .inner
            .client
            .post(self.inner.endpoints.token.clone())
            .form(form)
            .send()
            .await
            .map_err(OAuthError::with_source)?;
        if !response.status().is_success() {
            return Err(super::oauth_common::oauth_http_error(response).await);
        }
        response
            .error_for_status()
            .map_err(OAuthError::with_source)?
            .json()
            .await
            .map_err(OAuthError::with_source)
    }

    async fn validate_id_token(
        &self,
        token: &str,
        client_id: &str,
        nonce: &str,
    ) -> Result<ValidatedIdentity, OAuthError> {
        let response = self
            .inner
            .client
            .get(self.inner.endpoints.jwks.clone())
            .send()
            .await
            .map_err(OAuthError::with_source)?
            .error_for_status()
            .map_err(OAuthError::with_source)?;
        let jwks: JwkSet = response.json().await.map_err(OAuthError::with_source)?;
        let header = decode_header(token).map_err(OAuthError::with_source)?;
        if header.alg != Algorithm::RS256 {
            return Err(OAuthError::Other);
        }
        let kid = header.kid.ok_or(OAuthError::Other)?;
        let jwk = jwks
            .keys
            .iter()
            .find(|key| key.common.key_id.as_deref() == Some(kid.as_str()))
            .ok_or(OAuthError::Other)?;
        let key = DecodingKey::from_jwk(jwk).map_err(OAuthError::with_source)?;
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(&[ISSUER]);
        validation.set_audience(&[client_id]);
        validation.set_required_spec_claims(&["iss", "sub", "aud", "exp"]);
        validation.validate_exp = true;
        validation.validate_nbf = true;
        validation.leeway = 0;
        let data =
            decode::<IdTokenClaims>(token, &key, &validation).map_err(OAuthError::with_source)?;
        if data.claims.nonce != nonce || data.claims.subject.trim().is_empty() {
            return Err(OAuthError::Other);
        }
        Ok(ValidatedIdentity {
            subject: data.claims.subject,
            email: data.claims.email,
        })
    }

    async fn revocation_endpoint(&self) -> Result<Url, OAuthError> {
        #[derive(Deserialize)]
        struct Discovery {
            revocation_endpoint: String,
        }
        let discovery = self
            .inner
            .client
            .get(self.inner.endpoints.discovery.clone())
            .send()
            .await
            .map_err(OAuthError::with_source)?
            .error_for_status()
            .map_err(OAuthError::with_source)?
            .json::<Discovery>()
            .await
            .map_err(OAuthError::with_source)?;
        let endpoint =
            Url::parse(&discovery.revocation_endpoint).map_err(OAuthError::with_source)?;
        if endpoint.scheme() != "https" || endpoint.host_str() != Some("auth.openai.com") {
            return Err(OAuthError::Other);
        }
        Ok(endpoint)
    }

    async fn load_host_id(&self) -> Result<Option<String>, OAuthError> {
        let store = self.inner.store.clone();
        tokio::task::spawn_blocking(move || store.load_host_id())
            .await
            .map_err(OAuthError::with_source)?
    }

    async fn save_host_id(&self, host_id: String) -> Result<(), OAuthError> {
        let store = self.inner.store.clone();
        tokio::task::spawn_blocking(move || store.save_host_id(&host_id))
            .await
            .map_err(OAuthError::with_source)?
    }

    async fn load_profile(
        &self,
        reference: &CredentialRef,
    ) -> Result<Option<StoredProfile>, OAuthError> {
        let store = self.inner.store.clone();
        let reference = reference.clone();
        tokio::task::spawn_blocking(move || store.load_profile(&reference))
            .await
            .map_err(OAuthError::with_source)?
    }

    async fn save_profile_locked(
        &self,
        reference: CredentialRef,
        profile: StoredProfile,
        mut guard: tokio::sync::OwnedMutexGuard<u64>,
        commit: Option<super::CredentialCommit>,
        advance: bool,
    ) -> Result<(), OAuthError> {
        let store = self.inner.store.clone();
        tokio::task::spawn_blocking(move || {
            let action: Box<dyn FnOnce() -> Result<(), OAuthError> + Send> = Box::new(move || {
                if advance {
                    *guard = guard.saturating_add(1);
                }
                store.save_profile(&reference, &profile)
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

impl fmt::Debug for OpenAiSiwcSessionManager {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("OpenAiSiwcSessionManager([REDACTED])")
    }
}

/// One pending SIWC authorization. It owns a one-use loopback listener and PKCE material.
pub struct OpenAiSiwcSignInAttempt {
    listener: TcpListener,
    authorization_url: Url,
    redirect_uri: String,
    state: String,
    nonce: String,
    verifier: String,
    host_id: String,
    epoch: u64,
    saved: Option<StoredProfile>,
}

impl OpenAiSiwcSignInAttempt {
    /// Authorization URL to open with the operating system's browser.
    #[must_use]
    pub fn authorization_url(&self) -> &Url {
        &self.authorization_url
    }
}

impl fmt::Debug for OpenAiSiwcSignInAttempt {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("OpenAiSiwcSignInAttempt([REDACTED])")
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct StoredProfile {
    #[serde(default)]
    account_id: Option<String>,
    client_id: String,
    subject: String,
    email: Option<String>,
    access_token: String,
    refresh_token: String,
    id_token: String,
    expires_at: u64,
    scopes: Vec<String>,
    host_id: String,
}

impl StoredProfile {
    fn into_access_token(self) -> (Secret, Option<String>) {
        let account = self
            .account_id
            .or_else(|| super::model_list::codex_account_id(&self.id_token))
            .or_else(|| super::model_list::codex_account_id(&self.access_token));
        (Secret::new(self.access_token), account)
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: String,
    id_token: String,
    token_type: String,
    expires_in: u64,
    scope: String,
}

#[derive(Deserialize)]
struct RefreshResponse {
    access_token: String,
    refresh_token: Option<String>,
    token_type: String,
    expires_in: u64,
    scope: Option<String>,
}

#[derive(Deserialize)]
struct IdTokenClaims {
    #[serde(rename = "sub")]
    subject: String,
    nonce: String,
    email: Option<String>,
}

struct ValidatedIdentity {
    subject: String,
    email: Option<String>,
}

fn random_host_id() -> Result<String, OAuthError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(OAuthError::with_source)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(format!("urn:uuid:{}", uuid::Uuid::from_bytes(bytes)))
}

fn require_plan_scopes(scopes: &BTreeSet<String>) -> Result<(), OAuthError> {
    if REQUIRED_SCOPES
        .iter()
        .all(|required| scopes.contains(*required))
    {
        Ok(())
    } else {
        Err(OAuthError::Other)
    }
}

fn validate_access_token(token: &str, token_type: &str, expires_in: u64) -> Result<(), OAuthError> {
    validate_token_value(token)?;
    if expires_in == 0 || !token_type.eq_ignore_ascii_case("bearer") {
        return Err(OAuthError::Other);
    }
    Ok(())
}

fn validate_token_value(value: &str) -> Result<(), OAuthError> {
    if value.trim().is_empty() {
        Err(OAuthError::Other)
    } else {
        Ok(())
    }
}

fn validate_stored_profile(profile: &StoredProfile) -> Result<(), OAuthError> {
    for value in [
        profile.client_id.as_str(),
        profile.subject.as_str(),
        profile.access_token.as_str(),
        profile.refresh_token.as_str(),
        profile.id_token.as_str(),
        profile.host_id.as_str(),
    ] {
        validate_token_value(value)?;
    }
    if profile.expires_at == 0 {
        return Err(OAuthError::Other);
    }
    require_plan_scopes(&profile.scopes.iter().cloned().collect())
}

#[cfg(test)]
pub(super) mod tests;
