use hull_core::{ContentHash, ProjectId};
use hull_mcp::{SessionKey, StdioServer, TransportIdentity};

/// A connection registration failed before the Runtime could admit any tool calls.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("MCP server registration is invalid")]
pub struct McpRegistrationError;

/// Transport configuration for one Runtime-owned MCP session.
///
/// HTTP bearer values and stdio environment values are deliberately not formatted or logged.
pub enum McpTransportConfig {
    Stdio(StdioServer),
    StreamableHttp {
        endpoint: String,
        bearer_token: Option<String>,
    },
}

/// Project-scoped MCP server configuration consumed by `Runtime::new_with_mcp_servers`.
///
/// The Runtime owns the resulting session and never returns its handle to the caller.
pub struct McpServerRegistration {
    pub(crate) key: SessionKey,
    pub(crate) transport: McpTransportConfig,
}

impl McpServerRegistration {
    /// Register a stdio server with explicit project, root, and auth-profile identities.
    ///
    /// # Errors
    /// Returns [`McpRegistrationError`] when the project root cannot be canonicalized.
    pub fn stdio(
        project: ProjectId,
        root: impl AsRef<std::path::Path>,
        server: StdioServer,
        credential_reference: ContentHash,
        credential_revision: ContentHash,
        authorization_context: ContentHash,
    ) -> Result<Self, McpRegistrationError> {
        let endpoint = TransportIdentity::stdio(&server);
        let key = SessionKey::new(
            project,
            root,
            endpoint,
            credential_reference,
            credential_revision,
            authorization_context,
        )
        .map_err(|_| McpRegistrationError)?;
        Ok(Self {
            key,
            transport: McpTransportConfig::Stdio(server),
        })
    }

    /// Register a Streamable HTTP server with explicit project and auth-profile identities.
    ///
    /// # Errors
    /// Returns [`McpRegistrationError`] when the project root cannot be canonicalized.
    pub fn streamable_http(
        project: ProjectId,
        root: impl AsRef<std::path::Path>,
        endpoint: String,
        bearer_token: Option<String>,
        credential_reference: ContentHash,
        credential_revision: ContentHash,
        authorization_context: ContentHash,
    ) -> Result<Self, McpRegistrationError> {
        let identity = TransportIdentity::streamable_http(&endpoint);
        let key = SessionKey::new(
            project,
            root,
            identity,
            credential_reference,
            credential_revision,
            authorization_context,
        )
        .map_err(|_| McpRegistrationError)?;
        Ok(Self {
            key,
            transport: McpTransportConfig::StreamableHttp {
                endpoint,
                bearer_token,
            },
        })
    }
}
