//! OAuth for Streamable HTTP servers: a file credential store and the loopback browser sign-in.

use std::{io, path::Path, time::Duration};
#[cfg(unix)]
use std::{io::Write as _, os::unix::fs::DirBuilderExt as _, path::PathBuf};

#[cfg(unix)]
use async_trait::async_trait;
use hull_core::ContentHash;
use rmcp::transport::auth::{
    AuthError, AuthorizationManager, AuthorizationRequest, OAuthClientConfig, OAuthState,
};
#[cfg(unix)]
use rmcp::transport::auth::{CredentialStore, StoredCredentials};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpListener,
    time::timeout,
};

use crate::McpError;

#[cfg(windows)]
mod windows;

/// Hull's Client ID Metadata Document, used when the server supports it and no client ID was
/// supplied. Served from `website/oauth/client.json`.
const CLIENT_METADATA_URL: &str = "https://drewling.github.io/hull/oauth/client.json";
const CALLBACK_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_REQUEST_BYTES: usize = 8 * 1024;
const MAX_CALLBACK_ATTEMPTS: usize = 5;

fn endpoint_hash(endpoint: &str) -> String {
    ContentHash::sha256(endpoint.as_bytes()).as_str().to_owned()
}

fn credential_leaf_from_hash(hash: &str) -> String {
    let name: String = hash.chars().filter(char::is_ascii_alphanumeric).collect();
    format!("{name}.json")
}

/// An OAuth client registered with the server's authorization server by hand.
pub struct OAuthClient {
    pub id: String,
    /// Only for confidential clients.
    pub secret: Option<String>,
}

impl std::fmt::Debug for OAuthClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OAuthClient")
            .field("id", &self.id)
            .field("secret", &self.secret.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

/// Tokens for one endpoint, in a private file named by the endpoint's hash so every server
/// that points at the same URL shares one sign-in.
#[cfg(unix)]
pub(crate) struct FileCredentialStore(PathBuf);

#[cfg(unix)]
impl FileCredentialStore {
    pub(crate) fn new(directory: &Path, endpoint: &str) -> Self {
        Self(directory.join(credential_leaf_from_hash(&endpoint_hash(endpoint))))
    }

    /// Where a supplied client secret is kept: the token file never holds it, but refreshing a
    /// confidential client's token needs it again.
    fn secret_path(&self) -> PathBuf {
        self.0.with_extension("secret")
    }

    fn write_secret(&self, secret: &str) -> io::Result<()> {
        self.write_private(&self.secret_path(), secret.as_bytes())
    }

    fn read_secret(&self) -> io::Result<Option<String>> {
        match std::fs::read_to_string(self.secret_path()) {
            Ok(secret) => Ok(Some(secret)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn write(&self, credentials: &StoredCredentials) -> io::Result<()> {
        self.write_private(
            &self.0,
            &serde_json::to_vec(credentials).map_err(io::Error::other)?,
        )
    }

    fn write_private(&self, target: &Path, bytes: &[u8]) -> io::Result<()> {
        let directory = self
            .0
            .parent()
            .ok_or_else(|| io::Error::other("no directory"))?;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(bytes)?;
        file.as_file().sync_all()?;
        file.persist(target).map_err(|error| error.error)?;
        Ok(())
    }

    fn read(&self) -> io::Result<Option<StoredCredentials>> {
        match std::fs::read(&self.0) {
            Ok(bytes) => Ok(Some(
                serde_json::from_slice(&bytes).map_err(io::Error::other)?,
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

#[cfg(unix)]
fn store_error(error: &io::Error) -> AuthError {
    AuthError::CredentialStoreError(format!("MCP credential file failed: {:?}", error.kind()))
}

#[cfg(unix)]
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, AuthError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| AuthError::CredentialStoreError("MCP credential task failed".into()))?
        .map_err(|error| store_error(&error))
}

#[cfg(unix)]
#[async_trait]
impl CredentialStore for FileCredentialStore {
    async fn load(&self) -> Result<Option<StoredCredentials>, AuthError> {
        let store = Self(self.0.clone());
        blocking(move || store.read()).await
    }

    async fn save(&self, credentials: StoredCredentials) -> Result<(), AuthError> {
        let store = Self(self.0.clone());
        blocking(move || store.write(&credentials)).await
    }

    async fn clear(&self) -> Result<(), AuthError> {
        let paths = [self.0.clone(), self.secret_path()];
        blocking(move || {
            paths
                .into_iter()
                .try_for_each(|path| match std::fs::remove_file(path) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                    _ => Ok(()),
                })
        })
        .await
    }
}

/// A manager that sends the stored token, or `None` when this endpoint was never signed in.
pub(crate) async fn stored_manager(
    endpoint: &str,
    auth_directory: &Path,
) -> Result<Option<AuthorizationManager>, McpError> {
    let mut manager = manager(endpoint, auth_directory).await?;
    match manager.initialize_from_store().await {
        Ok(true) => {
            restore_client_secret(&mut manager, endpoint, auth_directory).await?;
            Ok(Some(manager))
        }
        Ok(false) => Ok(None),
        Err(AuthError::AuthorizationRequired | AuthError::TokenRefreshRejected(_)) => {
            Err(McpError::SignInNeeded)
        }
        Err(source) => Err(McpError::caused(
            McpError::Connection("MCP sign-in could not be restored".into()),
            source,
        )),
    }
}

/// `initialize_from_store` restores only the client ID, so a confidential client gets its secret back.
#[cfg(unix)]
async fn restore_client_secret(
    manager: &mut AuthorizationManager,
    endpoint: &str,
    auth_directory: &Path,
) -> Result<(), McpError> {
    let failed = |source| {
        McpError::caused(
            McpError::Connection("MCP sign-in could not be restored".into()),
            source,
        )
    };
    let store = FileCredentialStore::new(auth_directory, endpoint);
    let secret = blocking(move || store.read_secret())
        .await
        .map_err(failed)?;
    if let Some(secret) = secret {
        let (client_id, _) = manager.get_credentials().await.map_err(failed)?;
        let mut config = OAuthClientConfig::new(client_id, endpoint);
        config.client_secret = Some(secret);
        manager.configure_client(config).map_err(failed)?;
    }
    Ok(())
}

#[cfg(windows)]
async fn restore_client_secret(
    manager: &mut AuthorizationManager,
    endpoint: &str,
    auth_directory: &Path,
) -> Result<(), McpError> {
    let failed = |source| {
        McpError::caused(
            McpError::Connection("MCP sign-in could not be restored".into()),
            source,
        )
    };
    let (client_id, _) = manager.get_credentials().await.map_err(failed)?;
    if let Some(secret) = windows::client_secret(auth_directory, endpoint, &client_id)
        .await
        .map_err(failed)?
    {
        let mut config = OAuthClientConfig::new(client_id, endpoint);
        config.client_secret = Some(secret);
        manager.configure_client(config).map_err(failed)?;
    }
    Ok(())
}

async fn manager(endpoint: &str, auth_directory: &Path) -> Result<AuthorizationManager, McpError> {
    let mut manager = AuthorizationManager::new(endpoint)
        .await
        .map_err(|source| {
            McpError::caused(
                McpError::SignIn("MCP endpoint is not a valid URL".into()),
                source,
            )
        })?;
    #[cfg(unix)]
    manager.set_credential_store(FileCredentialStore::new(auth_directory, endpoint));
    #[cfg(windows)]
    manager.set_credential_store(windows::WindowsCredentialStore::new(
        auth_directory,
        endpoint,
    ));
    Ok(manager)
}

/// Sign in to `endpoint` in the browser and store the tokens under `auth_directory`.
/// `open_url` receives the HTTP(S) authorization URL and reports whether a browser launched.
/// The server is told who Hull is, in order: the supplied `client`, Hull's client ID metadata
/// document if the authorization server accepts those, then dynamic registration.
///
/// # Errors
/// Returns [`McpError::SignIn`] when discovery, the browser, the five minute wait or the token
/// exchange fails. Tokens and URLs are never part of the error.
pub async fn sign_in(
    endpoint: &str,
    auth_directory: &Path,
    client: Option<OAuthClient>,
    open_url: impl FnOnce(&str) -> io::Result<bool> + Send + 'static,
) -> Result<(), McpError> {
    let failed = |message: &str| McpError::SignIn(message.into());
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|source| McpError::caused(failed("MCP sign-in could not listen"), source))?;
    let port = listener
        .local_addr()
        .map_err(|source| McpError::caused(failed("MCP sign-in could not listen"), source))?
        .port();
    let origin = format!("http://127.0.0.1:{port}");
    let mut state = OAuthState::Unauthorized(manager(endpoint, auth_directory).await?);
    let mut request = AuthorizationRequest::new(format!("{origin}/callback"))
        .with_client_name("Hull")
        .with_client_metadata_url(CLIENT_METADATA_URL);
    let secret = client.as_ref().and_then(|client| client.secret.clone());
    if let Some(client) = client {
        request = request.with_preregistered_client(client.id);
        if let Some(secret) = &secret {
            request = request.with_client_secret(secret);
        }
    }
    let discovery =
        |source| McpError::caused(failed("MCP server does not support sign-in"), source);
    state
        .start_authorization(request)
        .await
        .map_err(discovery)?;
    let url = state.get_authorization_url().await.map_err(discovery)?;
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(failed("MCP server returned an unusable sign-in address"));
    }
    let launched = tokio::task::spawn_blocking(move || open_url(&url)).await;
    if !matches!(launched, Ok(Ok(true))) {
        return Err(failed("MCP sign-in could not open the browser"));
    }
    let target = timeout(CALLBACK_TIMEOUT, wait_for_callback(&listener))
        .await
        .map_err(|_| failed("MCP sign-in timed out"))?
        .ok_or_else(|| failed("MCP sign-in was not completed"))?;
    state
        .handle_callback_url(&format!("{origin}{target}"))
        .await
        .map_err(|source| McpError::caused(failed("MCP sign-in was rejected"), source))?;
    #[cfg(windows)]
    let (authenticated_client_id, _) = state
        .get_credentials()
        .await
        .map_err(|source| McpError::caused(failed("MCP sign-in was rejected"), source))?;
    #[cfg(unix)]
    {
        let store = FileCredentialStore::new(auth_directory, endpoint);
        blocking(move || match secret {
            Some(secret) => store.write_secret(&secret),
            None => std::fs::remove_file(store.secret_path()).or_else(|error| {
                (error.kind() == io::ErrorKind::NotFound)
                    .then_some(())
                    .ok_or(error)
            }),
        })
        .await
        .map_err(|source| {
            McpError::caused(
                failed("MCP sign-in could not save the client secret"),
                source,
            )
        })?;
    }
    #[cfg(windows)]
    windows::set_client_secret(auth_directory, endpoint, &authenticated_client_id, secret)
        .await
        .map_err(|source| {
            McpError::caused(
                failed("MCP sign-in could not save the client secret"),
                source,
            )
        })?;
    Ok(())
}

/// Returns the request target of the first loopback `GET /callback`, answering every request.
async fn wait_for_callback(listener: &TcpListener) -> Option<String> {
    for _ in 0..MAX_CALLBACK_ATTEMPTS {
        let (mut stream, address) = listener.accept().await.ok()?;
        if !address.ip().is_loopback() {
            continue;
        }
        let mut request = Vec::new();
        let mut chunk = [0_u8; 1024];
        while !request.windows(4).any(|window| window == b"\r\n\r\n")
            && request.len() < MAX_REQUEST_BYTES
        {
            match stream.read(&mut chunk).await {
                Ok(count) if count > 0 => request.extend_from_slice(&chunk[..count]),
                _ => break,
            }
        }
        let target = std::str::from_utf8(&request).ok().and_then(callback_target);
        let reply = hull_core::sign_in_page::sign_in_response(target.is_some());
        if let Err(error) = stream.write_all(reply.as_bytes()).await {
            tracing::warn!(kind = ?error.kind(), "could not answer the MCP sign-in callback");
        }
        if target.is_some() {
            return target;
        }
    }
    None
}

fn callback_target(request: &str) -> Option<String> {
    let mut parts = request.lines().next()?.split_ascii_whitespace();
    let (method, target) = (parts.next()?, parts.next()?);
    let query = target.strip_prefix("/callback?")?;
    (method == "GET" && !query.is_empty()).then(|| target.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn credentials_round_trip_through_a_private_file_and_clear() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("auth");
        let store = FileCredentialStore::new(&directory, "https://example.test/mcp");
        assert!(store.load().await.unwrap().is_none());

        let credentials = StoredCredentials::new("client".into(), None, vec!["read".into()], None);
        store.save(credentials).await.unwrap();

        let loaded = store.load().await.unwrap().unwrap();
        assert_eq!(loaded.client_id, "client");
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(mode(&directory), 0o700);
        assert_eq!(mode(&store.0), 0o600);
        store.clear().await.unwrap();
        assert!(store.load().await.unwrap().is_none());
    }

    #[test]
    fn only_a_get_callback_with_a_query_is_a_sign_in_redirect() {
        let get = |target: &str| format!("GET {target} HTTP/1.1\r\nhost: x\r\n\r\n");
        assert_eq!(
            callback_target(&get("/callback?code=a&state=b")).as_deref(),
            Some("/callback?code=a&state=b")
        );
        assert!(callback_target(&get("/favicon.ico")).is_none());
        assert!(callback_target(&get("/callback")).is_none());
        assert!(callback_target("POST /callback?code=a HTTP/1.1\r\n\r\n").is_none());
    }
}
