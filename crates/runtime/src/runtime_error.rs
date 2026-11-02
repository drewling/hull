use hull_providers::ProviderError;
use hull_store::StoreError;
use thiserror::Error;

/// Typed filesystem cause for project instruction loading with safe ordinary formatting.
pub struct ContextSourceCause(std::io::Error);

impl ContextSourceCause {
    pub(crate) fn new(source: std::io::Error) -> Self {
        Self(source)
    }
}

impl std::fmt::Debug for ContextSourceCause {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ContextSourceCause([REDACTED])")
    }
}

impl std::fmt::Display for ContextSourceCause {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("project instruction filesystem cause ([REDACTED])")
    }
}

impl std::error::Error for ContextSourceCause {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

/// Runtime facade errors intentionally avoid provider wire detail, request content, and credentials.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum RuntimeError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("provider operation failed: {0}")]
    Provider(#[from] ProviderError),
    #[error("this blocked run requires an explicit safe continuation admission")]
    BlockedRunRequiresSafeResume,
    #[error("provider dispatch certainty could not be persisted before dispatch")]
    DispatchCertaintyPersistFailed(#[source] Box<RuntimeError>),
    #[error("saved work plan could not be read before provider dispatch")]
    SavedPlanRefreshFailed(#[source] Box<RuntimeError>),
    #[error("provider route preflight failed: {0}")]
    ProviderRoutePreflight(#[source] ProviderError),
    #[error("runtime is shutting down")]
    ShuttingDown,
    #[error("run is not active in this Runtime")]
    RunNotActive,
    #[error("tool activity is already observed for this run")]
    ToolActivityAlreadyObserved,
    #[error("requested provider route is not configured")]
    UnknownRoute,
    #[error("configured route or adapter does not satisfy required capabilities")]
    UnsupportedCapability,
    #[error("provider route settings changed before generation admission")]
    ProviderRouteSettingsChanged,
    #[error("the saved seat model route is unavailable or no longer matches host configuration")]
    SeatModelRouteUnavailable,
    #[error("ordered provider route set is empty, duplicated, or exceeds the attempt bound")]
    InvalidRouteSet,
    #[error("provider proposed a tool call, but no matching tool is registered")]
    ToolsNotSupported,
    #[error("provider proposed a tool call during text-only generation")]
    TextOnlyToolCall,
    #[error("provider stream ended without a Completed event")]
    IncompleteStream,
    #[error("the previously admitted run failed")]
    PreviousRunFailed,
    #[error("the previously admitted run has an uncertain outcome")]
    PreviousRunUncertain,
    #[error("project startup has unresolved durable work and requires reconciliation")]
    StartupReconciliationRequired,
    #[error("tool registration is invalid or duplicated")]
    InvalidToolRegistration,
    #[error("MCP server registration or discovery failed")]
    McpSetup,
    #[error("MCP session counts are unavailable")]
    McpSessionCountsUnavailable,
    #[error("provider usage snapshot is unavailable")]
    ProviderUsageUnavailable,
    #[error("MCP session shutdown failed")]
    McpShutdown,
    #[error("MCP invocation was rejected before dispatch")]
    McpCallRejected,
    #[error("provider requested a tool that is not registered")]
    UnknownTool,
    #[error("tool call arguments do not match the registered schema")]
    InvalidToolArguments,
    #[error("configured pre-dispatch hook failed; the provider or tool was not dispatched")]
    HookFailed,
    #[error("provider exceeded the Runtime tool-round limit")]
    ToolRoundLimit,
    #[error("context cannot fit within the selected model's input budget after compaction")]
    ContextWindowExceeded,
    #[error("context compaction is unavailable for this provider request")]
    ContextCompactionUnavailable,
    #[error("stored conversation checkpoint could not be verified")]
    ContextCheckpointUnavailable,
    #[error("stored conversation checkpoint could not be verified")]
    ContextCheckpointUnavailableCause(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error(
        "stored conversation checkpoint lineage requires recovery; generation was not dispatched"
    )]
    ContextCheckpointRecoveryRequired,
    #[error("project instructions could not be read from the registered project root")]
    ContextSourceUnavailable,
    #[error("project instructions could not be read from the registered project root")]
    ContextSourceUnavailableCause(#[source] ContextSourceCause),
    #[error("the requested project seat is unavailable for prompt inspection")]
    PromptContextSeatUnavailable,
    #[error("instruction source must be a regular file no larger than 1048576 bytes: {0:?}")]
    PromptInstructionSourceLimit(std::path::PathBuf),
    #[error("seat turn limit must be greater than zero")]
    InvalidSeatTurnLimit,
    #[error("tool execution outcome is uncertain and requires reconciliation")]
    EffectOutcomeUncertain,
    #[error("provider stream output could not be durably written")]
    ArtifactWrite,
    #[error("provider stream output could not be durably written")]
    ArtifactWriteCause(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("committed transcript history could not be read or verified")]
    TranscriptRead,
    #[error("committed transcript history could not be read or verified")]
    TranscriptReadCause(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("blocking Store worker failed")]
    StoreWorkerFailed,
    #[error("blocking Store worker failed")]
    StoreWorkerFailedCause(#[source] tokio::task::JoinError),
    #[error("blocking command discovery worker failed")]
    CommandDiscoveryWorkerFailedCause(#[source] tokio::task::JoinError),
    #[error("Generate command payload could not be encoded")]
    CommandPayloadEncoding,
    #[error("Generate command payload could not be encoded")]
    CommandPayloadEncodingCause(#[source] serde_json::Error),
    #[error("provisional event subscribers lagged behind the bounded stream")]
    SubscriberLagged,
    #[error("decision read context must contain 1 to 100 authorized projects")]
    InvalidDecisionReadContext,
    #[error("project root must resolve to an existing directory")]
    InvalidProjectRoot,
    #[error("command is not a project-list mutation")]
    InvalidProjectCommand,
    #[error("project file undo failed: {0}")]
    ProjectUndoFailed(String),
    #[error("terminal operation was rejected")]
    TerminalRejected,
    #[error("task execution input artifact is invalid or unsupported")]
    InvalidWorkExecutionInput,
    #[error("task execution input predates retry-option pinning and cannot be retried safely")]
    TaskRetryOptionsUnavailable,
    #[error("user-model import selection is invalid: {0}")]
    UserModelImport(#[source] crate::ImportParseError),
    #[error("user-model input or scope is invalid")]
    InvalidUserModelInput,
    #[error("user-model rewrite is unavailable for this provider route or policy")]
    UserModelRewriteUnavailable,
    #[error("user-model rewrite input exceeds the bounded evidence or token limit")]
    UserModelRewriteLimitExceeded,
    #[error("user-model rewrite output is invalid or does not match its evidence")]
    InvalidUserModelRewriteOutput,
    #[error("user-model state or source permissions changed during rewrite")]
    UserModelRewriteStale,
    #[error("seat message must be a non-empty user text message")]
    InvalidSeatMessage,
}

impl RuntimeError {
    /// Returns whether this error means the target project is archived.
    ///
    /// This lets callers present a recovery action without depending on Store internals.
    #[must_use]
    pub fn is_project_archived(&self) -> bool {
        matches!(self, Self::Store(StoreError::ProjectArchived))
    }

    /// Returns whether Store rejected an optimistic revision update as stale.
    #[must_use]
    pub fn is_revision_conflict(&self) -> bool {
        matches!(self, Self::Store(StoreError::RevisionConflict))
    }
}
