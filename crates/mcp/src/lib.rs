//! Runtime-brokered MCP client sessions.
//!
//! A session is scoped to a project, a server name and the revision of the config that declared
//! it. Tool calls are passed through the required broker callback immediately before the one
//! transport dispatch. A transport error or cancellation after that point is uncertain and is
//! never retried here. Calls share one connection and run concurrently.

mod oauth;
mod sse;

pub use oauth::sign_in;
pub use rmcp::model::{Icon, IconTheme};

use std::{
    collections::{HashMap, HashSet},
    error::Error as StdError,
    ffi::OsString,
    fmt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::Duration,
};

use http::{HeaderName, HeaderValue};
use hull_core::{
    ContentBlock, ContentHash, McpCall, ProjectId, Timestamp, ToolOutcome, ToolResult, ToolSchema,
};
use rmcp::{
    ClientHandler, ClientLifecycleMode, ClientServiceExt, Peer, RoleClient,
    model::{CallToolRequestParams, ProtocolVersion},
    service::{ClientInitializeError, NotificationContext, RunningService, ServiceError},
    transport::{
        StreamableHttpClientTransport, TokioChildProcess, TransportAdapterIdentity,
        auth::AuthClient,
        streamable_http_client::{HttpStatusError, StreamableHttpError},
    },
};
use thiserror::Error;
use tokio::{
    process::Command,
    sync::{Mutex, RwLock},
};
use tokio_util::sync::CancellationToken;

/// Sets a flag when the server says its tool list changed, so the next call refreshes the catalog.
#[derive(Clone, Default)]
struct ToolListChanged(Arc<AtomicBool>);

impl ClientHandler for ToolListChanged {
    fn on_tool_list_changed(
        &self,
        _context: NotificationContext<RoleClient>,
    ) -> impl std::future::Future<Output = ()> + Send + '_ {
        self.0.store(true, Ordering::SeqCst);
        std::future::ready(())
    }
}

type Service = RunningService<RoleClient, ToolListChanged>;

/// Identifies a host or project server at one revision of the config that declared it.
/// A session is never shared across different keys.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SessionKey {
    project: Option<ProjectId>,
    server: String,
    config_revision: ContentHash,
}

impl SessionKey {
    #[must_use]
    pub fn new(
        project: ProjectId,
        server: impl Into<String>,
        config_revision: ContentHash,
    ) -> Self {
        Self {
            project: Some(project),
            server: server.into(),
            config_revision,
        }
    }

    #[must_use]
    pub fn host(server: impl Into<String>, config_revision: ContentHash) -> Self {
        Self {
            project: None,
            server: server.into(),
            config_revision,
        }
    }

    #[must_use]
    pub const fn project(&self) -> Option<ProjectId> {
        self.project
    }

    #[must_use]
    pub fn server(&self) -> &str {
        &self.server
    }
}

/// Request headers for a Streamable HTTP server. Values are marked sensitive, so Debug hides them.
#[derive(Debug, Default)]
pub struct HttpHeaders(HashMap<HeaderName, HeaderValue>);

impl HttpHeaders {
    /// Validate and collect headers.
    ///
    /// # Errors
    /// Returns [`McpError::Connection`] when a name or value is not valid HTTP.
    pub fn new(headers: impl IntoIterator<Item = (String, String)>) -> Result<Self, McpError> {
        let invalid = || McpError::Connection("MCP HTTP header is invalid".into());
        let mut parsed = HashMap::new();
        for (name, value) in headers {
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| invalid())?;
            let mut value = HeaderValue::from_str(&value).map_err(|_| invalid())?;
            value.set_sensitive(true);
            parsed.insert(name, value);
        }
        Ok(Self(parsed))
    }
}

/// A child MCP server process configuration. Its environment values are not
/// included in diagnostics and should contain only explicitly scoped values.
#[derive(Clone)]
pub struct StdioServer {
    pub program: PathBuf,
    pub arguments: Vec<OsString>,
    pub working_directory: PathBuf,
    pub environment: Vec<(OsString, OsString)>,
}

impl StdioServer {
    /// Build the command in the same environment for a proxy and its private worker.
    pub fn command(&self, inherited: &[(OsString, OsString)]) -> Command {
        let mut command = Command::new(&self.program);
        command
            .env_clear()
            .current_dir(&self.working_directory)
            .envs(
                inherited
                    .iter()
                    .chain(&self.environment)
                    .map(|(k, v)| (k, v)),
            );
        command
    }
}

/// The tools returned by one discovery and the exact revision used to guard dispatch.
pub struct McpToolCatalog {
    pub revision: ContentHash,
    pub tools: Vec<ToolSchema>,
}

/// An MCP server connection managed by RMCP.
pub struct McpSession {
    key: SessionKey,
    peer: Peer<RoleClient>,
    run_server: Option<StdioServer>,
    /// Held only to close the connection; calls go through `peer`.
    // why: RMCP loses its cleanup handle on timeout or cancellation, so a later close must not report success.
    service: Mutex<(Service, Option<bool>)>,
    catalog_dirty: Arc<AtomicBool>,
    catalog: RwLock<Catalog>,
    cancellation: CancellationToken,
    retiring: std::sync::Mutex<bool>,
    admitted: tokio_util::task::TaskTracker,
    instructions: Option<String>,
    icons: Vec<Icon>,
    /// Set when the server ended this session or the connection dropped; nothing can use it again.
    lost: AtomicBool,
    last_call_outcome: AtomicU8,
}

/// The latest call outcome observed for a session. Discovery does not affect this value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum McpCallOutcome {
    Unknown,
    Succeeded,
    Failed,
    NeedsSignIn,
}

#[derive(Default)]
struct Catalog {
    revision: Option<ContentHash>,
    tools: HashMap<String, ContentHash>,
    read_only: HashSet<String>,
}

/// MCP failures. A call that fails after dispatch may have been acted on by the server; never retry it.
#[derive(Debug, Error)]
pub enum McpError {
    #[error("MCP connection failed: {0}")]
    Connection(String),
    /// The server answered 401: it needs [`sign_in`] first.
    #[error("MCP server needs sign-in")]
    SignInNeeded,
    #[error("MCP sign-in failed: {0}")]
    SignIn(String),
    #[error("MCP discovery failed: {0}")]
    Discovery(String),
    #[error("MCP call failed after dispatch: {0}")]
    CallFailed(String),
    #[error("tool catalog changed; rediscover tools before dispatch")]
    StaleCatalog,
    #[error("MCP call project does not match the session project")]
    ScopeMismatch,
    #[error("tool arguments must be a JSON object")]
    InvalidArguments,
    #[error("tool {0:?} is not present in the current catalog")]
    UnknownTool(String),
    #[error("MCP server exposed duplicate tool name {0:?}")]
    DuplicateTool(String),
    #[error("MCP call deadline elapsed before dispatch")]
    DeadlineBeforeDispatch,
    #[error("MCP call cancelled before dispatch")]
    CancelledBeforeDispatch,
    #[error("MCP session is closed")]
    Closed,
    #[error("{context}")]
    Caused {
        context: Box<Self>,
        #[source]
        source: McpErrorSource,
    },
}

/// Retains an underlying MCP failure without exposing it through ordinary formatting.
#[doc(hidden)]
pub struct McpErrorSource(Box<dyn StdError + Send + Sync + 'static>);

impl McpErrorSource {
    fn new(source: impl StdError + Send + Sync + 'static) -> Self {
        Self(Box::new(source))
    }
}

impl fmt::Debug for McpErrorSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("McpErrorSource([REDACTED])")
    }
}

impl fmt::Display for McpErrorSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("MCP error source ([REDACTED])")
    }
}

impl StdError for McpErrorSource {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(self.0.as_ref())
    }
}

/// The kind of transport or protocol failure behind a failed call. The server's own message is
/// never carried, so it cannot leak a URL, a credential or account data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FailureCause {
    /// The server answered with a JSON-RPC error; the number is its code.
    ServerError(i32),
    /// The server refused the credentials. It rejected the request without running it.
    AuthRejected,
    /// The server no longer knows this session (HTTP 404). It rejected the request without running it.
    SessionExpired,
    /// The server answered an HTTP error; the number is the status.
    HttpStatus(u16),
    TimedOut,
    /// The connection could not be opened.
    Unreachable,
    /// The connection closed.
    ConnectionLost,
}

impl McpError {
    /// True when the server rejected the connection with 401 and [`sign_in`] can fix it.
    #[must_use]
    pub fn needs_sign_in(&self) -> bool {
        match self {
            Self::SignInNeeded => true,
            Self::Caused { context, .. } => context.needs_sign_in(),
            _ => false,
        }
    }

    /// True when the stdio server's program does not exist.
    #[must_use]
    pub fn missing_executable(&self) -> bool {
        match self {
            Self::Caused { context, source } => {
                context.missing_executable()
                    || source
                        .0
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound)
            }
            _ => false,
        }
    }

    /// Why a call failed, read from the failure's own types rather than its text. `None` when the
    /// failure is not one of the known kinds.
    #[must_use]
    pub fn cause(&self) -> Option<FailureCause> {
        let Self::Caused { source, .. } = self else {
            return None;
        };
        let error: &(dyn StdError + 'static) = source.0.as_ref();
        if let Some(initialization) = error.downcast_ref::<ClientInitializeError>()
            && let Some(cause) = initialization_failure_cause(initialization)
        {
            return Some(cause);
        }
        if let Some(service) = error.downcast_ref::<ServiceError>() {
            match service {
                ServiceError::McpError(data) => {
                    return Some(FailureCause::ServerError(data.code.0));
                }
                ServiceError::Timeout { .. } => return Some(FailureCause::TimedOut),
                ServiceError::TransportClosed => return Some(FailureCause::ConnectionLost),
                _ if service.is_authorization_required() || service.auth_challenge().is_some() => {
                    return Some(FailureCause::AuthRejected);
                }
                _ => {}
            }
        }
        let mut current = Some(error);
        while let Some(error) = current {
            if matches!(
                error.downcast_ref::<StreamableHttpError<reqwest::Error>>(),
                Some(StreamableHttpError::SessionExpired)
            ) {
                return Some(FailureCause::SessionExpired);
            }
            if let Some(status) = error.downcast_ref::<HttpStatusError>() {
                return Some(FailureCause::HttpStatus(status.status));
            }
            if let Some(error) = error.downcast_ref::<reqwest::Error>() {
                if let Some(status) = error.status() {
                    return Some(FailureCause::HttpStatus(status.as_u16()));
                } else if error.is_timeout() {
                    return Some(FailureCause::TimedOut);
                } else if error.is_connect() {
                    return Some(FailureCause::Unreachable);
                }
            }
            current = error.source();
        }
        None
    }

    fn caused(context: Self, source: impl StdError + Send + Sync + 'static) -> Self {
        Self::Caused {
            context: Box::new(context),
            source: McpErrorSource::new(source),
        }
    }
}

fn initialization_failure_cause(error: &ClientInitializeError) -> Option<FailureCause> {
    let transport = match error {
        ClientInitializeError::TransportError { error, .. } => error,
        ClientInitializeError::LegacyFallbackFailed { fallback, .. } => {
            return initialization_failure_cause(fallback);
        }
        _ => return None,
    };
    let error = transport
        .error
        .downcast_ref::<StreamableHttpError<reqwest::Error>>()?;
    match error {
        StreamableHttpError::HttpStatus(status) => Some(FailureCause::HttpStatus(status.status)),
        StreamableHttpError::Client(error) => error
            .status()
            .map(|status| FailureCause::HttpStatus(status.as_u16())),
        // RMCP currently preserves client-error statuses for its automatic discover/initialize
        // fallback only in this transport diagnostic. It has no typed 405 variant, unlike 429
        // and 5xx, so recognize RMCP's own fixed status prefix without using the server body.
        StreamableHttpError::UnexpectedServerResponse(response) => response
            .strip_prefix("HTTP ")
            .and_then(|response| response.split_once(' ').map(|(status, _)| status))
            .and_then(|status| status.parse().ok())
            .filter(|status: &u16| (100..=599).contains(status))
            .map(FailureCause::HttpStatus),
        _ => None,
    }
}

impl McpSession {
    /// Terminate a private worker even when the dispatched request is dropped.
    pub fn stopped(&self) -> impl Future<Output = ()> + Send + 'static {
        self.cancellation.clone().cancelled_owned()
    }

    /// A catalog-only connection dispatches through an isolated server for each run.
    #[must_use]
    pub fn run_server(&self) -> Option<&StdioServer> {
        self.run_server.as_ref()
    }

    /// Launch and initialize a real MCP child process over stdio. The child
    /// starts from `inherited_environment` with the server's own environment on top.
    ///
    /// # Errors
    /// Returns an error if the child process cannot be started or initialized.
    pub async fn connect_stdio(
        key: SessionKey,
        server: StdioServer,
        inherited_environment: &[(OsString, OsString)],
        run_server: Option<StdioServer>,
        cancellation: CancellationToken,
    ) -> Result<Self, McpError> {
        let mut command = server.command(inherited_environment);
        command.args(server.arguments);
        let transport = TokioChildProcess::new(command).map_err(|source| {
            McpError::caused(
                McpError::Connection("MCP stdio server failed to start".into()),
                source,
            )
        })?;
        let mut session = Self::from_transport(key, transport, cancellation).await?;
        session.run_server = run_server;
        Ok(session)
    }

    /// Connect to a Streamable HTTP MCP endpoint. `headers` are kept out
    /// of the session key and diagnostics. RMCP's expired-session POST replay
    /// is disabled because tool execution can have external side effects.
    /// Tokens saved by [`sign_in`] under `auth_directory` are sent and refreshed.
    ///
    /// # Errors
    /// Returns [`McpError::SignInNeeded`] when the server answers 401, and another error if
    /// the HTTP transport cannot be initialized.
    pub async fn connect_http(
        key: SessionKey,
        endpoint: impl Into<Arc<str>>,
        headers: HttpHeaders,
        auth_directory: Option<&Path>,
        cancellation: CancellationToken,
    ) -> Result<Self, McpError> {
        let endpoint = endpoint.into();
        let mut config =
            rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig::with_uri(
                Arc::clone(&endpoint),
            );
        config.reinit_on_expired_session = false;
        config.allow_stateless = false;
        config.custom_headers = headers.0;
        let stored = match auth_directory {
            Some(directory) => oauth::stored_manager(&endpoint, directory).await?,
            None => None,
        };
        // Both HTTP transports send the configured headers. Keep redirects on the original origin.
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() < 10
                    && attempt
                        .previous()
                        .first()
                        .is_some_and(|first| first.origin() == attempt.url().origin())
                {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .referer(false)
            .build()
            .map_err(|source| {
                McpError::caused(
                    McpError::Connection("HTTP client setup failed".into()),
                    source,
                )
            })?;
        let legacy_headers = config.custom_headers.clone();
        let streamable = match stored {
            Some(manager) => {
                let client = AuthClient::new(client.clone(), manager);
                let transport = StreamableHttpClientTransport::with_client(client, config);
                Self::from_transport(key.clone(), transport, cancellation.clone()).await
            }
            None => {
                let transport = StreamableHttpClientTransport::with_client(client.clone(), config);
                Self::from_transport(key.clone(), transport, cancellation.clone()).await
            }
        };
        let error = match streamable {
            Ok(session) => return Ok(session),
            Err(error) if error.needs_sign_in() || matches!(error, McpError::Closed) => {
                return Err(error);
            }
            // 401 and 403 are sign-in problems, not a legacy transport.
            Err(error)
                if matches!(error.cause(), Some(FailureCause::HttpStatus(status))
                    if (400..500).contains(&status) && status != 401 && status != 403) =>
            {
                error
            }
            Err(error) => return Err(error),
        };
        // Servers from before Streamable HTTP reject the POST handshake with a 4xx (often 404 or
        // 405) and answer a GET with an event stream instead, so that is the only case where the
        // original failure is replaced.
        let manager = match auth_directory {
            Some(directory) => oauth::stored_manager(&endpoint, directory).await?,
            None => None,
        };
        let auth = sse::SseAuth {
            headers: sse::headers(legacy_headers),
            manager,
        };
        let legacy = tokio::select! {
            () = cancellation.cancelled() => return Err(McpError::Closed),
            result = sse::connect(client, &endpoint, auth) => result,
        };
        match legacy {
            Ok(Some(transport)) => Self::from_transport(key, transport, cancellation).await,
            Ok(None) => Err(error),
            Err(source) if source.kind() == std::io::ErrorKind::PermissionDenied => {
                Err(McpError::SignInNeeded)
            }
            Err(source) => Err(McpError::caused(
                McpError::Connection("MCP event stream failed".into()),
                source,
            )),
        }
    }

    async fn from_transport<T, E>(
        key: SessionKey,
        transport: T,
        cancellation: CancellationToken,
    ) -> Result<Self, McpError>
    where
        T: rmcp::transport::IntoTransport<RoleClient, E, TransportAdapterIdentity> + Send + 'static,
        E: std::error::Error + Send + Sync + 'static,
    {
        let cancellation = cancellation.child_token();
        let lifecycle = ClientLifecycleMode::Auto {
            preferred_versions: vec![ProtocolVersion::LATEST],
            legacy_version: Some(ProtocolVersion::LATEST_WITH_INITIALIZE),
        };
        let handler = ToolListChanged::default();
        let catalog_dirty = Arc::clone(&handler.0);
        let service = tokio::select! {
            () = cancellation.cancelled() => Err(McpError::Closed),
            result = handler.serve_with_lifecycle(transport, lifecycle) => {
                result.map_err(|source| {
                    let context = if source.is_authorization_required() {
                        McpError::SignInNeeded
                    } else {
                        McpError::Connection("MCP initialization failed".into())
                    };
                    McpError::caused(context, source)
                })
            }
        }?;
        let info = service.peer_info().ok_or_else(|| {
            McpError::Connection("MCP server did not negotiate a protocol version".into())
        })?;
        let instructions = info.instructions.clone();
        let icons = info
            .server_info
            .as_ref()
            .and_then(|server| server.icons.clone())
            .unwrap_or_default();
        Ok(Self {
            key,
            peer: service.peer().clone(),
            run_server: None,
            service: Mutex::new((service, None)),
            catalog_dirty,
            catalog: RwLock::new(Catalog::default()),
            cancellation,
            retiring: std::sync::Mutex::new(false),
            admitted: tokio_util::task::TaskTracker::new(),
            instructions,
            icons,
            lost: AtomicBool::new(false),
            last_call_outcome: AtomicU8::new(McpCallOutcome::Unknown as u8),
        })
    }

    /// The server's own guidance for using its tools, if it sent any.
    #[must_use]
    pub fn instructions(&self) -> Option<&str> {
        self.instructions.as_deref()
    }

    /// The icons the server declared for itself. Untrusted addresses.
    #[must_use]
    pub fn icons(&self) -> &[Icon] {
        &self.icons
    }

    #[must_use]
    pub fn key(&self) -> &SessionKey {
        &self.key
    }

    /// True once the server ended the session, the connection closed or the session was stopped,
    /// so a new one is needed.
    #[must_use]
    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
            || self.cancellation.is_cancelled()
            || self.peer.is_transport_closed()
    }

    /// The latest dispatch outcome. Listing tools does not change it.
    #[must_use]
    pub fn last_call_outcome(&self) -> McpCallOutcome {
        match self.last_call_outcome.load(Ordering::Relaxed) {
            value if value == McpCallOutcome::Succeeded as u8 => McpCallOutcome::Succeeded,
            value if value == McpCallOutcome::Failed as u8 => McpCallOutcome::Failed,
            value if value == McpCallOutcome::NeedsSignIn as u8 => McpCallOutcome::NeedsSignIn,
            _ => McpCallOutcome::Unknown,
        }
    }

    /// True when the server marked `tool` as changing nothing. An unmarked tool is not.
    pub async fn is_read_only(&self, tool: &str) -> bool {
        self.catalog.read().await.read_only.contains(tool)
    }

    /// List every tool, including all server-provided pages, and refresh the
    /// catalog revision used to guard later dispatch.
    ///
    /// # Errors
    /// Returns an error if discovery fails or the server exposes duplicate tools.
    pub async fn discover_tools(&self) -> Result<McpToolCatalog, McpError> {
        self.catalog_dirty.store(false, Ordering::SeqCst);
        let tools = tokio::select! {
            () = self.cancellation.cancelled() => return Err(McpError::Closed),
            result = self.peer.list_all_tools() => result.map_err(|source| {
                McpError::caused(McpError::Discovery("MCP tool discovery failed".into()), source)
            })?,
        };
        let read_only = tools
            .iter()
            .filter(|tool| {
                tool.annotations
                    .as_ref()
                    .is_some_and(|hints| hints.read_only_hint == Some(true))
            })
            .map(|tool| tool.name.to_string())
            .collect();
        let mut schemas = tools
            .into_iter()
            .map(|tool| {
                let mut schema = serde_json::to_value(tool.input_schema).map_err(|source| {
                    McpError::caused(
                        McpError::Discovery("MCP tool schema serialization failed".into()),
                        source,
                    )
                })?;
                // Hull tool descriptions travel inside the schema, as for built-in tools.
                if let (Some(object), Some(description)) =
                    (schema.as_object_mut(), tool.description.as_deref())
                {
                    object
                        .entry("description")
                        .or_insert_with(|| description.into());
                }
                let bytes = serde_json::to_vec(&schema).map_err(|source| {
                    McpError::caused(
                        McpError::Discovery("MCP tool schema serialization failed".into()),
                        source,
                    )
                })?;
                Ok(ToolSchema {
                    name: tool.name.into_owned(),
                    version: 1,
                    schema_hash: ContentHash::sha256(&bytes),
                    schema,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        schemas.sort_by(|left, right| left.name.cmp(&right.name));
        if let Some(duplicate) = schemas.windows(2).find(|pair| pair[0].name == pair[1].name) {
            return Err(McpError::DuplicateTool(duplicate[0].name.clone()));
        }
        let serialized = serde_json::to_vec(&schemas).map_err(|source| {
            McpError::caused(
                McpError::Discovery("MCP tool catalog serialization failed".into()),
                source,
            )
        })?;
        let revision = ContentHash::sha256(&serialized);
        let tool_hashes = schemas
            .iter()
            .map(|tool| (tool.name.clone(), tool.schema_hash.clone()))
            .collect();
        *self.catalog.write().await = Catalog {
            revision: Some(revision.clone()),
            tools: tool_hashes,
            read_only,
        };
        Ok(McpToolCatalog {
            revision,
            tools: schemas,
        })
    }

    /// Invokes a validated tool, creating `on_dispatch`
    /// immediately before transport dispatch and retaining it through the transport await.
    ///
    /// This hook is for local lifecycle observation only. It receives no call or argument data.
    ///
    /// Images come back beside the result as `(media type, bytes)` for the caller to store.
    ///
    /// # Errors
    /// Returns an error when validation fails before dispatch, or [`McpError::CallFailed`] when the
    /// transport outcome is unknown after dispatch.
    pub async fn invoke_with_dispatch_hook<F, G>(
        &self,
        call: &McpCall,
        cancellation: &CancellationToken,
        on_dispatch: F,
    ) -> Result<(ToolResult, Vec<(String, Vec<u8>)>), McpError>
    where
        F: FnOnce() -> G + Send,
        G: Send,
    {
        self.invoke_on(self, call, cancellation, on_dispatch).await
    }

    /// Keep admission, retirement and status with the approved catalog, even for an isolated worker.
    ///
    /// # Errors
    /// Rejects a different server or catalog before dispatch. Otherwise see `invoke_with_dispatch_hook`.
    pub async fn invoke_on<F, G>(
        &self,
        target: &Self,
        call: &McpCall,
        cancellation: &CancellationToken,
        on_dispatch: F,
    ) -> Result<(ToolResult, Vec<(String, Vec<u8>)>), McpError>
    where
        F: FnOnce() -> G + Send,
        G: Send,
    {
        if self.key != target.key
            || target.run_server.is_some()
            || (self.run_server.is_none() && !std::ptr::eq(self, target))
        {
            return Err(McpError::StaleCatalog);
        }
        let _admission = {
            let retiring = self.retiring.lock().map_err(|_| McpError::Closed)?;
            if *retiring {
                return Err(McpError::Closed);
            }
            self.admitted.token()
        };
        let timeout =
            std::time::Duration::try_from(call.deadline.as_utc() - Timestamp::now().as_utc())
                .map_err(|source| McpError::caused(McpError::DeadlineBeforeDispatch, source))?;
        let deadline = tokio::time::Instant::now() + timeout;
        if let Some(project) = self.key.project
            && call.context.project() != Some(project)
        {
            return Err(McpError::ScopeMismatch);
        }
        if target.catalog_dirty.load(Ordering::SeqCst) {
            // The reread counts against the call: a server that never answers cannot hold it.
            let reread = tokio::select! {
                () = cancellation.cancelled() => Err(McpError::CancelledBeforeDispatch),
                () = tokio::time::sleep_until(deadline) => Err(McpError::DeadlineBeforeDispatch),
                listed = target.discover_tools() => listed.map(drop),
            };
            if let Err(error) = reread {
                target.catalog_dirty.store(true, Ordering::SeqCst);
                return Err(error);
            }
        }
        {
            let catalog = target.catalog.read().await;
            if catalog.revision.as_ref() != Some(&call.catalog_revision) {
                return Err(McpError::StaleCatalog);
            }
            let schema_hash = catalog
                .tools
                .get(call.call.name())
                .ok_or_else(|| McpError::UnknownTool(call.call.name().to_owned()))?;
            if schema_hash != &call.schema_hash {
                return Err(McpError::StaleCatalog);
            }
        }
        let arguments = call
            .call
            .arguments()
            .as_object()
            .cloned()
            .ok_or(McpError::InvalidArguments)?;
        if let Some(error) = self
            .interrupted(cancellation, deadline)
            .or_else(|| target.interrupted(cancellation, deadline))
        {
            return Err(error);
        }
        // Losing a response cannot leave a private worker executing the rest of a desktop batch.
        let worker = self
            .run_server
            .as_ref()
            .map(|_| target.cancellation.clone().drop_guard());
        let _dispatch_guard = on_dispatch();
        let request =
            CallToolRequestParams::new(call.call.name().to_owned()).with_arguments(arguments);
        let dispatched = tokio::time::Instant::now();
        let response = tokio::select! {
            biased;
            () = cancellation.cancelled() => Err(McpError::CallFailed("cancelled after dispatch".into())),
            () = self.cancellation.cancelled() => Err(McpError::CallFailed("session closed after dispatch".into())),
            () = target.cancellation.cancelled(), if worker.is_some() => Err(McpError::CallFailed("worker stopped after dispatch".into())),
            () = tokio::time::sleep_until(deadline) => Err(McpError::caused(
                McpError::CallFailed("Hull's MCP call deadline elapsed".into()),
                ServiceError::Timeout { timeout },
            )),
            result = target.peer.call_tool_once(request) => result.map_err(|source| {
                let error = McpError::caused(McpError::CallFailed("MCP tool call failed".into()), source);
                if matches!(
                    error.cause(),
                    Some(FailureCause::SessionExpired | FailureCause::ConnectionLost)
                ) {
                    target.lost.store(true, Ordering::SeqCst);
                }
                error
            }),
        };
        // The tool's name and duration only: no window titles, arguments or results.
        if self.key.server() == "computer-use" && dispatched.elapsed() > Duration::from_secs(2) {
            tracing::warn!(name: "hull.timing.desktop_call_slow",
                tool = call.call.name(),
                elapsed_ms = dispatched.elapsed().as_millis(),
                "a desktop call was slow"
            );
        }
        if response.is_ok()
            && let Some(guard) = worker
        {
            guard.disarm();
        }
        let outcome = match &response {
            Ok(rmcp::model::CallToolResponse::Complete(reply))
                if !reply.is_error.unwrap_or(false) =>
            {
                McpCallOutcome::Succeeded
            }
            Err(error)
                if error.needs_sign_in() || error.cause() == Some(FailureCause::AuthRejected) =>
            {
                McpCallOutcome::NeedsSignIn
            }
            _ => McpCallOutcome::Failed,
        };
        self.last_call_outcome
            .store(outcome as u8, Ordering::Relaxed);
        let rmcp::model::CallToolResponse::Complete(response) = response? else {
            return Err(McpError::CallFailed(
                "server returned a non-final tool response".into(),
            ));
        };
        let mut images = Vec::new();
        let mut content = Vec::new();
        for block in &response.content {
            if let Some(text) = block.as_text() {
                content.push(text.text.clone());
            } else if let Some(image) = block.as_image() {
                use base64::Engine as _;
                match base64::engine::general_purpose::STANDARD.decode(&image.data) {
                    Ok(bytes) => images.push((image.mime_type.clone(), bytes)),
                    Err(_) => content.push(format!("[invalid {} image]", image.mime_type)),
                }
            } else {
                content.push(
                    serde_json::to_string(block)
                        .unwrap_or_else(|_| "[unserializable MCP content]".into()),
                );
            }
        }
        // Structured results can hold handles (such as a capture id) the text leaves out; keep
        // them, minus strings the text already carries.
        if let Some(serde_json::Value::Object(mut fields)) = response.structured_content.clone() {
            let text = content.join("\n");
            fields.retain(|_, value| value.as_str().is_none_or(|value| !text.contains(value)));
            if !fields.is_empty() {
                content.push(serde_json::Value::Object(fields).to_string());
            }
        }
        let outcome = if response.is_error.unwrap_or(false) {
            ToolOutcome::Error {
                code: "mcp_tool_error".into(),
                message: content.join("\n"),
            }
        } else {
            ToolOutcome::Success {
                content: content
                    .into_iter()
                    .map(|text| ContentBlock::Text { text })
                    .collect(),
            }
        };
        Ok((ToolResult::new(call.call.id(), outcome), images))
    }

    /// The one pre-dispatch check: cancelled, closed or past the deadline.
    fn interrupted(
        &self,
        cancellation: &CancellationToken,
        deadline: tokio::time::Instant,
    ) -> Option<McpError> {
        if cancellation.is_cancelled() {
            Some(McpError::CancelledBeforeDispatch)
        } else if self.cancellation.is_cancelled() {
            Some(McpError::Closed)
        } else if tokio::time::Instant::now() >= deadline {
            Some(McpError::DeadlineBeforeDispatch)
        } else {
            None
        }
    }

    /// Stop new admissions while allowing admitted calls to finish.
    pub fn retire(&self) -> Result<(), McpError> {
        let mut retiring = self.retiring.lock().map_err(|_| McpError::Closed)?;
        *retiring = true;
        self.admitted.close();
        Ok(())
    }

    /// Wait for admitted calls before closing the retired transport.
    pub async fn drain_and_close(&self) -> Result<(), McpError> {
        self.admitted.wait().await;
        self.close().await
    }

    /// Close the transport and owned child process. The session cannot be reused.
    ///
    /// # Errors
    /// Returns an error if RMCP cannot close the transport within its timeout.
    pub async fn close(&self) -> Result<(), McpError> {
        self.cancellation.cancel();
        let mut state = self.service.lock().await;
        if let Some(completed) = state.1 {
            return completed
                .ok_or_else(|| McpError::Connection("MCP close did not complete".into()));
        }
        // RMCP detaches its cleanup on timeout, so later calls cannot establish completion.
        state.1 = Some(false);
        state
            .0
            .close_with_timeout(Duration::from_secs(2))
            .await
            .map_err(|source| {
                McpError::caused(McpError::Connection("MCP close failed".into()), source)
            })?
            .ok_or_else(|| McpError::Connection("MCP close timed out".into()))?;
        state.1 = Some(true);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
