//! Runtime-brokered MCP client sessions.
//!
//! A session is scoped to a project, canonical project root, and opaque auth
//! scope. Tool calls are always passed through the required broker callback
//! immediately before the one transport dispatch. A transport error or
//! cancellation after that point is uncertain and is never retried here.

use std::{
    collections::HashMap,
    ffi::OsString,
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
    auth_scope: ContentHash,
}

impl fmt::Debug for SessionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionKey")
            .field("project", &self.project)
            .field("root", &self.root)
            .field("auth_scope", &"[opaque]")
            .finish()
    }
}

impl SessionKey {
    /// Create a session key using a canonicalized project root.
    ///
    /// # Errors
    /// Returns an I/O error when the project root cannot be canonicalized.
    pub fn new(
        project: ProjectId,
        root: impl AsRef<Path>,
        auth_scope: ContentHash,
    ) -> Result<Self, std::io::Error> {
        Ok(Self {
            project,
            root: std::fs::canonicalize(root)?,
            auth_scope,
        })
    }

    #[must_use]
    pub const fn project(&self) -> ProjectId {
        self.project
    }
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
}

/// Reuses live sessions only when project, canonical root, and auth scope all
/// match. Connection establishment remains explicit so callers can apply their
/// own credential lookup and server configuration policy.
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
}

/// A response may have been acted on by the server. Callers must not replay it.
#[derive(Debug, Error)]
pub enum InvocationError {
    #[error(transparent)]
    BeforeDispatch(#[from] McpError),
    #[error("MCP call outcome is uncertain after dispatch: {reason}")]
    Uncertain { effect_id: EffectId, reason: String },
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
        let mut command = Command::new(server.program);
        command
            .env_clear()
            .args(server.arguments)
            .current_dir(server.working_directory)
            .envs(server.environment);
        let transport = TokioChildProcess::new(command)
            .map_err(|error| McpError::Connection(error.to_string()))?;
        let cancellation = cancellation.child_token();
        let service = initialize(transport, cancellation.clone()).await?;
        Ok(Self {
            key,
            service: Mutex::new(service),
            catalog: RwLock::new(Catalog::default()),
            cancellation,
        })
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
        let mut config =
            rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig::with_uri(
                endpoint,
            );
        config.reinit_on_expired_session = false;
        config.max_concurrent_requests = 1;
        config.allow_stateless = false;
        config.auth_header = bearer_token;
        let transport = StreamableHttpClientTransport::from_config(config);
        let cancellation = cancellation.child_token();
        let service = initialize(transport, cancellation.clone()).await?;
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
    pub async fn discover_tools(&self) -> Result<Vec<ToolSchema>, McpError> {
        let tools = {
            let service = self.service.lock().await;
            tokio::select! {
                () = self.cancellation.cancelled() => return Err(McpError::Closed),
                result = service.peer().list_all_tools() => result.map_err(|error| McpError::Discovery(error.to_string()))?,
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
        let serialized =
            serde_json::to_vec(&schemas).map_err(|error| McpError::Discovery(error.to_string()))?;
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

    /// Dispatch exactly one approved tool request. Once the broker succeeds,
    /// all transport failures, timeouts, and cancellation are classified as
    /// uncertain and must not be retried by this adapter.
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
        if cancellation.is_cancelled() || self.cancellation.is_cancelled() {
            return Err(McpError::CancelledBeforeDispatch.into());
        }
        let remaining = call.deadline.as_utc() - chrono::Utc::now();
        let timeout = remaining
            .to_std()
            .map_err(|_| McpError::DeadlineBeforeDispatch)?;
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
            match catalog.tools.get(call.call.name()) {
                Some(hash) if hash == &call.schema_hash => {}
                Some(_) => return Err(McpError::StaleCatalog.into()),
                None => return Err(McpError::UnknownTool(call.call.name().to_owned()).into()),
            }
        }

        let arguments = call
            .call
            .arguments()
            .as_object()
            .cloned()
            .ok_or(McpError::InvalidArguments)?;
        tokio::select! {
            biased;
            () = cancellation.cancelled() => return Err(McpError::CancelledBeforeDispatch.into()),
            () = self.cancellation.cancelled() => return Err(McpError::Closed.into()),
            () = tokio::time::sleep_until(deadline) => return Err(McpError::DeadlineBeforeDispatch.into()),
            result = broker(call) => result?,
        }

        let effect_id = call.effect_id;
        let call_id = call.call.id();
        let request =
            CallToolRequestParams::new(call.call.name().to_owned()).with_arguments(arguments);
        let response = tokio::select! {
            biased;
            () = cancellation.cancelled() => return Err(InvocationError::Uncertain { effect_id, reason: "cancelled after dispatch".into() }),
            () = self.cancellation.cancelled() => return Err(InvocationError::Uncertain { effect_id, reason: "session closed after dispatch".into() }),
            () = tokio::time::sleep_until(deadline) => return Err(InvocationError::Uncertain { effect_id, reason: "deadline elapsed after dispatch".into() }),
            result = service.call_tool_once(request) => result.map_err(|error| InvocationError::Uncertain { effect_id, reason: error.to_string() })?,
        };
        let rmcp::model::CallToolResponse::Complete(response) = response else {
            return Err(InvocationError::Uncertain {
                effect_id,
                reason: "server returned a non-final tool response".into(),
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
        Ok(ToolResult::new(call_id, effect_id, outcome))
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
            .map_err(|error| McpError::Connection(error.to_string()))
    }
}

async fn initialize<T, E>(
    transport: T,
    cancellation: CancellationToken,
) -> Result<Service, McpError>
where
    T: rmcp::transport::IntoTransport<RoleClient, E, TransportAdapterIdentity> + Send + 'static,
    E: std::error::Error + Send + Sync + 'static,
{
    let lifecycle = ClientLifecycleMode::Auto {
        preferred_versions: vec![ProtocolVersion::LATEST],
        legacy_version: Some(ProtocolVersion::LATEST_WITH_INITIALIZE),
    };
    tokio::select! {
        () = cancellation.cancelled() => Err(McpError::Closed),
        result = ().serve_with_lifecycle(transport, lifecycle) => {
            result.map_err(|error| McpError::Connection(error.to_string()))
        }
    }
}

fn to_tool_schema(tool: RemoteTool) -> Result<ToolSchema, McpError> {
    let schema = serde_json::to_value(tool.input_schema)
        .map_err(|error| McpError::Discovery(error.to_string()))?;
    let bytes =
        serde_json::to_vec(&schema).map_err(|error| McpError::Discovery(error.to_string()))?;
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
    use std::fs;

    use hull_core::{ContentHash, ProjectId};

    use super::SessionKey;

    fn auth_scope(label: &str) -> ContentHash {
        ContentHash::sha256(label.as_bytes())
    }

    #[test]
    fn sessions_are_isolated_by_project_root_and_auth_scope() {
        let root = std::env::temp_dir().join(format!("hull-mcp-root-{}", ProjectId::new()));
        let other_root = root.with_extension("other");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&other_root).unwrap();
        let project = ProjectId::new();
        let base = SessionKey::new(project, &root, auth_scope("credential-a")).unwrap();

        assert_ne!(
            base,
            SessionKey::new(ProjectId::new(), &root, auth_scope("credential-a")).unwrap()
        );
        assert_ne!(
            base,
            SessionKey::new(project, &other_root, auth_scope("credential-a")).unwrap()
        );
        assert_ne!(
            base,
            SessionKey::new(project, &root, auth_scope("credential-b")).unwrap()
        );

        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(other_root).unwrap();
    }

    #[test]
    fn session_key_debug_does_not_expose_auth_scope() {
        let root = std::env::temp_dir();
        let marker = "do-not-log-this-profile-id";
        let key = SessionKey::new(ProjectId::new(), root, auth_scope(marker)).unwrap();

        assert!(!format!("{key:?}").contains(marker));
    }
}
