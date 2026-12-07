use std::collections::BTreeMap;

/// Safe metadata from the last recorded host MCP observation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostMcpSummary {
    pub name: String,
    pub transport: HostMcpTransport,
    pub enabled: bool,
    /// Bundled by Hull and represented in `mcp.json` only by an optional enabled switch.
    pub built_in: bool,
    pub status: HostMcpRecordedStatus,
    pub revision: String,
    pub fields: HostMcpFieldPresence,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HostMcpFieldPresence {
    pub command: bool,
    pub args: bool,
    pub cwd: bool,
    pub endpoint: bool,
    pub env: bool,
    pub headers: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostMcpTransport {
    Stdio,
    Http,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostMcpRecordedStatus {
    NotObserved,
    Registered,
    Skipped,
    NeedsSignIn,
}

/// Outcome of connecting to a host server once to see its tools.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HostMcpTestResult {
    /// The server connected; these are the tools seats get, sorted.
    Connected(Vec<String>),
    Failed(HostMcpTestFailure),
}

/// Why a server could not be used, limited to what a user can act on. Never carries
/// arguments, environment values or other configuration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HostMcpTestFailure {
    NeedsSignIn,
    /// The configured program does not exist.
    CommandNotFound(String),
    InvalidConfig,
    TimedOut,
    CouldNotConnect,
    NoValidTools,
}

/// Write-only field update. Values may contain credentials and must not be logged.
#[derive(Clone, Eq, PartialEq)]
pub enum McpFieldChange<T> {
    Preserve,
    Clear,
    Replace(T),
}

/// Explicit updates to a host server. Sensitive values are never returned by reads.
#[derive(Clone, Eq, PartialEq)]
pub struct HostMcpEdit {
    pub transport: HostMcpTransport,
    pub command: McpFieldChange<String>,
    pub args: McpFieldChange<Vec<String>>,
    pub cwd: McpFieldChange<String>,
    pub endpoint: McpFieldChange<String>,
    pub env: McpFieldChange<BTreeMap<String, String>>,
    pub headers: McpFieldChange<BTreeMap<String, String>>,
    pub enabled: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostMcpImportPreview {
    pub token: String,
    pub entries: Vec<HostMcpImportEntry>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostMcpImportEntry {
    pub name: String,
    pub transport: HostMcpTransport,
    pub classification: HostMcpImportClassification,
    pub cwd_display: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostMcpImportClassification {
    New,
    Identical,
    Conflict,
    Invalid,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostMcpImportDecision {
    pub source_name: String,
    pub action: HostMcpImportAction,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HostMcpImportAction {
    Skip,
    Import,
    Rename(String),
    Replace,
}
