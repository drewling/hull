use super::Secret;
use super::oauth_file_lock::{OAuthFileLock, default_lock_root};
use crate::CredentialRef;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header, jwk::JwkSet};
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap},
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
    sync::Mutex as AsyncMutex,
    time::timeout,
};
use url::Url;

const AUTHORIZATION_ENDPOINT: &str = "https://auth.openai.com/api/accounts/authorize";
const TOKEN_ENDPOINT: &str = "https://auth.openai.com/api/accounts/oauth/token";
const JWKS_ENDPOINT: &str = "https://auth.openai.com/.well-known/jwks.json";
const DISCOVERY_ENDPOINT: &str = "https://auth.openai.com/.well-known/openid-configuration";
const ISSUER: &str = "https://auth.openai.com";
const RESOURCE: &str = "https://api.openai.com/v1";
const CALLBACK_PATH: &str = "/auth/callback";
const CALLBACK_LIMIT: usize = 8 * 1024;
const CALLBACK_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_CALLBACK_ATTEMPTS: usize = 5;
const TOKEN_TIMEOUT: Duration = Duration::from_secs(20);
const EARLY_REFRESH: Duration = Duration::from_secs(60);
const REQUIRED_SCOPES: [&str; 2] = ["resource.invoke", "chatgpt.tokens.use.direct"];
const IDENTITY_SCOPES: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
const KEYCHAIN_SERVICE: &str = "com.hull.desktop.openai-siwc";
const HOST_ID_ACCOUNT: &str = "ext-agent-host-id";

/// A redacted failure from Hull's Sign in with `ChatGPT` flow.
#[derive(Clone, Error)]
pub enum OpenAiSiwcError {
    /// The Keychain reported that its secure storage could not be accessed.
    #[error("OpenAI sign-in failed")]
    KeychainDenied,
    /// A keychain access failure with its original diagnostic retained as a source.
    #[error("OpenAI sign-in failed")]
    KeychainDeniedCause(#[source] Arc<dyn StdError + Send + Sync>),
    /// An OAuth, validation, or unclassified Keychain operation failed.
    #[error("OpenAI sign-in failed")]
    Other,
    /// An operation failure with its original diagnostic retained as a source.
    #[error("OpenAI sign-in failed")]
    OtherCause(#[source] Arc<dyn StdError + Send + Sync>),
}

impl PartialEq for OpenAiSiwcError {
    fn eq(&self, other: &Self) -> bool {
        self.is_keychain_denied() == other.is_keychain_denied()
    }
}

impl Eq for OpenAiSiwcError {}

impl fmt::Debug for OpenAiSiwcError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("OpenAiSiwcError([REDACTED])")
    }
}

impl OpenAiSiwcError {
    /// Whether the failure came from the Keychain's explicit no-storage-access category.
    #[must_use]
    pub const fn is_keychain_denied(&self) -> bool {
        matches!(self, Self::KeychainDenied | Self::KeychainDeniedCause(_))
    }

    fn from_keyring_error(error: keyring_core::error::Error) -> Self {
        let denied = matches!(&error, keyring_core::error::Error::NoStorageAccess(_));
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
    store: Arc<keyring_core::api::CredentialStore>,
}

impl KeychainOpenAiSiwcStore {
    /// Open Hull's dedicated `OpenAI` SIWC namespace in the user's macOS login Keychain.
    ///
    /// # Errors
    /// Returns an error when the Keychain service cannot be opened or the target platform
    /// does not provide the macOS Keychain backend.
    pub fn new() -> Result<Self, OpenAiSiwcError> {
        #[cfg(target_os = "macos")]
        {
            let store: Arc<keyring_core::api::CredentialStore> =
                apple_native_keyring_store::keychain::Store::new()
                    .map_err(OpenAiSiwcError::from_keyring_error)?;
            Ok(Self { store })
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err(OpenAiSiwcError::Other)
        }
    }

    #[cfg(test)]
    fn with_store(store: Arc<keyring_core::api::CredentialStore>) -> Self {
        Self { store }
    }

    fn entry(&self, account: &str) -> Result<keyring_core::Entry, OpenAiSiwcError> {
        if account.is_empty() {
            return Err(OpenAiSiwcError::Other);
        }
        self.store
            .build(KEYCHAIN_SERVICE, account, None)
            .map_err(OpenAiSiwcError::from_keyring_error)
    }

    fn load_host_id(&self) -> Result<Option<String>, OpenAiSiwcError> {
        match self.entry(HOST_ID_ACCOUNT)?.get_password() {
            Ok(value) if !value.trim().is_empty() => Ok(Some(value)),
            Ok(_) | Err(keyring_core::error::Error::NoEntry) => Ok(None),
            Err(error) => Err(OpenAiSiwcError::from_keyring_error(error)),
        }
    }

    fn save_host_id(&self, host_id: &str) -> Result<(), OpenAiSiwcError> {
        self.entry(HOST_ID_ACCOUNT)?
            .set_password(host_id)
            .map_err(OpenAiSiwcError::from_keyring_error)
    }

    fn load_profile(
        &self,
        reference: &CredentialRef,
    ) -> Result<Option<StoredProfile>, OpenAiSiwcError> {
        let account = profile_account(reference);
        match self.entry(&account)?.get_password() {
            Ok(value) => serde_json::from_str(&value)
                .map(Some)
                .map_err(OpenAiSiwcError::with_source),
            Err(keyring_core::error::Error::NoEntry) => Ok(None),
            Err(error) => Err(OpenAiSiwcError::from_keyring_error(error)),
        }
    }

    fn save_profile(
        &self,
        reference: &CredentialRef,
        profile: &StoredProfile,
    ) -> Result<(), OpenAiSiwcError> {
        let serialized = serde_json::to_string(profile).map_err(OpenAiSiwcError::with_source)?;
        self.entry(&profile_account(reference))?
            .set_password(&serialized)
            .map_err(OpenAiSiwcError::from_keyring_error)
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

type ProfileLock = AsyncMutex<u64>;
static PROFILE_LOCKS: OnceLock<Mutex<HashMap<String, Arc<ProfileLock>>>> = OnceLock::new();

fn profile_lock(reference: &CredentialRef) -> Arc<ProfileLock> {
    let registry = PROFILE_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut locks = registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let key = profile_account(reference);
    if let Some(lock) = locks.get(&key) {
        return Arc::clone(lock);
    }
    let lock = Arc::new(AsyncMutex::new(0));
    locks.insert(key, Arc::clone(&lock));
    lock
}

#[derive(Clone)]
struct Endpoints {
    authorization: Url,
    token: Url,
    jwks: Url,
    discovery: Url,
}

impl Endpoints {
    fn production() -> Self {
        // These checked-in endpoint literals are the only values used here; user config is not parsed.
        Self {
            authorization: Url::parse(AUTHORIZATION_ENDPOINT).expect("valid static URL"),
            token: Url::parse(TOKEN_ENDPOINT).expect("valid static URL"),
            jwks: Url::parse(JWKS_ENDPOINT).expect("valid static URL"),
            discovery: Url::parse(DISCOVERY_ENDPOINT).expect("valid static URL"),
        }
    }
}

impl OpenAiSiwcSessionManager {
    /// Create the production manager backed by Hull's `OpenAI` SIWC Keychain service.
    ///
    /// # Errors
    /// Returns an error when the Keychain store or HTTP client cannot be initialized.
    pub fn new() -> Result<Self, OpenAiSiwcError> {
        let lock_root = default_lock_root().map_err(OpenAiSiwcError::with_source)?;
        Self::new_with_lock_root(lock_root)
    }

    /// Create a production manager with refresh locks stored under `lock_root`.
    ///
    /// # Errors
    /// Returns an error when the Keychain store or HTTP client cannot be initialized.
    pub fn new_with_lock_root(lock_root: impl Into<PathBuf>) -> Result<Self, OpenAiSiwcError> {
        let store = KeychainOpenAiSiwcStore::new()?;
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(TOKEN_TIMEOUT)
            .build()
            .map_err(OpenAiSiwcError::with_source)?;
        Ok(Self {
            inner: Arc::new(ManagerInner {
                client,
                store,
                endpoints: Endpoints::production(),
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
    ) -> Result<OpenAiSiwcSignInAttempt, OpenAiSiwcError> {
        let (saved, epoch) = if let Some(reference) = existing.as_ref() {
            let guard = profile_lock(reference).lock_owned().await;
            let saved = self
                .load_profile(reference)
                .await?
                .ok_or(OpenAiSiwcError::Other)?;
            (Some(saved), *guard)
        } else {
            (None, 0)
        };
        let host_id = self.host_id().await?;
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(OpenAiSiwcError::with_source)?;
        let address = listener
            .local_addr()
            .map_err(OpenAiSiwcError::with_source)?;
        if !address.ip().is_loopback() {
            return Err(OpenAiSiwcError::Other);
        }
        let redirect_uri = format!("http://127.0.0.1:{}{CALLBACK_PATH}", address.port());
        let (state, nonce, verifier) = (random_value()?, random_value()?, random_value()?);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));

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
    ) -> Result<CredentialRef, OpenAiSiwcError> {
        if let Some(saved) = attempt.saved.as_ref() {
            let reference = CredentialRef::from(saved.client_id.as_str());
            if *profile_lock(&reference).lock().await != attempt.epoch {
                return Err(OpenAiSiwcError::Other);
            }
        }
        let callback = wait_for_callback(attempt.listener, &attempt.redirect_uri).await?;
        if callback.state != attempt.state {
            return Err(OpenAiSiwcError::Other);
        }
        if callback.error.as_deref() == Some("access_denied") || callback.error.is_some() {
            return Err(OpenAiSiwcError::Other);
        }
        let code = callback.code.ok_or(OpenAiSiwcError::Other)?;
        let client_id = match (attempt.saved.as_ref(), callback.client_id.as_deref()) {
            (Some(saved), Some(returned)) if returned != saved.client_id => {
                return Err(OpenAiSiwcError::Other);
            }
            (Some(saved), _) => saved.client_id.clone(),
            (None, Some(returned))
                if !returned.trim().is_empty() && returned != "dynamic_agent_client" =>
            {
                returned.to_owned()
            }
            (None, _) => return Err(OpenAiSiwcError::Other),
        };
        let response = self
            .exchange_code(&client_id, &code, &attempt.verifier, &attempt.redirect_uri)
            .await?;
        validate_token_value(&response.access_token)?;
        validate_token_value(&response.refresh_token)?;
        validate_token_value(&response.id_token)?;
        if response.expires_in == 0 {
            return Err(OpenAiSiwcError::Other);
        }
        if !response.token_type.eq_ignore_ascii_case("bearer") {
            return Err(OpenAiSiwcError::Other);
        }
        let grants = parse_scopes(&response.scope);
        require_plan_scopes(&grants)?;
        let identity = self
            .validate_id_token(&response.id_token, &client_id, &attempt.nonce)
            .await?;
        if let Some(saved) = attempt.saved.as_ref()
            && saved.subject != identity.subject
        {
            return Err(OpenAiSiwcError::Other);
        }
        let reference = CredentialRef::from(client_id.as_str());
        let profile = StoredProfile {
            client_id,
            subject: identity.subject,
            email: identity.email,
            access_token: response.access_token,
            refresh_token: response.refresh_token,
            id_token: response.id_token,
            expires_at: unix_now()
                .checked_add(response.expires_in)
                .ok_or(OpenAiSiwcError::Other)?,
            scopes: grants.into_iter().collect(),
            host_id: attempt.host_id,
        };
        let mut guard = profile_lock(&reference).lock_owned().await;
        if attempt.saved.is_some() && *guard != attempt.epoch {
            return Err(OpenAiSiwcError::Other);
        }
        *guard = guard.saturating_add(1);
        self.save_profile_locked(reference.clone(), profile, guard)
            .await?;
        Ok(reference)
    }

    /// Cancel a pending flow by dropping its one-use callback listener and PKCE state.
    pub fn cancel_sign_in(&self, attempt: OpenAiSiwcSignInAttempt) {
        drop(attempt);
    }

    /// Return a currently valid access token, refreshing and persisting rotated tokens first.
    ///
    /// # Errors
    /// Returns a redacted authentication error if the stored session is invalid or refresh
    /// fails.
    pub async fn valid_access_token(
        &self,
        reference: &CredentialRef,
    ) -> Result<Secret, OpenAiSiwcError> {
        self.valid_access_token_inner(reference).await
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
    ) -> Result<Option<u64>, OpenAiSiwcError> {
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

    async fn valid_access_token_inner(
        &self,
        reference: &CredentialRef,
    ) -> Result<Secret, OpenAiSiwcError> {
        let guard = profile_lock(reference).lock_owned().await;
        let profile = self
            .load_profile(reference)
            .await?
            .ok_or(OpenAiSiwcError::Other)?;
        validate_stored_profile(&profile)?;
        if profile.expires_at > unix_now().saturating_add(EARLY_REFRESH.as_secs()) {
            return Ok(Secret::new(profile.access_token));
        }
        let file_lock = OAuthFileLock::acquire(&self.inner.lock_root, "openai", reference.as_str())
            .await
            .map_err(OpenAiSiwcError::with_source)?;
        let profile = self
            .load_profile(reference)
            .await?
            .ok_or(OpenAiSiwcError::Other)?;
        validate_stored_profile(&profile)?;
        if profile.expires_at > unix_now().saturating_add(EARLY_REFRESH.as_secs()) {
            return Ok(Secret::new(profile.access_token));
        }
        let manager = self.clone();
        let reference = reference.clone();
        tokio::spawn(async move {
            manager
                .refresh_access_token(reference, profile, guard, file_lock)
                .await
        })
        .await
        .map_err(OpenAiSiwcError::with_source)?
    }

    async fn refresh_access_token(
        &self,
        reference: CredentialRef,
        mut profile: StoredProfile,
        guard: tokio::sync::OwnedMutexGuard<u64>,
        _file_lock: OAuthFileLock,
    ) -> Result<Secret, OpenAiSiwcError> {
        let refresh_token = profile.refresh_token.clone();
        let response = self.refresh(&profile.client_id, &refresh_token).await?;
        validate_token_value(&response.access_token)?;
        if response.expires_in == 0 {
            return Err(OpenAiSiwcError::Other);
        }
        if !response.token_type.eq_ignore_ascii_case("bearer") {
            return Err(OpenAiSiwcError::Other);
        }
        if let Some(scopes) = response.scope.as_deref() {
            let scopes = parse_scopes(scopes);
            require_plan_scopes(&scopes)?;
            profile.scopes = scopes.into_iter().collect();
        }
        require_plan_scopes(&profile.scopes.iter().cloned().collect())?;
        profile.access_token = response.access_token;
        if let Some(refresh_token) = response.refresh_token {
            validate_token_value(&refresh_token)?;
            profile.refresh_token = refresh_token;
        }
        profile.expires_at = unix_now()
            .checked_add(response.expires_in)
            .ok_or(OpenAiSiwcError::Other)?;
        let access_token = profile.access_token.clone();
        self.save_profile_locked(reference, profile, guard).await?;
        Ok(Secret::new(access_token))
    }

    /// Revoke the renewable session, then clear local tokens even if remote revocation fails.
    ///
    /// # Errors
    /// Returns an error if the local session cannot be read or removed. Remote revocation
    /// failure is represented by [`RevocationOutcome::NotConfirmed`].
    pub async fn sign_out(
        &self,
        reference: &CredentialRef,
    ) -> Result<RevocationOutcome, OpenAiSiwcError> {
        let lock = profile_lock(reference);
        let mut guard = lock.lock_owned().await;
        *guard = guard.saturating_add(1);
        let _file_lock =
            OAuthFileLock::acquire(&self.inner.lock_root, "openai", reference.as_str())
                .await
                .map_err(OpenAiSiwcError::with_source)?;
        let Some(mut profile) = self.load_profile(reference).await? else {
            return Ok(RevocationOutcome::Confirmed);
        };
        let refresh_token = profile.refresh_token.clone();
        let client_id = profile.client_id.clone();
        profile.access_token.clear();
        profile.refresh_token.clear();
        profile.id_token.clear();
        self.save_profile_locked(reference.clone(), profile, guard)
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

    async fn host_id(&self) -> Result<String, OpenAiSiwcError> {
        let _guard = self.inner.host_id_lock.lock().await;
        if let Some(host_id) = self.load_host_id().await? {
            return Ok(host_id);
        }
        let host_id = random_host_id()?;
        self.save_host_id(host_id.clone()).await?;
        Ok(host_id)
    }

    async fn exchange_code(
        &self,
        client_id: &str,
        code: &str,
        verifier: &str,
        redirect_uri: &str,
    ) -> Result<TokenResponse, OpenAiSiwcError> {
        self.inner
            .client
            .post(self.inner.endpoints.token.clone())
            .form(&[
                ("grant_type", "authorization_code"),
                ("client_id", client_id),
                ("code", code),
                ("code_verifier", verifier),
                ("redirect_uri", redirect_uri),
                ("resource", RESOURCE),
            ])
            .send()
            .await
            .map_err(OpenAiSiwcError::with_source)?
            .error_for_status()
            .map_err(OpenAiSiwcError::with_source)?
            .json()
            .await
            .map_err(OpenAiSiwcError::with_source)
    }

    async fn refresh(
        &self,
        client_id: &str,
        refresh_token: &str,
    ) -> Result<RefreshResponse, OpenAiSiwcError> {
        self.inner
            .client
            .post(self.inner.endpoints.token.clone())
            .form(&[
                ("grant_type", "refresh_token"),
                ("client_id", client_id),
                ("refresh_token", refresh_token),
                ("resource", RESOURCE),
            ])
            .send()
            .await
            .map_err(OpenAiSiwcError::with_source)?
            .error_for_status()
            .map_err(OpenAiSiwcError::with_source)?
            .json()
            .await
            .map_err(OpenAiSiwcError::with_source)
    }

    async fn validate_id_token(
        &self,
        token: &str,
        client_id: &str,
        nonce: &str,
    ) -> Result<ValidatedIdentity, OpenAiSiwcError> {
        let response = self
            .inner
            .client
            .get(self.inner.endpoints.jwks.clone())
            .send()
            .await
            .map_err(OpenAiSiwcError::with_source)?
            .error_for_status()
            .map_err(OpenAiSiwcError::with_source)?;
        let jwks: JwkSet = response
            .json()
            .await
            .map_err(OpenAiSiwcError::with_source)?;
        let header = decode_header(token).map_err(OpenAiSiwcError::with_source)?;
        if header.alg != Algorithm::RS256 {
            return Err(OpenAiSiwcError::Other);
        }
        let kid = header.kid.ok_or(OpenAiSiwcError::Other)?;
        let jwk = jwks
            .keys
            .iter()
            .find(|key| key.common.key_id.as_deref() == Some(kid.as_str()))
            .ok_or(OpenAiSiwcError::Other)?;
        let key = DecodingKey::from_jwk(jwk).map_err(OpenAiSiwcError::with_source)?;
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(&[ISSUER]);
        validation.set_audience(&[client_id]);
        validation.set_required_spec_claims(&["iss", "sub", "aud", "exp"]);
        validation.validate_exp = true;
        validation.validate_nbf = true;
        validation.leeway = 0;
        let data = decode::<IdTokenClaims>(token, &key, &validation)
            .map_err(OpenAiSiwcError::with_source)?;
        if data.claims.nonce != nonce || data.claims.subject.trim().is_empty() {
            return Err(OpenAiSiwcError::Other);
        }
        Ok(ValidatedIdentity {
            subject: data.claims.subject,
            email: data.claims.email,
        })
    }

    async fn revocation_endpoint(&self) -> Result<Url, OpenAiSiwcError> {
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
            .map_err(OpenAiSiwcError::with_source)?
            .error_for_status()
            .map_err(OpenAiSiwcError::with_source)?
            .json::<Discovery>()
            .await
            .map_err(OpenAiSiwcError::with_source)?;
        let endpoint =
            Url::parse(&discovery.revocation_endpoint).map_err(OpenAiSiwcError::with_source)?;
        if endpoint.scheme() != "https" || endpoint.host_str() != Some("auth.openai.com") {
            return Err(OpenAiSiwcError::Other);
        }
        Ok(endpoint)
    }

    async fn load_host_id(&self) -> Result<Option<String>, OpenAiSiwcError> {
        let store = self.inner.store.clone();
        tokio::task::spawn_blocking(move || store.load_host_id())
            .await
            .map_err(OpenAiSiwcError::with_source)?
    }

    async fn save_host_id(&self, host_id: String) -> Result<(), OpenAiSiwcError> {
        let store = self.inner.store.clone();
        tokio::task::spawn_blocking(move || store.save_host_id(&host_id))
            .await
            .map_err(OpenAiSiwcError::with_source)?
    }

    async fn load_profile(
        &self,
        reference: &CredentialRef,
    ) -> Result<Option<StoredProfile>, OpenAiSiwcError> {
        let store = self.inner.store.clone();
        let reference = reference.clone();
        tokio::task::spawn_blocking(move || store.load_profile(&reference))
            .await
            .map_err(OpenAiSiwcError::with_source)?
    }

    async fn save_profile_locked(
        &self,
        reference: CredentialRef,
        profile: StoredProfile,
        guard: tokio::sync::OwnedMutexGuard<u64>,
    ) -> Result<(), OpenAiSiwcError> {
        let store = self.inner.store.clone();
        tokio::task::spawn_blocking(move || {
            let result = store.save_profile(&reference, &profile);
            drop(guard);
            result
        })
        .await
        .map_err(OpenAiSiwcError::with_source)?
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

struct TokenResponse {
    access_token: String,
    refresh_token: String,
    id_token: String,
    token_type: String,
    expires_in: u64,
    scope: String,
}

impl<'de> Deserialize<'de> for TokenResponse {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Response {
            access_token: String,
            refresh_token: String,
            id_token: String,
            token_type: String,
            expires_in: u64,
            scope: String,
        }
        let response = Response::deserialize(deserializer)?;
        Ok(Self {
            access_token: response.access_token,
            refresh_token: response.refresh_token,
            id_token: response.id_token,
            token_type: response.token_type,
            expires_in: response.expires_in,
            scope: response.scope,
        })
    }
}

struct RefreshResponse {
    access_token: String,
    refresh_token: Option<String>,
    token_type: String,
    expires_in: u64,
    scope: Option<String>,
}

impl<'de> Deserialize<'de> for RefreshResponse {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Response {
            access_token: String,
            refresh_token: Option<String>,
            token_type: String,
            expires_in: u64,
            scope: Option<String>,
        }
        let response = Response::deserialize(deserializer)?;
        Ok(Self {
            access_token: response.access_token,
            refresh_token: response.refresh_token,
            token_type: response.token_type,
            expires_in: response.expires_in,
            scope: response.scope,
        })
    }
}

struct IdTokenClaims {
    subject: String,
    nonce: String,
    email: Option<String>,
}

impl<'de> Deserialize<'de> for IdTokenClaims {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Claims {
            sub: String,
            nonce: String,
            email: Option<String>,
        }
        let claims = Claims::deserialize(deserializer)?;
        Ok(Self {
            subject: claims.sub,
            nonce: claims.nonce,
            email: claims.email,
        })
    }
}

struct ValidatedIdentity {
    subject: String,
    email: Option<String>,
}

struct Callback {
    state: String,
    code: Option<String>,
    client_id: Option<String>,
    error: Option<String>,
}

async fn wait_for_callback(
    listener: TcpListener,
    redirect_uri: &str,
) -> Result<Callback, OpenAiSiwcError> {
    timeout(CALLBACK_TIMEOUT, async move {
        for _ in 0..MAX_CALLBACK_ATTEMPTS {
            let (stream, address) = listener
                .accept()
                .await
                .map_err(OpenAiSiwcError::with_source)?;
            if !address.ip().is_loopback() {
                continue;
            }
            if let Ok(callback) = parse_callback(stream, redirect_uri).await {
                return Ok(callback);
            }
        }
        Err(OpenAiSiwcError::Other)
    })
    .await
    .map_err(OpenAiSiwcError::with_source)?
}

async fn parse_callback(
    mut stream: TcpStream,
    redirect_uri: &str,
) -> Result<Callback, OpenAiSiwcError> {
    let result = parse_callback_request(&mut stream, redirect_uri).await;
    let (status, body) = if result.is_ok() {
        ("200 OK", "Hull sign-in received. Return to Hull.")
    } else {
        ("400 Bad Request", "Sign-in request rejected.")
    };
    let response = format!(
        "HTTP/1.1 {status}\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(response.as_bytes())
        .await
        .map_err(OpenAiSiwcError::with_source)?;
    result
}

async fn parse_callback_request(
    stream: &mut TcpStream,
    redirect_uri: &str,
) -> Result<Callback, OpenAiSiwcError> {
    let mut headers = Vec::with_capacity(1024);
    let mut chunk = [0_u8; 1024];
    while !headers.windows(4).any(|window| window == b"\r\n\r\n") {
        let remaining = CALLBACK_LIMIT.saturating_sub(headers.len());
        if remaining == 0 {
            return Err(OpenAiSiwcError::Other);
        }
        let read_limit = remaining.min(chunk.len());
        let count = stream
            .read(&mut chunk[..read_limit])
            .await
            .map_err(OpenAiSiwcError::with_source)?;
        if count == 0 || headers.len().saturating_add(count) > CALLBACK_LIMIT {
            return Err(OpenAiSiwcError::Other);
        }
        headers.extend_from_slice(&chunk[..count]);
    }
    let header_end = headers
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or(OpenAiSiwcError::Other)?;
    if header_end + 4 != headers.len() {
        return Err(OpenAiSiwcError::Other);
    }
    let request =
        std::str::from_utf8(&headers[..header_end]).map_err(OpenAiSiwcError::with_source)?;
    let mut lines = request.split("\r\n");
    let parts: Vec<_> = lines
        .next()
        .ok_or(OpenAiSiwcError::Other)?
        .split_ascii_whitespace()
        .collect();
    if parts.len() != 3 || parts[0] != "GET" || parts[2] != "HTTP/1.1" {
        return Err(OpenAiSiwcError::Other);
    }
    let redirect = Url::parse(redirect_uri).map_err(OpenAiSiwcError::with_source)?;
    let expected_host = format!(
        "{}:{}",
        redirect.host_str().ok_or(OpenAiSiwcError::Other)?,
        redirect.port().ok_or(OpenAiSiwcError::Other)?
    );
    let mut host = None;
    let mut content_length = None;
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(OpenAiSiwcError::Other)?;
        let value = value.trim();
        if name.eq_ignore_ascii_case("host") {
            if host.replace(value).is_some() || !value.eq_ignore_ascii_case(&expected_host) {
                return Err(OpenAiSiwcError::Other);
            }
        } else if name.eq_ignore_ascii_case("content-length") {
            if content_length.is_some() || value.parse::<u64>().ok() != Some(0) {
                return Err(OpenAiSiwcError::Other);
            }
            content_length = Some(());
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(OpenAiSiwcError::Other);
        }
    }
    if host.is_none() || parts[1].starts_with("//") {
        return Err(OpenAiSiwcError::Other);
    }
    let callback_url = redirect
        .join(parts[1])
        .map_err(OpenAiSiwcError::with_source)?;
    if callback_url.scheme() != redirect.scheme()
        || callback_url.host_str() != redirect.host_str()
        || callback_url.port() != redirect.port()
        || callback_url.path() != CALLBACK_PATH
    {
        return Err(OpenAiSiwcError::Other);
    }
    let pairs: Vec<_> = callback_url.query_pairs().collect();
    let one = |name: &str| -> Result<Option<String>, OpenAiSiwcError> {
        let values: Vec<_> = pairs
            .iter()
            .filter(|(key, _)| key == name)
            .map(|(_, value)| value.to_string())
            .collect();
        match values.as_slice() {
            [] => Ok(None),
            [value] => Ok(Some(value.clone())),
            _ => Err(OpenAiSiwcError::Other),
        }
    };
    Ok(Callback {
        state: one("state")?
            .filter(|value| !value.trim().is_empty())
            .ok_or(OpenAiSiwcError::Other)?,
        code: one("code")?.filter(|value| !value.trim().is_empty()),
        client_id: one("client_id")?.filter(|value| !value.trim().is_empty()),
        error: one("error")?,
    })
}

fn random_value() -> Result<String, OpenAiSiwcError> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(OpenAiSiwcError::with_source)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn random_host_id() -> Result<String, OpenAiSiwcError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(OpenAiSiwcError::with_source)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(format!(
        "urn:uuid:{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    ))
}

fn parse_scopes(scopes: &str) -> BTreeSet<String> {
    scopes.split_ascii_whitespace().map(str::to_owned).collect()
}

fn require_plan_scopes(scopes: &BTreeSet<String>) -> Result<(), OpenAiSiwcError> {
    if REQUIRED_SCOPES
        .iter()
        .all(|required| scopes.contains(*required))
    {
        Ok(())
    } else {
        Err(OpenAiSiwcError::Other)
    }
}

fn validate_token_value(value: &str) -> Result<(), OpenAiSiwcError> {
    if value.trim().is_empty() {
        Err(OpenAiSiwcError::Other)
    } else {
        Ok(())
    }
}

fn validate_stored_profile(profile: &StoredProfile) -> Result<(), OpenAiSiwcError> {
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
        return Err(OpenAiSiwcError::Other);
    }
    require_plan_scopes(&profile.scopes.iter().cloned().collect())
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
#[path = "openai_siwc_tests.rs"]
mod tests;
