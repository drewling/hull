//! OAuth for Streamable HTTP servers: a file credential store and the loopback browser sign-in.

use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};

#[cfg(unix)]
use std::{io::Write as _, os::unix::fs::DirBuilderExt as _};

use async_trait::async_trait;
use hull_core::ContentHash;
use rmcp::transport::auth::{
    AuthError, AuthorizationManager, AuthorizationRequest, CredentialStore, OAuthState,
    StoredCredentials,
};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpListener,
    time::timeout,
};

use crate::McpError;

const CALLBACK_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_REQUEST_BYTES: usize = 8 * 1024;
const MAX_CALLBACK_ATTEMPTS: usize = 5;

/// Tokens for one endpoint, in a private file named by the endpoint's hash so every server
/// that points at the same URL shares one sign-in.
pub(crate) struct FileCredentialStore(PathBuf);

impl FileCredentialStore {
    pub(crate) fn new(directory: &Path, endpoint: &str) -> Self {
        let hash = ContentHash::sha256(endpoint.as_bytes());
        let name: String = hash
            .as_str()
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect();
        Self(directory.join(format!("{name}.json")))
    }

    #[cfg(unix)]
    fn write(&self, credentials: &StoredCredentials) -> io::Result<()> {
        let directory = self
            .0
            .parent()
            .ok_or_else(|| io::Error::other("no directory"))?;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(&serde_json::to_vec(credentials).map_err(io::Error::other)?)?;
        file.as_file().sync_all()?;
        file.persist(&self.0).map_err(|error| error.error)?;
        Ok(())
    }

    #[cfg(unix)]
    fn read(&self) -> io::Result<Option<StoredCredentials>> {
        match std::fs::read(&self.0) {
            Ok(bytes) => Ok(Some(
                serde_json::from_slice(&bytes).map_err(io::Error::other)?,
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
    #[cfg(not(unix))]
    fn write(&self, _credentials: &StoredCredentials) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "MCP OAuth token storage is unsupported on this platform",
        ))
    }

    #[cfg(not(unix))]
    fn read(&self) -> io::Result<Option<StoredCredentials>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "MCP OAuth token storage is unsupported on this platform",
        ))
    }
}

fn store_error(error: &io::Error) -> AuthError {
    AuthError::CredentialStoreError(format!("MCP credential file failed: {:?}", error.kind()))
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, AuthError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| AuthError::CredentialStoreError("MCP credential task failed".into()))?
        .map_err(|error| store_error(&error))
}

#[async_trait]
impl CredentialStore for FileCredentialStore {
    async fn load(&self) -> Result<Option<StoredCredentials>, AuthError> {
        if !cfg!(unix) {
            return Err(AuthError::CredentialStoreError(
                "MCP OAuth token storage is unsupported on this platform".into(),
            ));
        }
        let store = Self(self.0.clone());
        blocking(move || store.read()).await
    }

    async fn save(&self, credentials: StoredCredentials) -> Result<(), AuthError> {
        if !cfg!(unix) {
            return Err(AuthError::CredentialStoreError(
                "MCP OAuth token storage is unsupported on this platform".into(),
            ));
        }
        let store = Self(self.0.clone());
        blocking(move || store.write(&credentials)).await
    }

    async fn clear(&self) -> Result<(), AuthError> {
        if !cfg!(unix) {
            return Err(AuthError::CredentialStoreError(
                "MCP OAuth token storage is unsupported on this platform".into(),
            ));
        }
        let path = self.0.clone();
        blocking(move || match std::fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        })
        .await
    }
}

/// A manager that sends the stored token, or `None` when this endpoint was never signed in.
pub(crate) async fn stored_manager(
    endpoint: &str,
    auth_directory: &Path,
) -> Result<Option<AuthorizationManager>, McpError> {
    if !cfg!(unix) {
        return Err(McpError::UnsupportedPlatform);
    }
    let mut manager = manager(endpoint, auth_directory).await?;
    match manager.initialize_from_store().await {
        Ok(true) => Ok(Some(manager)),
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

async fn manager(endpoint: &str, auth_directory: &Path) -> Result<AuthorizationManager, McpError> {
    if !cfg!(unix) {
        return Err(McpError::UnsupportedPlatform);
    }
    let mut manager = AuthorizationManager::new(endpoint)
        .await
        .map_err(|source| {
            McpError::caused(
                McpError::SignIn("MCP endpoint is not a valid URL".into()),
                source,
            )
        })?;
    manager.set_credential_store(FileCredentialStore::new(auth_directory, endpoint));
    Ok(manager)
}

/// Sign in to `endpoint` in the browser and store the tokens under `auth_directory`.
/// `open_url` receives the HTTP(S) authorization URL and reports whether a browser launched.
///
/// # Errors
/// Returns [`McpError::SignIn`] when discovery, the browser, the five minute wait or the token
/// exchange fails. Tokens and URLs are never part of the error.
pub async fn sign_in(
    endpoint: &str,
    auth_directory: &Path,
    open_url: impl FnOnce(&str) -> io::Result<bool> + Send + 'static,
) -> Result<(), McpError> {
    if !cfg!(unix) {
        return Err(McpError::UnsupportedPlatform);
    }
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
    let request = AuthorizationRequest::new(format!("{origin}/callback")).with_client_name("Hull");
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
        .map_err(|source| McpError::caused(failed("MCP sign-in was rejected"), source))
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

#[cfg(all(test, not(unix)))]
mod unsupported_platform_tests {
    use super::*;
    use crate::{HttpHeaders, McpSession, SessionKey, StdioServer};
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn unsupported_oauth_never_reads_or_changes_token_files() {
        let root = tempfile::tempdir().unwrap();
        let store = FileCredentialStore::new(root.path(), "synthetic endpoint");
        std::fs::write(&store.0, b"synthetic invalid token file").unwrap();
        assert!(matches!(
            store.read(),
            Err(error) if error.kind() == io::ErrorKind::Unsupported
        ));
        assert!(matches!(
            store.load().await,
            Err(AuthError::CredentialStoreError(_))
        ));
        let credentials = StoredCredentials::new("synthetic-client".into(), None, Vec::new(), None);
        assert!(matches!(
            store.save(credentials).await,
            Err(AuthError::CredentialStoreError(_))
        ));
        assert!(matches!(
            store.clear().await,
            Err(AuthError::CredentialStoreError(_))
        ));
        assert!(matches!(
            stored_manager("not a URL", root.path()).await,
            Err(McpError::UnsupportedPlatform)
        ));
        assert!(matches!(
            manager("not a URL", root.path()).await,
            Err(McpError::UnsupportedPlatform)
        ));
        assert!(matches!(
            sign_in("not a URL", root.path(), |_| {
                panic!("the unsupported prototype must not open a browser")
            })
            .await,
            Err(McpError::UnsupportedPlatform)
        ));
        assert_eq!(
            std::fs::read(&store.0).unwrap(),
            b"synthetic invalid token file"
        );
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn unsupported_mcp_connections_decline_before_starting_a_transport() {
        let root = tempfile::tempdir().unwrap();
        let key = || SessionKey::host("synthetic", ContentHash::sha256(b"config"));
        assert!(matches!(
            McpSession::connect_stdio(
                key(),
                StdioServer {
                    program: PathBuf::from("HULL_WINDOWS_MCP_MUST_NOT_RUN"),
                    arguments: Vec::new(),
                    working_directory: root.path().to_owned(),
                    environment: Vec::new(),
                },
                Vec::new(),
                CancellationToken::new(),
            )
            .await,
            Err(McpError::UnsupportedPlatform)
        ));
        assert!(matches!(
            McpSession::connect_http(
                key(),
                "not a URL",
                HttpHeaders::default(),
                Some(root.path()),
                CancellationToken::new(),
            )
            .await,
            Err(McpError::UnsupportedPlatform)
        ));
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }
}
