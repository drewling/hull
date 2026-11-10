//! Runtime-brokered MCP client sessions.
//!
//! A session is scoped to a project, canonical project root, endpoint/transport,
//! credential revision, and authorization context. Tool calls are always passed through the required broker callback
//! immediately before the one transport dispatch. A transport error or
//! cancellation after that point is uncertain and is never retried here.

use std::{
    collections::HashMap,
    error::Error as StdError,
    ffi::{OsStr, OsString},
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use http::{HeaderName, HeaderValue};
use hull_core::{
    ContentBlock, ContentHash, EffectId, McpCall, ProjectId, ToolOutcome, ToolResult, ToolSchema,
};
use rmcp::{
    ClientLifecycleMode, ClientServiceExt, RoleClient,
    model::{CallToolRequestParams, ProtocolVersion},
    service::RunningService,
    transport::{StreamableHttpClientTransport, TokioChildProcess, TransportAdapterIdentity},
};
use thiserror::Error;
use tokio::{
    process::Command,
    sync::{Mutex, RwLock},
};
use tokio_util::sync::CancellationToken;

type Service = RunningService<RoleClient, ()>;

/// An opaque identity for credentials or a local auth profile.
///
/// Supply a content hash of the auth-profile identity, never a credential
/// value. This value participates in connection reuse and is safe to log.
#[derive(Clone, Eq, Hash, PartialEq)]
pub struct SessionKey {
    project: ProjectId,
    root: PathBuf,
    endpoint: TransportIdentity,
    credential_reference: ContentHash,
    credential_revision: ContentHash,
    authorization_context: ContentHash,
}

/// Opaque identity for a transport endpoint. The digest includes the transport
/// kind and configuration, but never exposes the configured URL or process
/// environment through debug output.
#[derive(Clone, Eq, Hash, PartialEq)]
pub struct TransportIdentity {
    kind: TransportKind,
    digest: ContentHash,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum TransportKind {
    Stdio,
    StreamableHttp,
}

impl TransportKind {
    const fn label(self) -> &'static str {
        match self {
            Self::Stdio => "MCP stdio",
            Self::StreamableHttp => "Streamable HTTP",
        }
    }
}

impl fmt::Debug for SessionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionKey")
            .field("project", &self.project)
            .field("root", &self.root)
            .field("endpoint", &"[opaque]")
            .field("credential_reference", &"[opaque]")
            .field("credential_revision", &"[opaque]")
            .field("authorization_context", &"[opaque]")
            .finish()
    }
}

impl fmt::Debug for TransportIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self.kind {
            TransportKind::Stdio => "stdio",
            TransportKind::StreamableHttp => "streamable_http",
        };
        f.debug_struct("TransportIdentity")
            .field("kind", &kind)
            .field("endpoint", &"[opaque]")
            .finish_non_exhaustive()
    }
}

impl SessionKey {
    /// Create a session key using a canonicalized project root and all
    /// isolation dimensions: transport endpoint, credential reference and
    /// revision, and capability/authorization context. Hash the credential
    /// reference rather than storing or logging a credential value.
    ///
    /// # Errors
    /// Returns an I/O error when the project root cannot be canonicalized.
    pub fn new(
        project: ProjectId,
        root: impl AsRef<Path>,
        endpoint: TransportIdentity,
        credential_reference: ContentHash,
        credential_revision: ContentHash,
        authorization_context: ContentHash,
    ) -> Result<Self, std::io::Error> {
        Ok(Self {
            project,
            root: std::fs::canonicalize(root)?,
            endpoint,
            credential_reference,
            credential_revision,
            authorization_context,
        })
    }

    #[must_use]
    pub const fn project(&self) -> ProjectId {
        self.project
    }
}

impl TransportIdentity {
    /// Derive the identity of a stdio server from its exact executable,
    /// arguments, working directory, and explicit environment.
    #[must_use]
    pub fn stdio(server: &StdioServer) -> Self {
        let mut bytes = b"hull-mcp-stdio-v1".to_vec();
        append_identity_field(&mut bytes, &os_bytes(server.program.as_os_str()));
        append_identity_field(&mut bytes, &os_bytes(server.working_directory.as_os_str()));
        append_identity_field(&mut bytes, &(server.arguments.len() as u64).to_be_bytes());
        for argument in &server.arguments {
            append_identity_field(&mut bytes, &os_bytes(argument));
        }
        append_identity_field(&mut bytes, &(server.environment.len() as u64).to_be_bytes());
        for (name, value) in &server.environment {
            append_identity_field(&mut bytes, &os_bytes(name));
            append_identity_field(&mut bytes, &os_bytes(value));
        }
        Self {
            kind: TransportKind::Stdio,
            digest: ContentHash::sha256(&bytes),
        }
    }

    /// Derive the identity of a Streamable HTTP endpoint. The raw URL is
    /// hashed and is never retained or included in diagnostics.
    #[must_use]
    pub fn streamable_http(endpoint: &str) -> Self {
        let mut bytes = b"hull-mcp-streamable-http-v1".to_vec();
        append_identity_field(&mut bytes, endpoint.as_bytes());
        Self {
            kind: TransportKind::StreamableHttp,
            digest: ContentHash::sha256(&bytes),
        }
    }
}

fn append_identity_field(target: &mut Vec<u8>, value: &[u8]) {
    target.extend_from_slice(&(value.len() as u64).to_be_bytes());
    target.extend_from_slice(value);
}

#[cfg(unix)]
fn os_bytes(value: &OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;

    value.as_bytes().to_vec()
}

#[cfg(windows)]
fn os_bytes(value: &OsStr) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;

    value.encode_wide().flat_map(u16::to_le_bytes).collect()
}

/// Request headers for a Streamable HTTP server. Values are never formatted.
///
/// `Authorization: Bearer <token>` is sent through the transport's auth slot and
/// every other header is sent as given.
#[derive(Default)]
pub struct HttpHeaders {
    bearer_token: Option<String>,
    custom: HashMap<HeaderName, HeaderValue>,
}

impl HttpHeaders {
    /// Validate and collect headers.
    ///
    /// # Errors
    /// Returns [`McpError::Connection`] when a name or value is not valid HTTP,
    /// `Authorization` is not a bearer token, or a header is reserved by the
    /// MCP transport.
    pub fn new(headers: impl IntoIterator<Item = (String, String)>) -> Result<Self, McpError> {
        let invalid = || McpError::Connection("MCP HTTP header is invalid".into());
        let mut parsed = Self::default();
        for (name, value) in headers {
            if name.eq_ignore_ascii_case("authorization") {
                let token = value.strip_prefix("Bearer ").ok_or_else(invalid)?;
                if token.trim().is_empty() || token.contains(['\r', '\n']) {
                    return Err(invalid());
                }
                parsed.bearer_token = Some(token.to_owned());
                continue;
            }
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| invalid())?;
            if RESERVED_HEADERS.contains(&name.as_str()) {
                return Err(McpError::Connection(
                    "MCP HTTP header is reserved by the transport".into(),
                ));
            }
            let mut value = HeaderValue::from_str(&value).map_err(|_| invalid())?;
            value.set_sensitive(true);
            parsed.custom.insert(name, value);
        }
        Ok(parsed)
    }
}

impl fmt::Debug for HttpHeaders {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("HttpHeaders([REDACTED])")
    }
}

/// Headers the MCP transport owns.
const RESERVED_HEADERS: [&str; 3] = ["accept", "mcp-session-id", "last-event-id"];

/// A child MCP server process configuration. Its environment values are not
/// included in diagnostics and should contain only explicitly scoped values.
pub struct StdioServer {
    pub program: PathBuf,
    pub arguments: Vec<OsString>,
    pub working_directory: PathBuf,
    pub environment: Vec<(OsString, OsString)>,
}

/// The tools returned by one discovery and the exact revision used to guard dispatch.
pub struct McpToolCatalog {
    pub revision: ContentHash,
    pub tools: Vec<ToolSchema>,
}

/// An MCP server connection managed by RMCP.
pub struct McpSession {
    key: SessionKey,
    service: Mutex<Service>,
    catalog: RwLock<Catalog>,
    cancellation: CancellationToken,
}

#[derive(Default)]
struct Catalog {
    revision: Option<ContentHash>,
    tools: HashMap<String, ContentHash>,
}

/// Errors before a request is sent. These are safe to report as not dispatched.
#[derive(Debug, Error)]
pub enum McpError {
    #[error("MCP connection failed: {0}")]
    Connection(String),
    #[error("MCP discovery failed: {0}")]
    Discovery(String),
    #[error("MCP call was rejected before dispatch: {0}")]
    Broker(String),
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
    #[error("MCP session key does not match the configured endpoint and transport")]
    EndpointMismatch,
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

impl McpError {
    fn caused(context: Self, source: impl StdError + Send + Sync + 'static) -> Self {
        Self::Caused {
            context: Box::new(context),
            source: McpErrorSource::new(source),
        }
    }
}

/// A response may have been acted on by the server. Callers must not replay it.
#[derive(Debug, Error)]
pub enum InvocationError {
    #[error(transparent)]
    BeforeDispatch(#[from] McpError),
    #[error("MCP call outcome is uncertain after dispatch: {reason}")]
    Uncertain {
        effect_id: EffectId,
        reason: String,
        #[source]
        source: Option<McpErrorSource>,
    },
}

/// A mandatory policy callback, owned by the runtime, that persists and
/// authorizes one effect immediately before the MCP transport request.
pub type EffectBroker = dyn Fn(
        &McpCall,
    )
        -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), McpError>> + Send + '_>>
    + Send
    + Sync;

impl McpSession {
    /// Launch and initialize a real MCP child process over stdio. The child
    /// starts from `inherited_environment` with the server's own environment on top.
    ///
    /// # Errors
    /// Returns an error if the child process cannot be started or initialized.
    pub async fn connect_stdio(
        key: SessionKey,
        server: StdioServer,
        inherited_environment: Vec<(OsString, OsString)>,
        cancellation: CancellationToken,
    ) -> Result<Self, McpError> {
        if key.endpoint != TransportIdentity::stdio(&server) {
            return Err(McpError::EndpointMismatch);
        }
        let mut command = Command::new(server.program);
        command
            .env_clear()
            .args(server.arguments)
            .current_dir(server.working_directory)
            .envs(inherited_environment)
            .envs(server.environment);
        let transport = TokioChildProcess::new(command).map_err(|source| {
            McpError::caused(
                McpError::Connection("MCP stdio server failed to start".into()),
                source,
            )
        })?;
        Self::from_transport(key, transport, cancellation).await
    }

    /// Connect to a Streamable HTTP MCP endpoint. `headers` are kept out
    /// of the session key and diagnostics. RMCP's expired-session POST replay
    /// is disabled because tool execution can have external side effects.
    ///
    /// # Errors
    /// Returns an error if the HTTP transport cannot be initialized.
    pub async fn connect_http(
        key: SessionKey,
        endpoint: impl Into<Arc<str>>,
        headers: HttpHeaders,
        cancellation: CancellationToken,
    ) -> Result<Self, McpError> {
        let endpoint = endpoint.into();
        if key.endpoint != TransportIdentity::streamable_http(&endpoint) {
            return Err(McpError::EndpointMismatch);
        }
        let mut config =
            rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig::with_uri(
                Arc::clone(&endpoint),
            );
        config.reinit_on_expired_session = false;
        config.max_concurrent_requests = 1;
        config.allow_stateless = false;
        config.auth_header = headers.bearer_token;
        config.custom_headers = headers.custom;
        let transport = StreamableHttpClientTransport::from_config(config);
        Self::from_transport(key, transport, cancellation).await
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
        let kind = key.endpoint.kind;
        let cancellation = cancellation.child_token();
        let lifecycle = ClientLifecycleMode::Auto {
            preferred_versions: vec![ProtocolVersion::LATEST],
            legacy_version: Some(ProtocolVersion::LATEST_WITH_INITIALIZE),
        };
        let service = tokio::select! {
            () = cancellation.cancelled() => Err(McpError::Closed),
            result = ().serve_with_lifecycle(transport, lifecycle) => {
                result.map_err(|source| {
                    McpError::caused(
                        McpError::Connection(format!("{} initialization failed", kind.label())),
                        source,
                    )
                })
            }
        }?;
        service.peer_info().ok_or_else(|| {
            McpError::Connection(format!(
                "{} server did not negotiate a protocol version",
                kind.label()
            ))
        })?;
        Ok(Self {
            key,
            service: Mutex::new(service),
            catalog: RwLock::new(Catalog::default()),
            cancellation,
        })
    }

    #[must_use]
    pub fn key(&self) -> &SessionKey {
        &self.key
    }

    /// List every tool, including all server-provided pages, and refresh the
    /// catalog revision used to guard later dispatch.
    ///
    /// # Errors
    /// Returns an error if discovery fails or the server exposes duplicate tools.
    pub async fn discover_tools(&self) -> Result<McpToolCatalog, McpError> {
        let tools = {
            let service = self.service.lock().await;
            tokio::select! {
                () = self.cancellation.cancelled() => return Err(McpError::Closed),
                result = service.peer().list_all_tools() => result.map_err(|source| {
                    McpError::caused(
                        McpError::Discovery(format!(
                            "{} tool discovery failed",
                            self.key.endpoint.kind.label()
                        )),
                        source,
                    )
                })?,
            }
        };
        let mut schemas = tools
            .into_iter()
            .map(|tool| {
                let schema = serde_json::to_value(tool.input_schema).map_err(|source| {
                    McpError::caused(
                        McpError::Discovery("MCP tool schema serialization failed".into()),
                        source,
                    )
                })?;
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
        };
        Ok(McpToolCatalog {
            revision,
            tools: schemas,
        })
    }

    /// Invokes a validated tool after the broker authorizes it, creating `dispatch_guard`
    /// immediately before transport dispatch and retaining it through the transport await.
    ///
    /// This hook is for local lifecycle observation only. It receives no call or argument data.
    ///
    /// # Errors
    /// Returns a pre-dispatch error when validation or broker approval fails, and an uncertain
    /// error if the transport outcome is unknown after dispatch.
    pub async fn invoke_with_dispatch_hook<F, G>(
        &self,
        call: &McpCall,
        broker: &EffectBroker,
        cancellation: &CancellationToken,
        on_dispatch: F,
    ) -> Result<ToolResult, InvocationError>
    where
        F: FnOnce() -> G + Send,
        G: Send,
    {
        if cancellation.is_cancelled() || self.cancellation.is_cancelled() {
            return Err(McpError::CancelledBeforeDispatch.into());
        }
        let remaining = call.deadline.as_utc() - chrono::Utc::now();
        let timeout = remaining
            .to_std()
            .map_err(|source| McpError::caused(McpError::DeadlineBeforeDispatch, source))?;
        let deadline = tokio::time::Instant::now() + timeout;
        if call.context.scope.project() != self.key.project {
            return Err(McpError::ScopeMismatch.into());
        }
        let service = tokio::select! {
            biased;
            () = cancellation.cancelled() => return Err(McpError::CancelledBeforeDispatch.into()),
            () = self.cancellation.cancelled() => return Err(McpError::Closed.into()),
            () = tokio::time::sleep_until(deadline) => return Err(McpError::DeadlineBeforeDispatch.into()),
            service = self.service.lock() => service,
        };
        if tokio::time::Instant::now() >= deadline {
            return Err(McpError::DeadlineBeforeDispatch.into());
        }
        {
            let catalog = self.catalog.read().await;
            if catalog.revision.as_ref() != Some(&call.catalog_revision) {
                return Err(McpError::StaleCatalog.into());
            }
            let schema_hash = catalog
                .tools
                .get(call.call.name())
                .ok_or_else(|| McpError::UnknownTool(call.call.name().to_owned()))?;
            if schema_hash != &call.schema_hash {
                return Err(McpError::StaleCatalog.into());
            }
        }
        let arguments = call
            .call
            .arguments()
            .as_object()
            .cloned()
            .ok_or(McpError::InvalidArguments)?;
        if cancellation.is_cancelled() {
            return Err(McpError::CancelledBeforeDispatch.into());
        }
        if self.cancellation.is_cancelled() {
            return Err(McpError::Closed.into());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(McpError::DeadlineBeforeDispatch.into());
        }
        broker(call).await?;

        let effect_id = call.effect_id;
        self.check_after_broker(effect_id, cancellation, deadline)?;
        let _dispatch_guard = on_dispatch();
        let request =
            CallToolRequestParams::new(call.call.name().to_owned()).with_arguments(arguments);
        let response = tokio::select! {
            biased;
            () = cancellation.cancelled() => return Err(InvocationError::Uncertain { effect_id, reason: "cancelled after dispatch".into(), source: None }),
            () = self.cancellation.cancelled() => return Err(InvocationError::Uncertain { effect_id, reason: "session closed after dispatch".into(), source: None }),
            () = tokio::time::sleep_until(deadline) => return Err(InvocationError::Uncertain { effect_id, reason: "deadline elapsed after dispatch".into(), source: None }),
            result = service.call_tool_once(request) => result.map_err(|source| InvocationError::Uncertain {
                effect_id,
                reason: format!("{} tool call failed", self.key.endpoint.kind.label()),
                source: Some(McpErrorSource::new(source)),
            })?,
        };
        let rmcp::model::CallToolResponse::Complete(response) = response else {
            return Err(InvocationError::Uncertain {
                effect_id,
                reason: "server returned a non-final tool response".into(),
                source: None,
            });
        };
        let content = response
            .content
            .iter()
            .map(|block| {
                block
                    .as_text()
                    .map(|text| text.text.clone())
                    .or_else(|| serde_json::to_string(block).ok())
                    .unwrap_or_else(|| "[unserializable MCP content]".into())
            })
            .collect::<Vec<_>>();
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
        Ok(ToolResult::new(call.call.id(), Some(effect_id), outcome))
    }

    fn check_after_broker(
        &self,
        effect_id: EffectId,
        cancellation: &CancellationToken,
        deadline: tokio::time::Instant,
    ) -> Result<(), InvocationError> {
        let reason = if cancellation.is_cancelled() {
            Some("cancelled after broker commit before transport dispatch")
        } else if self.cancellation.is_cancelled() {
            Some("session closed after broker commit before transport dispatch")
        } else if tokio::time::Instant::now() >= deadline {
            Some("deadline elapsed after broker commit before transport dispatch")
        } else {
            None
        };
        if let Some(reason) = reason {
            return Err(InvocationError::Uncertain {
                effect_id,
                reason: reason.into(),
                source: None,
            });
        }
        Ok(())
    }

    /// Close the transport and owned child process. The session cannot be reused.
    ///
    /// # Errors
    /// Returns an error if RMCP cannot close the transport within its timeout.
    pub async fn close(&self) -> Result<(), McpError> {
        self.cancellation.cancel();
        let mut service = self.service.lock().await;
        service
            .close_with_timeout(Duration::from_secs(2))
            .await
            .map(|_| ())
            .map_err(|source| {
                McpError::caused(
                    McpError::Connection(format!(
                        "{} close failed",
                        self.key.endpoint.kind.label()
                    )),
                    source,
                )
            })
    }
}

#[cfg(test)]
mod tests;
