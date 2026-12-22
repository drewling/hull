use std::{collections::HashSet, path::Path, sync::Arc};

use crate::HostMcpTestFailure;
use hull_core::{ContentHash, ProjectId};
use hull_mcp::{HttpHeaders, McpSession, McpToolCatalog, SessionKey, StdioServer};
use tokio_util::sync::CancellationToken;

/// Transport configuration for one Runtime-owned MCP session.
///
/// HTTP header values and stdio environment values are deliberately not formatted or logged.
pub enum McpTransportConfig {
    Stdio(StdioServer),
    StreamableHttp {
        endpoint: String,
        headers: HttpHeaders,
    },
}

/// Project-scoped MCP server configuration consumed by `Runtime::open_with_mcp_servers`.
///
/// The Runtime owns the resulting session and never returns its handle to the caller.
pub struct McpServerRegistration {
    pub(crate) key: SessionKey,
    pub(crate) transport: McpTransportConfig,
    /// Tool name patterns from the server's `tools` config; empty offers every tool.
    pub(crate) tools: Vec<String>,
}

impl McpServerRegistration {
    /// Register an app-wide stdio server.
    #[must_use]
    pub fn host_stdio(server: &str, revision: ContentHash, config: StdioServer) -> Self {
        Self {
            key: SessionKey::host(server, revision),
            transport: McpTransportConfig::Stdio(config),
            tools: Vec::new(),
        }
    }

    /// Register an app-wide Streamable HTTP server.
    #[must_use]
    pub fn host_http(
        server: &str,
        revision: ContentHash,
        endpoint: String,
        headers: HttpHeaders,
    ) -> Self {
        Self {
            key: SessionKey::host(server, revision),
            transport: McpTransportConfig::StreamableHttp { endpoint, headers },
            tools: Vec::new(),
        }
    }

    /// Register a stdio server declared as `server` by the config at `config_revision`.
    #[must_use]
    pub fn stdio(
        project: ProjectId,
        server: &str,
        config_revision: ContentHash,
        config: StdioServer,
    ) -> Self {
        Self {
            key: SessionKey::new(project, server, config_revision),
            transport: McpTransportConfig::Stdio(config),
            tools: Vec::new(),
        }
    }

    /// Register a Streamable HTTP server declared as `server` by the config at `config_revision`.
    #[must_use]
    pub fn streamable_http(
        project: ProjectId,
        server: &str,
        config_revision: ContentHash,
        endpoint: String,
        headers: HttpHeaders,
    ) -> Self {
        Self {
            key: SessionKey::new(project, server, config_revision),
            transport: McpTransportConfig::StreamableHttp { endpoint, headers },
            tools: Vec::new(),
        }
    }
}

impl McpServerRegistration {
    pub(crate) fn with_tools(mut self, tools: Vec<String>) -> Self {
        self.tools = tools;
        self
    }
}

pub(crate) fn matches_name(pattern: &str, name: &str) -> bool {
    pattern
        .strip_suffix('*')
        .map_or(pattern == name, |prefix| name.starts_with(prefix))
}

/// `name` passes when it matches an include pattern (or there are none) and no `!` pattern.
/// A trailing `*` matches a prefix.
fn offers(patterns: &[String], name: &str) -> bool {
    let matches = |pattern: &str| matches_name(pattern, name);
    let (excluded, included): (Vec<_>, Vec<_>) = patterns
        .iter()
        .partition(|pattern| pattern.starts_with('!'));
    (included.is_empty() || included.iter().any(|pattern| matches(pattern)))
        && !excluded.iter().any(|pattern| matches(&pattern[1..]))
}

/// Failure reason of an HTTP server that answered 401 and can be fixed by signing in.
pub(crate) const SIGN_IN_NEEDED: &str = "Sign in needed";

impl HostMcpTestFailure {
    /// The redacted reason recorded for a server that failed to register.
    pub(crate) fn reason(&self) -> &'static str {
        match self {
            Self::NeedsSignIn => SIGN_IN_NEEDED,
            Self::CommandNotFound(_) => "MCP server command was not found.",
            Self::InvalidConfig => "MCP server configuration is invalid.",
            Self::TimedOut => "MCP server did not answer in time.",
            Self::CouldNotConnect => "MCP server could not connect.",
            Self::NoValidTools => "MCP server could not list valid tools.",
        }
    }
}

/// How long one server gets to start, initialize and list its tools, so a server that never
/// answers cannot hold up every MCP change and listing.
const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

#[cfg(target_os = "macos")]
impl crate::Runtime {
    pub(crate) async fn desktop_worker<'a>(
        &self,
        active: &'a crate::ActiveRun,
        session: &McpSession,
        server: &StdioServer,
    ) -> Result<&'a crate::project_mcp_config::DesktopWorker, std::io::Error> {
        let cell = if session.key().server() == "browser-use" {
            &active.browser_worker
        } else {
            &active.desktop_worker
        };
        cell.get_or_try_init(|| async {
            let environment = self
                .inner
                .shell_environment
                .current()
                .ok_or_else(|| std::io::Error::other("Shell environment unavailable"))?;
            // The cursor's label names the seat that is acting.
            let mut server = server.clone();
            let seat = if active.owner == self.hull_seat_id() {
                "Hull".to_owned()
            } else {
                self.seat_display_name(active.owner).await
            };
            server
                .environment
                .push(("HULL_SEAT_NAME".into(), seat.into()));
            tokio::time::timeout(
                CONNECT_TIMEOUT,
                crate::project_mcp_config::start_desktop_worker(
                    session.key().clone(),
                    server,
                    &environment.values,
                    active.cancellation.child_token(),
                ),
            )
            .await?
        })
        .await
    }
}

/// A configured server that could not be used. Reasons never include credentials.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpServerFailure {
    pub server: String,
    pub reason: String,
}

/// A connected server and the tools it listed.
pub(crate) struct ConnectedMcpServer {
    pub(crate) session: Arc<McpSession>,
    pub(crate) catalog: McpToolCatalog,
}

pub(crate) async fn connect_mcp_servers(
    registrations: Vec<McpServerRegistration>,
    shell_environment: Option<&crate::ShellEnvironment>,
    auth_directory: Option<&Path>,
    cancellation: CancellationToken,
) -> (
    Vec<ConnectedMcpServer>,
    Vec<(Option<hull_core::ProjectId>, McpServerFailure)>,
) {
    // Connect together so each silent server costs one timeout, not one after another.
    let mut seen = HashSet::new();
    let attempts = registrations.into_iter().map(|registration| {
        let server = registration.key.server().to_owned();
        let project = registration.key.project();
        let fresh = seen.insert(registration.key.clone());
        let cancellation = cancellation.clone();
        async move {
            let result = if fresh {
                connect_with_timeout(
                    registration,
                    shell_environment,
                    auth_directory,
                    cancellation,
                )
                .await
            } else {
                Err(HostMcpTestFailure::CouldNotConnect)
            };
            (server, project, result)
        }
    });
    let mut connected = Vec::new();
    let mut failures = Vec::new();
    for (server, project, result) in futures_util::future::join_all(attempts).await {
        match result {
            Ok(entry) => connected.push(entry),
            Err(reason) => failures.push((
                project,
                McpServerFailure {
                    server,
                    reason: reason.reason().into(),
                },
            )),
        }
    }
    (connected, failures)
}

pub(crate) async fn connect_with_timeout(
    registration: McpServerRegistration,
    shell_environment: Option<&crate::ShellEnvironment>,
    auth_directory: Option<&Path>,
    cancellation: CancellationToken,
) -> Result<ConnectedMcpServer, HostMcpTestFailure> {
    // ponytail: a timeout drops the session unclosed; RMCP kills a dropped stdio child.
    tokio::time::timeout(
        CONNECT_TIMEOUT,
        connect_one(
            registration,
            shell_environment,
            auth_directory,
            cancellation,
        ),
    )
    .await
    .unwrap_or(Err(HostMcpTestFailure::TimedOut))
}

async fn connect_one(
    mut registration: McpServerRegistration,
    shell_environment: Option<&crate::ShellEnvironment>,
    auth_directory: Option<&Path>,
    cancellation: CancellationToken,
) -> Result<ConnectedMcpServer, HostMcpTestFailure> {
    let patterns = std::mem::take(&mut registration.tools);
    let session = match registration.transport {
        McpTransportConfig::Stdio(server) => {
            let command = server.program.to_string_lossy().into_owned();
            let environment = &shell_environment
                .ok_or(HostMcpTestFailure::CouldNotConnect)?
                .values;
            let mut server = server;
            let worker =
                crate::project_mcp_config::desktop_worker_config(&registration.key, &mut server);
            McpSession::connect_stdio(registration.key, server, environment, worker, cancellation)
                .await
                .map_err(|error| {
                    if error.missing_executable() {
                        HostMcpTestFailure::CommandNotFound(command)
                    } else {
                        HostMcpTestFailure::CouldNotConnect
                    }
                })?
        }
        McpTransportConfig::StreamableHttp { endpoint, headers } => McpSession::connect_http(
            registration.key,
            endpoint,
            headers,
            auth_directory,
            cancellation,
        )
        .await
        .map_err(|error| {
            if error.needs_sign_in() {
                HostMcpTestFailure::NeedsSignIn
            } else {
                HostMcpTestFailure::CouldNotConnect
            }
        })?,
    };
    let session = Arc::new(session);
    if let Ok(mut catalog) = session.discover_tools().await {
        catalog.tools.retain(|tool| offers(&patterns, &tool.name));
        if catalog.tools.iter().all(|schema| {
            !schema.name.trim().is_empty() && schema.version > 0 && schema.schema.is_object()
        }) {
            return Ok(ConnectedMcpServer { session, catalog });
        }
    }
    close_logged(std::slice::from_ref(&session)).await;
    Err(HostMcpTestFailure::NoValidTools)
}

/// Close sessions during cleanup, where the caller already has a more important error.
pub(crate) async fn close_logged(sessions: &[Arc<McpSession>]) {
    if let Err(error) = crate::close_mcp_sessions(sessions).await {
        tracing::warn!(%error, "closing MCP sessions failed");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn tool_patterns_include_exclude_and_match_prefixes() {
        let browser = ["browser_*".to_owned(), "get_browser_state".to_owned()];
        let computer = ["!browser_*".to_owned(), "!get_browser_state".to_owned()];
        for (name, in_browser) in [
            ("browser_click", true),
            ("get_browser_state", true),
            ("click", false),
        ] {
            assert_eq!(super::offers(&browser, name), in_browser, "{name}");
            assert_eq!(super::offers(&computer, name), !in_browser, "{name}");
        }
        assert!(super::offers(&[], "anything"));
    }
}
