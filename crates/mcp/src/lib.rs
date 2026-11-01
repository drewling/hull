#![cfg_attr(test, allow(dead_code, unused_imports))]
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

use hull_core::{
    ContentBlock, ContentHash, EffectId, McpCall, ProjectId, ToolOutcome, ToolResult, ToolSchema,
};
use rmcp::{
    ClientLifecycleMode, ClientServiceExt, RoleClient,
    model::{CallToolRequestParams, ProtocolVersion, Tool as RemoteTool},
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

#[cfg(not(any(unix, windows)))]
fn os_bytes(value: &OsStr) -> Vec<u8> {
    value.to_string_lossy().as_bytes().to_vec()
}

/// A child MCP server process configuration. Its environment values are not
/// included in diagnostics and should contain only explicitly scoped values.
pub struct StdioServer {
    pub program: PathBuf,
    pub arguments: Vec<OsString>,
    pub working_directory: PathBuf,
    pub environment: Vec<(OsString, OsString)>,
}

/// An MCP server connection managed by RMCP.
pub struct McpSession {
    key: SessionKey,
    service: Mutex<Service>,
    catalog: RwLock<Catalog>,
    cancellation: CancellationToken,
    negotiated_protocol_version: String,
}

/// Reuses live sessions only when project, canonical root, endpoint/transport,
/// credential reference/revision, and authorization context all match.
/// Connection establishment remains explicit so callers can apply their own
/// credential lookup and server configuration policy.
#[derive(Default)]
pub struct McpSessionPool {
    sessions: Mutex<HashMap<SessionKey, Arc<McpSession>>>,
}

impl McpSessionPool {
    #[must_use]
    pub async fn get(&self, key: &SessionKey) -> Option<Arc<McpSession>> {
        self.sessions.lock().await.get(key).cloned()
    }

    /// Insert a session unless a session with the same security scope exists.
    /// Returns the rejected session so the caller can close the duplicate.
    ///
    /// # Errors
    /// Returns the session when another live session already has the same key.
    pub async fn insert(&self, session: Arc<McpSession>) -> Result<(), Arc<McpSession>> {
        let mut sessions = self.sessions.lock().await;
        if sessions.contains_key(session.key()) {
            return Err(session);
        }
        sessions.insert(session.key().clone(), session);
        Ok(())
    }

    /// # Errors
    /// Returns an error if closing the selected session's transport fails.
    pub async fn close(&self, key: &SessionKey) -> Result<bool, McpError> {
        let session = self.sessions.lock().await.remove(key);
        if let Some(session) = session {
            session.close().await?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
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
    /// Launch and initialize a real MCP child process over stdio.
    ///
    /// # Errors
    /// Returns an error if the child process cannot be started or initialized.
    pub async fn connect_stdio(
        key: SessionKey,
        server: StdioServer,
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
            .envs(server.environment);
        let transport = TokioChildProcess::new(command).map_err(|source| {
            McpError::caused(
                McpError::Connection("MCP stdio server failed to start".into()),
                source,
            )
        })?;
        Self::from_transport(key, transport, cancellation).await
    }

    /// Connect to a Streamable HTTP MCP endpoint. `bearer_token` is kept out
    /// of the session key and diagnostics. RMCP's expired-session POST replay
    /// is disabled because tool execution can have external side effects.
    ///
    /// # Errors
    /// Returns an error if the HTTP transport cannot be initialized.
    pub async fn connect_http(
        key: SessionKey,
        endpoint: impl Into<Arc<str>>,
        bearer_token: Option<String>,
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
        config.auth_header = bearer_token;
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
        let negotiated_protocol_version = service
            .peer_info()
            .map(|info| info.protocol_version.as_str().to_owned())
            .ok_or_else(|| {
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
            negotiated_protocol_version,
        })
    }

    #[must_use]
    pub fn key(&self) -> &SessionKey {
        &self.key
    }

    /// The protocol version negotiated with the connected server.
    #[must_use]
    pub fn negotiated_protocol_version(&self) -> &str {
        &self.negotiated_protocol_version
    }

    /// Reports whether the RMCP-managed local transport is still open.
    ///
    /// This observes completion of RMCP's local service cleanup, not remote
    /// server health. The service mutex is shared with requests and close, so
    /// this check waits for any operation currently holding that mutex.
    pub async fn is_transport_open(&self) -> bool {
        let service = self.service.lock().await;
        !service.peer().is_transport_closed()
    }

    /// List every tool, including all server-provided pages, and refresh the
    /// catalog revision used to guard later dispatch.
    ///
    /// # Errors
    /// Returns an error if discovery fails or the server exposes duplicate tools.
    pub async fn discover_tools(&self) -> Result<Vec<ToolSchema>, McpError> {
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
            .map(to_tool_schema)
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
            revision: Some(revision),
            tools: tool_hashes,
        };
        Ok(schemas)
    }

    /// Dispatch exactly one approved tool request. The broker runs once for
    /// every invocation immediately before dispatch. Its future is not dropped
    /// on cancellation or deadline because it may have committed durable intent.
    /// Once the broker succeeds, cancellation before transport dispatch and all
    /// later transport failures are uncertain and must not be retried here. If
    /// the caller drops this future while the broker is pending, it must
    /// reconcile the effect by `EffectId` instead of assuming no dispatch intent.
    ///
    /// # Errors
    /// Returns a pre-dispatch error when validation or broker approval fails,
    /// and an uncertain error if the transport outcome is unknown after dispatch.
    pub async fn invoke(
        &self,
        call: &McpCall,
        broker: &EffectBroker,
        cancellation: &CancellationToken,
    ) -> Result<ToolResult, InvocationError> {
        self.invoke_with_dispatch_hook(call, broker, cancellation, || ())
            .await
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
        let arguments = self.validate_call(call).await?;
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
        let call_id = call.call.id();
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
            .map(|block| ContentBlock::Text {
                text: block
                    .as_text()
                    .map(|text| text.text.clone())
                    .or_else(|| serde_json::to_string(block).ok())
                    .unwrap_or_else(|| "[unserializable MCP content]".into()),
            })
            .collect::<Vec<_>>();
        let outcome = if response.is_error.unwrap_or(false) {
            ToolOutcome::Error {
                code: "mcp_tool_error".into(),
                message: content
                    .iter()
                    .filter_map(|block| match block {
                        ContentBlock::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            }
        } else {
            ToolOutcome::Success { content }
        };
        Ok(ToolResult::new(call_id, Some(effect_id), outcome))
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

    async fn validate_call(
        &self,
        call: &McpCall,
    ) -> Result<serde_json::Map<String, serde_json::Value>, McpError> {
        {
            let catalog = self.catalog.read().await;
            if catalog.revision.as_ref() != Some(&call.catalog_revision) {
                return Err(McpError::StaleCatalog);
            }
            match catalog.tools.get(call.call.name()) {
                Some(hash) if hash == &call.schema_hash => {}
                Some(_) => return Err(McpError::StaleCatalog),
                None => return Err(McpError::UnknownTool(call.call.name().to_owned())),
            }
        }
        call.call
            .arguments()
            .as_object()
            .cloned()
            .ok_or(McpError::InvalidArguments)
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

fn to_tool_schema(tool: RemoteTool) -> Result<ToolSchema, McpError> {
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
}

/// Canonicalize a project root before using it in a session key.
///
/// # Errors
/// Returns an I/O error when the path does not exist or cannot be resolved.
pub fn canonical_project_root(path: impl AsRef<Path>) -> Result<PathBuf, std::io::Error> {
    std::fs::canonicalize(path)
}

#[cfg(test)]
mod tests {
    use std::{ffi::OsString, fs, path::Path};

    use hull_core::{ContentHash, ProjectId};

    use super::{McpSession, SessionKey, StdioServer, TransportIdentity};

    fn hash(label: &str) -> ContentHash {
        ContentHash::sha256(label.as_bytes())
    }

    fn make_key(
        project: ProjectId,
        root: &Path,
        endpoint: TransportIdentity,
        credential_reference: &str,
        credential_revision: &str,
        authorization_context: &str,
    ) -> SessionKey {
        SessionKey::new(
            project,
            root,
            endpoint,
            hash(credential_reference),
            hash(credential_revision),
            hash(authorization_context),
        )
        .unwrap()
    }

    #[test]
    fn sessions_are_isolated_by_project_root_endpoint_credentials_and_authorization() {
        let root = std::env::temp_dir().join(format!("hull-mcp-root-{}", ProjectId::new()));
        let other_root = root.with_extension("other");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&other_root).unwrap();
        let project = ProjectId::new();
        let endpoint = TransportIdentity::streamable_http("https://mcp.example/a");
        let base = make_key(
            project,
            &root,
            endpoint.clone(),
            "credential-ref-a",
            "credential-revision-1",
            "authorization-a",
        );

        assert_ne!(
            base,
            make_key(
                ProjectId::new(),
                &root,
                endpoint.clone(),
                "credential-ref-a",
                "credential-revision-1",
                "authorization-a",
            )
        );
        assert_ne!(
            base,
            make_key(
                project,
                &other_root,
                endpoint.clone(),
                "credential-ref-a",
                "credential-revision-1",
                "authorization-a",
            )
        );
        assert_ne!(
            base,
            make_key(
                project,
                &root,
                TransportIdentity::streamable_http("https://mcp.example/b"),
                "credential-ref-a",
                "credential-revision-1",
                "authorization-a",
            )
        );
        assert_ne!(
            base,
            make_key(
                project,
                &root,
                TransportIdentity::stdio(&StdioServer {
                    program: "fixture".into(),
                    arguments: Vec::new(),
                    working_directory: root.clone(),
                    environment: Vec::new(),
                }),
                "credential-ref-a",
                "credential-revision-1",
                "authorization-a",
            )
        );
        assert_ne!(
            base,
            make_key(
                project,
                &root,
                endpoint.clone(),
                "credential-ref-b",
                "credential-revision-1",
                "authorization-a",
            )
        );
        assert_ne!(
            base,
            make_key(
                project,
                &root,
                endpoint.clone(),
                "credential-ref-a",
                "credential-revision-2",
                "authorization-a",
            )
        );
        assert_ne!(
            base,
            make_key(
                project,
                &root,
                endpoint,
                "credential-ref-a",
                "credential-revision-1",
                "authorization-b",
            )
        );

        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(other_root).unwrap();
    }

    #[test]
    fn session_key_debug_does_not_expose_endpoint_or_auth_identifiers() {
        let root = std::env::temp_dir();
        let endpoint_marker = "https://user:password@example.test/mcp?token=secret";
        let marker = "do-not-log-this-profile-id";
        let key = make_key(
            ProjectId::new(),
            &root,
            TransportIdentity::streamable_http(endpoint_marker),
            marker,
            "credential-revision-secret",
            "authorization-context-secret",
        );

        let debug = format!("{key:?}");
        assert!(!debug.contains(endpoint_marker));
        assert!(!debug.contains("password"));
        assert!(!debug.contains("token=secret"));
        assert!(!debug.contains(marker));
        assert!(!debug.contains("credential-revision-secret"));
        assert!(!debug.contains("authorization-context-secret"));
    }

    #[tokio::test]
    async fn stdio_start_failure_keeps_its_source_without_exposing_process_details() {
        use std::error::Error as _;

        let root = std::env::temp_dir();
        let project = ProjectId::new();
        let server = StdioServer {
            program: root.join(format!("missing-mcp-server-{}", ProjectId::new())),
            arguments: Vec::new(),
            working_directory: root.clone(),
            environment: Vec::new(),
        };
        let key = make_key(
            project,
            &root,
            TransportIdentity::stdio(&server),
            "credential-ref",
            "credential-revision",
            "authorization-context",
        );

        let Err(error) =
            McpSession::connect_stdio(key, server, tokio_util::sync::CancellationToken::new())
                .await
        else {
            panic!("the fixture executable does not exist");
        };

        assert_eq!(
            error.to_string(),
            "MCP connection failed: MCP stdio server failed to start"
        );
        let source = error.source().expect("the typed source is retained");
        assert!(
            source
                .source()
                .and_then(|source| source.downcast_ref::<std::io::Error>())
                .is_some()
        );
        let diagnostic = format!("{error:?}");
        assert!(diagnostic.contains("[REDACTED]"));
        assert!(!diagnostic.contains("missing-mcp-server-"));
    }

    #[test]
    fn stdio_identity_includes_process_configuration_without_debug_leaks() {
        let server = StdioServer {
            program: "python3".into(),
            arguments: vec![OsString::from("server.py")],
            working_directory: "/tmp/project".into(),
            environment: vec![(OsString::from("AUTH_TOKEN"), OsString::from("secret"))],
        };
        let same = StdioServer {
            program: "python3".into(),
            arguments: vec![OsString::from("server.py")],
            working_directory: "/tmp/project".into(),
            environment: vec![(OsString::from("AUTH_TOKEN"), OsString::from("secret"))],
        };
        let changed = StdioServer {
            environment: vec![(OsString::from("AUTH_TOKEN"), OsString::from("other"))],
            program: same.program.clone(),
            arguments: same.arguments.clone(),
            working_directory: same.working_directory.clone(),
        };
        assert_eq!(
            TransportIdentity::stdio(&server),
            TransportIdentity::stdio(&same)
        );
        assert_ne!(
            TransportIdentity::stdio(&server),
            TransportIdentity::stdio(&changed)
        );
        assert!(!format!("{:?}", TransportIdentity::stdio(&server)).contains("secret"));
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use std::{future::Future, io, sync::Arc, time::Duration};

    use hull_core::{ContentHash, ProjectId};
    use rmcp::{
        RoleClient,
        service::{RxJsonRpcMessage, TxJsonRpcMessage},
        transport::Transport,
    };
    use tokio::sync::Notify;
    use tokio_util::sync::CancellationToken;

    use super::{Catalog, McpSession, Service, SessionKey, TransportIdentity};

    struct GatedCloseTransport {
        close_started: Arc<Notify>,
        release_close: Arc<Notify>,
    }

    impl Transport<RoleClient> for GatedCloseTransport {
        type Error = io::Error;

        fn send(
            &mut self,
            _item: TxJsonRpcMessage<RoleClient>,
        ) -> impl Future<Output = Result<(), Self::Error>> + Send + 'static {
            std::future::ready(Ok(()))
        }

        async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleClient>> {
            std::future::pending().await
        }

        async fn close(&mut self) -> Result<(), Self::Error> {
            self.close_started.notify_one();
            self.release_close.notified().await;
            Ok(())
        }
    }

    fn gated_session() -> (McpSession, Arc<Notify>, Arc<Notify>) {
        let close_started = Arc::new(Notify::new());
        let release_close = Arc::new(Notify::new());
        let transport = GatedCloseTransport {
            close_started: close_started.clone(),
            release_close: release_close.clone(),
        };
        let cancellation = CancellationToken::new();
        let service: Service = rmcp::service::serve_directly_with_ct::<
            RoleClient,
            (),
            _,
            io::Error,
            rmcp::transport::TransportAdapterIdentity,
        >((), transport, None, cancellation.clone());
        let key = SessionKey::new(
            ProjectId::new(),
            std::env::temp_dir(),
            TransportIdentity::streamable_http("https://mcp.example.test"),
            ContentHash::sha256(b"test credential reference"),
            ContentHash::sha256(b"test credential revision"),
            ContentHash::sha256(b"test authorization context"),
        )
        .expect("temporary directory should canonicalize");
        let session = McpSession {
            key,
            service: tokio::sync::Mutex::new(service),
            catalog: tokio::sync::RwLock::new(Catalog::default()),
            cancellation,
            negotiated_protocol_version: "test".to_owned(),
        };
        (session, close_started, release_close)
    }

    #[tokio::test]
    async fn session_reports_open_until_pending_rmcp_cleanup_finishes() {
        let (session, close_started, release_close) = gated_session();
        assert!(session.is_transport_open().await);

        let (result, service_closed, transport_closed) = {
            let mut service = session.service.lock().await;
            let peer = service.peer().clone();
            let result = service
                .close_with_timeout(Duration::from_millis(20))
                .await
                .expect("RMCP close task should not fail");
            (result, service.is_closed(), peer.is_transport_closed())
        };
        assert!(result.is_none(), "the gated cleanup should time out");
        assert!(service_closed, "RMCP relinquishes its handle on timeout");
        assert!(
            !transport_closed,
            "the service-side receiver remains open until cleanup completes"
        );
        assert!(session.cancellation.is_cancelled());
        assert!(
            session.is_transport_open().await,
            "shutdown intent does not mean RMCP transport cleanup has completed"
        );

        tokio::time::timeout(Duration::from_secs(1), close_started.notified())
            .await
            .expect("RMCP should enter transport.close before its timeout");
        release_close.notify_one();
        tokio::time::timeout(Duration::from_secs(1), async {
            while session.is_transport_open().await {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("session should report closed after RMCP cleanup completes");
    }

    #[tokio::test]
    async fn session_reports_closed_after_close_cleanup_completes() {
        let (session, close_started, release_close) = gated_session();
        let peer = session.service.lock().await.peer().clone();
        let session = Arc::new(session);
        let closing_session = Arc::clone(&session);
        let close = tokio::spawn(async move {
            let mut service = closing_session.service.lock().await;
            service.close_with_timeout(Duration::from_secs(1)).await
        });

        tokio::time::timeout(Duration::from_secs(1), close_started.notified())
            .await
            .expect("RMCP should enter transport.close");
        assert!(!peer.is_transport_closed());
        release_close.notify_one();

        let result = close
            .await
            .expect("RMCP close task should not panic")
            .expect("RMCP close should not fail");
        assert!(result.is_some(), "cleanup should complete before timeout");
        assert!(peer.is_transport_closed());
        assert!(!session.is_transport_open().await);
    }
}
