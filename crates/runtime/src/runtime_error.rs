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

/// Definitive answer rejections that permit a new command rather than retrying the old one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnswerRejection {
    QuestionChanged,
    QuestionUnavailable,
    NotAuthorized,
    BlockerChanged,
    InvalidAnswer,
}

/// Persistence failure categories exposed by the Runtime facade.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RuntimeStoreErrorKind {
    OwnerBusy,
    WakeNotEligible,
    WorkBlocked,
    CoordinatorBusy,
    ProjectNotFound,
    SeatNotFound,
    WorkNotFound,
    InvalidContinuationCursor,
    RevisionConflict,
    ProjectArchived,
    ProjectRootInUse,
    ProjectFolderNameTaken,
    InvalidTransition,
    LimitExceeded,
    WorkNotAuthorized,
    WorkEvidenceMismatch,
    TodoNotAuthorized,
    DecisionNotFound,
    CommandPayloadConflict,
    Database,
    Filesystem,
    Serialization,
    Other,
}

/// A persistence failure. Callers use Runtime classifications for recovery rather than Store variants.
#[derive(Debug, Error)]
#[error(transparent)]
pub struct RuntimeStoreFailure(pub(crate) StoreError);

impl RuntimeStoreFailure {
    /// Classifies the direct failure only. Returns `Other` for wrapped failures.
    #[must_use]
    pub fn direct_kind(&self) -> RuntimeStoreErrorKind {
        match self.0 {
            StoreError::Run(hull_store::RunErrorKind::OwnerBusy) => {
                RuntimeStoreErrorKind::OwnerBusy
            }
            StoreError::Run(hull_store::RunErrorKind::WakeNotEligible) => {
                RuntimeStoreErrorKind::WakeNotEligible
            }
            StoreError::Work(hull_store::WorkErrorKind::Blocked) => {
                RuntimeStoreErrorKind::WorkBlocked
            }
            StoreError::Open(hull_store::StoreOpenError::CoordinatorAlreadyRunning) => {
                RuntimeStoreErrorKind::CoordinatorBusy
            }
            StoreError::Project(hull_store::ProjectErrorKind::NotFound) => {
                RuntimeStoreErrorKind::ProjectNotFound
            }
            StoreError::Team(hull_store::TeamErrorKind::SeatNotFound) => {
                RuntimeStoreErrorKind::SeatNotFound
            }
            StoreError::Work(hull_store::WorkErrorKind::NotFound) => {
                RuntimeStoreErrorKind::WorkNotFound
            }
            StoreError::Read(hull_store::ReadErrorKind::InvalidCursor) => {
                RuntimeStoreErrorKind::InvalidContinuationCursor
            }
            StoreError::Command(hull_store::CommandErrorKind::RevisionConflict) => {
                RuntimeStoreErrorKind::RevisionConflict
            }
            StoreError::Project(hull_store::ProjectErrorKind::Archived) => {
                RuntimeStoreErrorKind::ProjectArchived
            }
            StoreError::Project(hull_store::ProjectErrorKind::RootInUse) => {
                RuntimeStoreErrorKind::ProjectRootInUse
            }
            StoreError::Project(hull_store::ProjectErrorKind::FolderNameTaken) => {
                RuntimeStoreErrorKind::ProjectFolderNameTaken
            }
            StoreError::Run(hull_store::RunErrorKind::InvalidTransition) => {
                RuntimeStoreErrorKind::InvalidTransition
            }
            StoreError::Read(hull_store::ReadErrorKind::LimitExceeded) => {
                RuntimeStoreErrorKind::LimitExceeded
            }
            StoreError::Work(hull_store::WorkErrorKind::NotAuthorized) => {
                RuntimeStoreErrorKind::WorkNotAuthorized
            }
            StoreError::Work(hull_store::WorkErrorKind::EvidenceMismatch) => {
                RuntimeStoreErrorKind::WorkEvidenceMismatch
            }
            StoreError::Todo(hull_store::TodoErrorKind::NotAuthorized) => {
                RuntimeStoreErrorKind::TodoNotAuthorized
            }
            StoreError::Decision(hull_store::DecisionErrorKind::NotFound) => {
                RuntimeStoreErrorKind::DecisionNotFound
            }
            StoreError::Command(hull_store::CommandErrorKind::PayloadConflict) => {
                RuntimeStoreErrorKind::CommandPayloadConflict
            }
            StoreError::Persistence(hull_store::PersistenceError::Sqlite(_)) => {
                RuntimeStoreErrorKind::Database
            }
            StoreError::Persistence(hull_store::PersistenceError::Io(_)) => {
                RuntimeStoreErrorKind::Filesystem
            }
            StoreError::Persistence(hull_store::PersistenceError::Serialization(_)) => {
                RuntimeStoreErrorKind::Serialization
            }
            _ => RuntimeStoreErrorKind::Other,
        }
    }
}

impl RuntimeError {
    pub(crate) fn from_store(error: StoreError) -> Self {
        Self::Store(RuntimeStoreFailure(error))
    }
}

/// Runtime facade errors intentionally avoid provider wire detail, request content, and credentials.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum RuntimeError {
    #[error(transparent)]
    Store(RuntimeStoreFailure),
    #[error("provider operation failed: {0}")]
    Provider(#[from] ProviderError),
    #[error("provider route preflight failed: {0}")]
    ProviderRoutePreflight(#[source] ProviderError),
    #[error("runtime is shutting down")]
    ShuttingDown,
    #[error(
        "Some finished background command results could not be saved before Hull closed. They are unavailable after shutdown."
    )]
    ShellCompletionPersistenceLost,
    #[error("delegated work stopped before it could reply")]
    DelegationStopped,
    #[error("a teammate is waiting for your answer in the Inbox")]
    DelegationQuestion,
    #[error("run is not active in this Runtime")]
    RunNotActive,
    #[error("queued message was added to the current run")]
    RunSteered,
    #[error("tool activity is already observed for this run")]
    ToolActivityAlreadyObserved,
    #[error("live output is already observed for this run")]
    RunOutputAlreadyObserved,
    #[error("requested provider route is not configured")]
    UnknownRoute,
    #[error("the saved seat model route is unavailable")]
    SeatModelRouteUnavailable,
    #[error("Couldn't check your providers. Open Settings > Providers.")]
    ProviderConfigurationUnavailable,
    #[error("ordered provider route set is empty, duplicated, or exceeds the attempt bound")]
    InvalidRouteSet,
    #[error("provider proposed a tool call during text-only generation")]
    TextOnlyToolCall,
    #[error("Prompt blocked by configured hook: {0}")]
    PromptBlocked(String),
    #[error(
        "The model finished without an answer, so the work is still open. Try again or choose another model."
    )]
    EmptyResponse,
    #[error("An attached file is missing, changed or unreadable. Attach it again.")]
    AttachmentUnavailable,
    #[error(
        "Attachments are too large for {model}: {names}. Remove one or more files, then try again."
    )]
    AttachmentsTooLarge { model: String, names: String },
    #[error("{model} takes only text. Choose a model that can see images, then try again.")]
    ImagesUnsupported { model: String },
    #[error(
        "Hull couldn't prepare an image in this chat for {model} ({reason}). Choose a model from another provider, or rewind to before the image, then try again."
    )]
    ImagePreparation { model: String, reason: String },
    #[error("tool registration is invalid or duplicated")]
    InvalidToolRegistration,
    #[error("provider usage snapshot is unavailable")]
    ProviderUsageUnavailable,
    #[error("MCP session shutdown failed")]
    McpShutdown,
    #[error(
        "MCP settings were saved, but the server state could not be refreshed. Restart Hull before making further MCP changes."
    )]
    McpSavedRefreshFailed,
    #[error("MCP sign-in did not complete.")]
    McpSignInFailed,
    #[error("MCP settings changed. Refresh the list and review your changes.")]
    McpRegistryChanged,
    #[error("MCP invocation was rejected before dispatch")]
    McpCallRejected,
    #[error("provider requested a tool that is not registered")]
    UnknownTool,
    #[error("tool call arguments do not match the registered schema")]
    InvalidToolArguments,
    #[error("configured pre-dispatch hook failed ({0}); the provider or tool was not dispatched")]
    HookFailed(String),
    #[error(
        "Instruction files alone use {estimate}{tokens} tokens, over the model’s {budget}-token input budget. Shorten {files}."
    )]
    InstructionsExceedBudget {
        files: String,
        budget: u32,
        tokens: u32,
        estimate: &'static str,
    },
    #[error("Instructions are too long for this provider. Shorten {files}.")]
    SystemInstructionsExceedLimit { files: String },
    #[error("context cannot fit within the selected model's input budget after compaction")]
    ContextWindowExceeded,
    #[error(
        "the prompt is {prompt_tokens} tokens and the selected model's input budget is {budget_tokens} after compaction"
    )]
    PromptExceedsBudget {
        prompt_tokens: u32,
        budget_tokens: u32,
    },
    #[error("context compaction is unavailable for this provider request")]
    ContextCompactionUnavailable,
    #[error("Nothing to compact yet.")]
    NothingToCompact,
    #[error("provider output exceeded the permitted byte limit")]
    ProviderOutputLimitExceeded,
    #[error("Wait for the run to finish, then clear")]
    ContextClearWhileRunActive,
    #[error("Wait for the run to finish, then rewind")]
    RewindWhileRunActive,
    #[error("project instructions could not be read from the registered project root")]
    ContextSourceUnavailable,
    #[error("project instructions could not be read from the registered project root")]
    ContextSourceUnavailableCause(#[source] ContextSourceCause),
    #[error("the requested project seat is unavailable for prompt inspection")]
    PromptContextSeatUnavailable,
    #[error("instruction source must be a regular file: {0:?}")]
    PromptInstructionSourceNotFile(std::path::PathBuf),
    #[error("{} is over Hull's 1 MiB instruction limit. Shorten it, then try again.", .0.display())]
    PromptInstructionSourceTooLarge(std::path::PathBuf),
    #[error("Hull instructions changed since you opened them. Reload and try again.")]
    HullInstructionsChanged,
    #[error("Hull instructions are longer than 1 MiB. Shorten them.")]
    HullInstructionsTooLarge,
    #[error("could not read or write Hull instructions")]
    HullInstructionsIo(#[source] std::io::Error),
    #[error("File exceeds 32 MiB. Choose a smaller file.")]
    FileTooLarge,
    #[error("could not read file: {0}")]
    UserFileRead(#[source] std::io::Error),
    #[error("provider stream output could not be durably written")]
    ArtifactWrite,
    #[error("provider stream output could not be durably written")]
    ArtifactWriteCause(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("work evidence could not be read or authenticated")]
    WorkEvidenceArtifactRead,
    #[error("blocking Store worker failed")]
    StoreWorkerFailed,
    #[error("blocking Store worker could not be admitted")]
    StoreWorkerAdmissionFailed,
    #[error("blocking Store worker failed")]
    StoreWorkerFailedCause(#[source] tokio::task::JoinError),
    #[error("blocking command discovery worker failed")]
    CommandDiscoveryWorkerFailedCause(#[source] tokio::task::JoinError),
    #[error("login shell environment unavailable: {0}")]
    LoginShellEnvironment(&'static str),
    #[error("command could not be expanded: {0}")]
    CommandExpansion(#[source] crate::commands::CommandError),
    #[error("Generate command payload could not be encoded")]
    CommandPayloadEncoding,
    #[error("decision read context must contain 1 to 100 authorized projects")]
    InvalidDecisionReadContext,
    #[error("project root must resolve to an existing directory")]
    InvalidProjectRoot,
    #[error("Project folder changed or is unavailable. Reopen it before trying again.")]
    ProjectRootChanged,
    #[error("command is not a project-list mutation")]
    InvalidProjectCommand,
    #[error("chat history query is invalid: {0}")]
    InvalidChatHistoryQuery(String),
    #[error("task input is missing or does not match its message")]
    InvalidWorkExecutionInput,
    #[error("user-model rewrite has no eligible evidence or another rewrite is already active")]
    UserModelRewriteUnavailable,
    #[error("user-model rewrite output is invalid or does not match its evidence")]
    InvalidUserModelRewriteOutput,
    #[error("seat message must be a non-empty user text message")]
    InvalidSeatMessage,
    #[error("Enter a variable name and a nonempty value.")]
    InvalidProjectSecret,
    #[error("Project secrets are unavailable. Unlock your login Keychain and try again.")]
    ProjectSecretsUnavailable,
    #[error(
        "The project was not deleted because its saved environment could not be restored. Unlock your login Keychain before trying again."
    )]
    ProjectSecretRestoreFailed,
    #[error("Skills management configuration could not be read or written")]
    SkillConfigurationIo(#[source] std::io::Error),
    #[error("Skills management configuration is invalid or unsafe")]
    SkillConfigurationInvalid,
    #[error("Skills management configuration exceeded 1 MiB; no changes were made")]
    SkillConfigurationTooLarge,
    #[error("this skills folder is already registered in the selected scope: {0}")]
    SkillSourceConflict(std::path::PathBuf),
    #[error("the custom skill source is unavailable or unsafe")]
    SkillSourceUnavailable,
    #[error("the selected skill source is not registered")]
    SkillSourceNotFound,
    #[error("the skill definition is stale, moved, changed, or contains a symlink: {0}")]
    SkillDefinitionChanged(std::path::PathBuf),
    #[error("the requested skill definition cannot be changed")]
    SkillDefinitionUnavailable,
    #[error("the exact skill file could not be changed")]
    SkillDefinitionIo(#[source] std::io::Error),
    #[error("This isn’t a Hull setup file, or a newer Hull made it.")]
    SetupFileInvalid,
    #[error("Couldn’t read or write the setup file: {0}")]
    SetupFileIo(#[source] std::io::Error),
    #[error("{} isn’t valid. Fix it, then try again.", .0.display())]
    SetupConfigurationInvalid(std::path::PathBuf),
}

impl RuntimeError {
    pub(crate) fn is_context_limit(&self) -> bool {
        match self {
            Self::ContextWindowExceeded | Self::PromptExceedsBudget { .. } => true,
            Self::Provider(error) => {
                error.failure_kind() == hull_providers::FailureKind::ContextWindowExceeded
            }
            _ => false,
        }
    }

    /// Classifies Store failures for App control flow and safe diagnostics without matching Store variants.
    /// Control-flow kinds stay direct-only; cursor and diagnostics inspect causes.
    #[must_use]
    pub fn store_error_kind(&self) -> Option<RuntimeStoreErrorKind> {
        let Self::Store(failure @ RuntimeStoreFailure(error)) = self else {
            return None;
        };
        if error.is_kind(&StoreError::Read(hull_store::ReadErrorKind::InvalidCursor))
            || error.is_kind(&StoreError::AwayBriefing(
                hull_store::AwayBriefingErrorKind::ScopeChanged,
            ))
        {
            return Some(RuntimeStoreErrorKind::InvalidContinuationCursor);
        }
        let mut cause = error;
        while let StoreError::Caused { context, .. } = cause {
            cause = context;
        }
        let diagnostic_kind = match cause {
            StoreError::Persistence(hull_store::PersistenceError::Sqlite(_)) => {
                Some(RuntimeStoreErrorKind::Database)
            }
            StoreError::Persistence(hull_store::PersistenceError::Io(_)) => {
                Some(RuntimeStoreErrorKind::Filesystem)
            }
            StoreError::Persistence(hull_store::PersistenceError::Serialization(_)) => {
                Some(RuntimeStoreErrorKind::Serialization)
            }
            _ => None,
        };
        if let Some(kind) = diagnostic_kind {
            return Some(kind);
        }
        Some(failure.direct_kind())
    }

    /// Classifies answer failures known to have occurred before the command committed.
    /// All other failures may have an unknown outcome and must retain the same command for retry.
    #[must_use]
    pub fn answer_rejection(&self) -> Option<AnswerRejection> {
        let Self::Store(RuntimeStoreFailure(error)) = self else {
            return None;
        };
        if error.is_kind(&StoreError::Decision(
            hull_store::DecisionErrorKind::InvalidPayload,
        )) {
            return Some(AnswerRejection::InvalidAnswer);
        }
        match error {
            StoreError::Command(hull_store::CommandErrorKind::RevisionConflict) => {
                Some(AnswerRejection::QuestionChanged)
            }
            StoreError::Decision(hull_store::DecisionErrorKind::NotFound) => {
                Some(AnswerRejection::QuestionUnavailable)
            }
            StoreError::Decision(hull_store::DecisionErrorKind::NotAuthorized) => {
                Some(AnswerRejection::NotAuthorized)
            }
            StoreError::Decision(hull_store::DecisionErrorKind::BlockerChanged) => {
                Some(AnswerRejection::BlockerChanged)
            }
            _ => None,
        }
    }

    /// Returns whether this error means the target project is archived.
    ///
    /// This lets callers present a recovery action without depending on Store internals.
    #[must_use]
    pub fn is_project_archived(&self) -> bool {
        matches!(self, Self::Store(failure) if failure.direct_kind() == RuntimeStoreErrorKind::ProjectArchived)
    }

    /// Returns whether Store rejected an optimistic revision update as stale.
    #[must_use]
    pub fn is_revision_conflict(&self) -> bool {
        matches!(self, Self::Store(failure) if failure.direct_kind() == RuntimeStoreErrorKind::RevisionConflict)
    }
}
