//! Headless Runtime facade for durable provider generation and brokered tools.
//!
//! The Store is synchronous. Every call is run on Tokio's blocking pool behind a bounded
//! semaphore so `SQLite` never blocks an async executor thread. Provider output is provisional
//! until its artifact and transcript reference are committed.

pub mod auth;
mod auto_seat;
mod bounded_process;
pub mod cli;
mod command_submission;
pub mod commands;
mod context_compaction;
mod delegation;
pub mod diagnostics;
mod generation_activation;
mod generation_admission;
mod generation_payload;
mod generation_setup;
mod hook_runtime;
mod hooks;
pub mod host_config;
pub mod lifecycle;
mod presence;
mod project_active_work;
mod project_apply_patch;
mod project_edit;
mod project_events;
mod project_file_read;
mod project_lead;
mod project_list_dir;
mod project_mcp_config;
mod project_mutation;
mod project_operation;
mod project_search;
mod project_shell;
mod project_undo;
mod provider_connection;
mod provider_error_class;
mod provider_stream;
mod provider_tool_call;
mod provider_usage;
mod routine_scheduler;
mod routine_scheduler_task;
mod routines;
mod runtime_builder;
mod runtime_control;
mod runtime_lifecycle;
mod runtime_read;
mod seat_view;
mod shell;
mod skill_tool;
pub mod skills;
mod startup_reconciliation;
mod team_composition;
pub mod terminal;
mod todo;
mod tool_dispatch;
mod tool_failure_loop;
mod tool_schema;
mod transcript_artifacts;
mod turn_loop;
mod user_model;
#[cfg(target_os = "macos")]
mod voice;
pub mod voice_model_install;
mod web_fetch;
mod web_search;
mod workflows;
pub use auto_seat::eligible_seat_ids;
pub use context_compaction::ContextCheckpointReference;
pub use host_config::{
    ConfiguredRouteSummary, HostMcpConfigError, HostProviderConfigError, HostProviderRouteSettings,
    HostProviderRoutes, OAuthRouteProfile, OpenHostRuntime, OpenHostRuntimeError,
    ProviderRequestDefaults, configured_oauth_profiles, host_provider_routes_path,
    initialize_host_provider_routes, load_host_provider_routes, open_host_runtime,
};
pub use hull_core::{
    AwayIntervalId, AwayPolicy, AwayPolicyRevision, BriefingCursor, BriefingPage, CommandId,
    LearningControls, ModelScope, ModelStateRevision, PodId, PresenceMode, SetPresenceInput,
    UserModelId, WorkExecutionInputPin, WorkExecutionInputV1,
};
pub use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, CredentialRef, Provider,
    ProviderError, ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream,
    Route, RouteCapabilities, RouteId,
};
pub use project_active_work::{
    ActiveWorkSeatFreshness, ProjectActiveWorkItem, ProjectActiveWorkSnapshot,
};
pub use project_events::ProjectEventSubscription;
pub use project_undo::{ProjectUndoConflict, ProjectUndoResult};
pub use provider_connection::{
    ProviderConnectOutcome, ProviderConnectionError, ProviderConnectionOption,
    ProviderRecoveryStatus, ProviderRouteSelectionOutcome,
};
pub use provider_usage::{ProviderUsageSnapshot, ProviderUsageWindow};
pub(crate) use provider_usage::{merge_usage, usage_counts_overflow};
pub use routine_scheduler_task::SchedulerClock;
pub use routines::AuthoredRoutineInput;
pub use routines::RoutineNextRunPreview;
pub(crate) use runtime_lifecycle::RuntimeOperationGuard;
pub use seat_view::{
    ControlLease, DeliverSeatMessageInput, EnsureNativeSeatForStart, SeatControlAcquisition,
    SeatMessageDelivery, SeatMessageExecution, SubmitHeldDeliveryInput, TranscriptContentPage,
    TranscriptMessageBlock,
};
pub use terminal::{
    StartTerminalInput, StopTerminalInput, TerminalCursor, TerminalInputOutcome,
    TerminalOutputChunk, TerminalOutputPage, TerminalSessionInfo, TerminalSize,
};
pub use user_model::{
    BehaviorIngestionProgress, BehaviorPair, ConversationMessage, GenerateDecisionProposalInput,
    ImportAdoptionSelection, ImportCandidate, ImportCandidateState, ImportParseError,
    ImportPreview, ImportSourcePreview, MessageRole, RewriteUserModelInput,
    RewriteUserModelOutcome, TransitionDecisionProposalInput, extract_behavior_pairs,
    is_decision_proposal, parse_import_bytes, preview_selected_files, read_selected_file,
};
#[cfg(target_os = "macos")]
pub use voice::VoiceOperationError;
mod tools;
mod wake_runtime;
pub use hull_store::{
    AdmitScheduledOccurrenceInput, AdmitScheduledOccurrenceOutcome, AdoptImportedEvidenceInput,
    AdvanceDecisionRouteInput, AnswerDecisionInput, CancelDecisionInput, CommitReceipt,
    CorrectUserModelEvidenceInput, CreateDecisionInput, CreateMissionInput, CreatePodInput,
    CreateProjectLeadWorkInput, CreateRoutineInput, CreateSliceInput, CreateWorkInput,
    DecisionHistoryCursor, DecisionHistoryPage, DecisionInboxAfter, DecisionInboxCursor,
    DecisionInboxFilter, DecisionInboxPage, DecisionModelProposalReceipt, DecisionNotification,
    DecisionNotificationEligibility, DecisionNotificationKind, DecisionOutboxCursor,
    DecisionOutboxPage, DeleteRoutineInput, DueWakePage, EditRoutineInput, EnsureNativeSeatReceipt,
    EventPage, EvidenceEpisodePage, EvidencePageCursor, HeldDeliveryCursor, HeldDeliveryInput,
    HeldDeliveryPage, ImportedEvidenceSource, MAX_DUE_WAKE_PAGE_SIZE, ModelSourcePage,
    ModelSourcePageCursor, PendingWorkObligations, PodRecord, ProjectActiveWorkCandidate,
    ProjectActiveWorkPage, ProjectLeadDesignation, ProjectLeadProvision, ProjectLeadState,
    ProjectListItem, ProjectListPage, ProjectMissionSnapshot, ProjectRecord, ProjectRoster,
    ProposalTerminalTransition, RecoveryStart, RemoveModelSourceInput, RenamePodInput,
    ReplaceSeatTodoPlanInput, RetireHeldDeliveryInput, RoutineLastRun, RoutineLastRunState,
    RoutineListItem, RoutineListPage, RoutineSchedulerPage, RunRoutineNowInput,
    RunRoutineNowOutcome, SeatRecord, SeatTurnLimit, SetRoutinePausedInput, SetSeatPodInput, Store,
    StoreError, UserModelSnapshot, WakeFailure, WakeIntent, WorkSnapshot,
};
pub use lifecycle::{WakeBackoffPolicy, WakeRetryDecision, decide_wake_retry};
pub use tools::{
    McpRegistrationError, McpServerRegistration, McpTransportConfig, ProcessLimits, RuntimeTool,
    ToolExecutionContext, ToolFailure, ToolFuture, ToolRegistration, ToolRegistrationError,
};
pub use wake_runtime::{WakeDispatchInput, WakeDispatchOutcome, WakeUnavailableReason};

use hull_core::{
    Actor, ArtifactRef, AttemptId, AttemptRouteSnapshot, AttemptState, ContentBlock, ContentHash,
    DecisionId, EffectId, EventCursor, Message, MessageId, OwnerFence, ProjectId, QueueItemId,
    Role, RunContext, RunId, RunState, Scope, SeatId, SourceRevision, TaskId, TerminalReason,
    Timestamp, TokenUsage, ToolCall, ToolCallId, ToolOutcome, ToolResult, UsageRecord, UsageRoute,
    UsageStatus, WakeId,
};
use hull_mcp::{McpError, McpSession};
use hull_providers::{
    PRICE_CATALOG_REVISION, ProviderEffort, ProviderRateLimitWindow, calculate_usage_cost,
};
#[cfg(test)]
use hull_store::GeneratePayloadHashV1;
#[cfg(test)]
use hull_store::{HumanControlLease, SeatLifecycleState};
use hull_store::{SnapshotWithCursor, StartupSnapshot, WakeClaim, WakeState, WakeStopReason};
#[cfg(test)]
use lifecycle::{IdleDecision, IdlePolicy};
use project_mutation::ProjectMutationContext;
use project_shell::project_shell_environment;
#[cfg(test)]
use project_shell::project_shell_timeout_seconds;
use skills::SkillRegistry;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
#[cfg(test)]
use std::{ffi::OsString, fs};
use thiserror::Error;
use tokio::{
    sync::{Mutex as AsyncMutex, Notify, Semaphore, broadcast},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;
use tools::ToolBackend;

const STORE_CONCURRENCY: usize = 4;
const OWNER_LEASE_SECONDS: i64 = 300;
/// Lease duration used by trusted hosts when dispatching due wake intents.
pub const WAKE_OWNER_LEASE_SECONDS: i64 = OWNER_LEASE_SECONDS;
const OWNER_RENEW_INTERVAL_SECONDS: u64 = 60;
const PROVISIONAL_CAPACITY: usize = 128;
const DEFAULT_PROJECT_SHELL_TIMEOUT_SECONDS: u64 = 10 * 60;
const MAX_PROJECT_SHELL_TIMEOUT_SECONDS: u64 = 24 * 60 * 60;
const LEGACY_SEAT_SYSTEM_PROMPT: &str = "Never do any of these without asking the user first: spend money, send anything client-facing, do irreversible harm outside the project, or send data to providers or sources the user did not configure.";
const DEFAULT_SEAT_SYSTEM_PROMPT: &str = "Avoid irreversible harm outside the project and think twice before anything that cannot be undone.";

#[cfg(test)]
mod fallback_shutdown_regression {
    use super::*;
    use hull_core::ProjectRelativePath;

    struct GatedFailure {
        started: Arc<Notify>,
        release: Arc<Notify>,
    }

    impl hull_providers::Provider for GatedFailure {
        fn capabilities(&self, _: &Route) -> hull_providers::CapabilityAvailability {
            [Capability::Streaming].into_iter().collect()
        }

        fn stream(
            &self,
            _: ProviderRequest,
            _: CancellationToken,
        ) -> hull_providers::ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            Box::pin(async move {
                self.started.notify_one();
                self.release.notified().await;
                Err(ProviderError::Transient)
            })
        }
    }

    struct PendingProvider;

    impl hull_providers::Provider for PendingProvider {
        fn capabilities(&self, _: &Route) -> hull_providers::CapabilityAvailability {
            [Capability::Streaming].into_iter().collect()
        }

        fn stream(
            &self,
            _: ProviderRequest,
            _: CancellationToken,
        ) -> hull_providers::ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            Box::pin(async { Ok(Box::pin(futures_util::stream::pending()) as ProviderStream) })
        }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "This reproduces the ordered provider, SQLite, and shutdown scheduling boundary end to end."
    )]
    #[tokio::test]
    async fn shutdown_cancel_active_reloads_attempt_after_fallback_lock_wait() {
        let root = tempfile::tempdir().unwrap();
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let routes = ["first", "second"]
            .into_iter()
            .map(|name| {
                Route::new(
                    RouteId::from(name),
                    ProviderId::from(name),
                    "https://example.invalid",
                    "fixture",
                    None,
                    hull_providers::RouteCapabilities {
                        required: [Capability::Streaming].into_iter().collect(),
                        available: [Capability::Streaming].into_iter().collect(),
                    },
                )
            })
            .collect();
        let runtime = Runtime::new(
            Store::open(root.path().join("store.sqlite")).unwrap(),
            root.path().join("artifacts"),
            routes,
            vec![
                ProviderRegistration {
                    id: ProviderId::from("first"),
                    name: "first".into(),
                    adapter: Arc::new(GatedFailure {
                        started: started.clone(),
                        release: release.clone(),
                    }),
                },
                ProviderRegistration {
                    id: ProviderId::from("second"),
                    name: "second".into(),
                    adapter: Arc::new(PendingProvider),
                },
            ],
        )
        .unwrap();
        let project = ProjectId::new();
        let owner = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "shutdown-fallback-race".into(),
                root: Some(std::env::temp_dir()),
            })
            .await
            .unwrap();
        runtime
            .submit(RuntimeCommand::CreateTask {
                command_id: CommandId::new(),
                project,
                task,
                title: "shutdown fallback race".into(),
                queue_item: QueueItemId::new(),
                owner,
            })
            .await
            .unwrap();

        let generation = {
            let runtime = runtime.clone();
            tokio::spawn(async move {
                runtime
                    .submit(RuntimeCommand::GenerateRoutes {
                        command_id: CommandId::new(),
                        run,
                        task,
                        scope: Scope::new(project, None, None).unwrap(),
                        owner,
                        routes: vec![
                            (AttemptId::new(), RouteId::from("first")),
                            (AttemptId::new(), RouteId::from("second")),
                        ],
                        route_source: SourceRevision::new(
                            ProjectRelativePath::new("routes/test.toml").unwrap(),
                            ContentHash::sha256(b"shutdown fallback race"),
                        ),
                        messages: Vec::new(),
                        max_output_tokens: Some(1),
                    })
                    .await
            })
        };
        started.notified().await;
        let finalization = runtime
            .inner
            .active
            .lock()
            .unwrap()
            .get(&run)
            .unwrap()
            .finalization
            .clone();
        let held = finalization.lock().await;
        release.notify_one();
        // On this single-thread Tokio runtime, let generation enqueue first on the fair mutex.
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        let shutdown = {
            let runtime = runtime.clone();
            tokio::spawn(async move { runtime.shutdown(ShutdownMode::CancelActive).await })
        };
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        drop(held);
        let result = tokio::time::timeout(std::time::Duration::from_secs(3), shutdown)
            .await
            .unwrap()
            .unwrap();
        if result.is_err() {
            generation.abort();
        }
        assert!(
            result.is_ok(),
            "shutdown used a stale pre-fallback attempt: {result:?}"
        );
        assert!(matches!(
            generation.await.unwrap(),
            Err(RuntimeError::Provider(ProviderError::Cancelled))
        ));
    }
}

const DEFAULT_STARTUP_RECOVERY_LIMIT: usize = 10_000;
const MAX_PROJECT_FILE_BYTES: usize = 1_048_576;
/// Stable public receipt returned by accepted commands.
pub type CommandReceipt = CommitReceipt;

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
    #[error("runtime is shutting down")]
    ShuttingDown,
    #[error("run is not active in this Runtime")]
    RunNotActive,
    #[error("requested provider route is not configured")]
    UnknownRoute,
    #[error("configured route or adapter does not satisfy required capabilities")]
    UnsupportedCapability,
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

enum GenerateOutcome {
    Submitted(CommandReceipt),
    Held {
        record: Box<hull_core::HeldDeliveryRecord>,
        receipt: CommandReceipt,
    },
}

/// Host-constructed read scope for local-user decision pages.
///
/// The application must derive this project allowlist from its current local-owner/project
/// authorization before constructing the context. This is a trusted local-host boundary, not an
/// authentication token and not a value to deserialize from provider or tool input.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecisionReadContext {
    authorized_projects: Vec<ProjectId>,
}

impl DecisionReadContext {
    /// Creates a local-user read context from an application-authorized project set.
    ///
    /// Project IDs are canonicalized so cursor context is stable across calls. Runtime and Store
    /// verify that each requested project still exists when a page is read.
    ///
    /// # Errors
    /// Returns [`RuntimeError::InvalidDecisionReadContext`] for an empty or over-limit set.
    pub fn for_local_user(mut authorized_projects: Vec<ProjectId>) -> Result<Self, RuntimeError> {
        authorized_projects.sort_unstable();
        authorized_projects.dedup();
        if authorized_projects.is_empty() || authorized_projects.len() > 100 {
            return Err(RuntimeError::InvalidDecisionReadContext);
        }
        Ok(Self {
            authorized_projects,
        })
    }
}

/// Commands implemented by the Runtime facade.
pub enum RuntimeCommand {
    StartTerminal(StartTerminalInput),
    StopTerminal(StopTerminalInput),
    CreateProject {
        command_id: CommandId,
        project: ProjectId,
        name: String,
        root: Option<PathBuf>,
    },
    RenameProject {
        command_id: CommandId,
        project: ProjectId,
        name: String,
    },
    ArchiveProject {
        command_id: CommandId,
        project: ProjectId,
        archived: bool,
    },
    ReorderProject {
        command_id: CommandId,
        project: ProjectId,
        before: Option<ProjectId>,
    },
    CreateSeat {
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        name: String,
        role: String,
    },
    CreatePod(CreatePodInput),
    RenamePod(RenamePodInput),
    SetSeatPod(SetSeatPodInput),
    CreateTask {
        command_id: CommandId,
        project: ProjectId,
        task: TaskId,
        title: String,
        queue_item: QueueItemId,
        owner: SeatId,
    },
    SetWorkExecutionInput {
        command_id: CommandId,
        project: ProjectId,
        task: TaskId,
        actor: Actor,
        expected_revision: u64,
        input: ArtifactRef,
    },
    CreateMission {
        input: CreateMissionInput,
    },
    CreateSlice {
        input: CreateSliceInput,
    },
    CreateWork {
        input: CreateWorkInput,
    },
    HandoffWork {
        command_id: CommandId,
        task: TaskId,
        source: QueueItemId,
        successor: QueueItemId,
        from_owner: SeatId,
        to_owner: SeatId,
        fence: OwnerFence,
    },
    SetObligationBlocked {
        command_id: CommandId,
        task: TaskId,
        item: QueueItemId,
        expected_queue_version: u64,
        fence: OwnerFence,
        reason: Option<String>,
    },
    AttachWorkEvidence {
        command_id: CommandId,
        project: ProjectId,
        task: TaskId,
        item: QueueItemId,
        expected_work_revision: u64,
        fence: OwnerFence,
        artifact: ArtifactRef,
    },
    CompleteWorkWithEvidence {
        command_id: CommandId,
        project: ProjectId,
        task: TaskId,
        item: QueueItemId,
        expected_work_revision: u64,
        fence: OwnerFence,
        evidence: Vec<ArtifactRef>,
    },
    AcceptWork {
        command_id: CommandId,
        task: TaskId,
        actor: Actor,
        expected_work_revision: u64,
        evidence: Vec<ArtifactRef>,
    },
    CreateDecision(CreateDecisionInput),
    AdvanceDecisionRoute(AdvanceDecisionRouteInput),
    AnswerDecision(AnswerDecisionInput),
    CancelDecision(CancelDecisionInput),
    Generate {
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: Scope,
        owner: SeatId,
        route: RouteId,
        route_source: SourceRevision,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
        effort: Option<ProviderEffort>,
    },
    /// Generates once over an explicitly ordered, bounded route set.
    /// Each `(attempt, route)` pair is persisted as a distinct immutable attempt.
    GenerateRoutes {
        command_id: CommandId,
        run: RunId,
        task: TaskId,
        scope: Scope,
        owner: SeatId,
        routes: Vec<(AttemptId, RouteId)>,
        route_source: SourceRevision,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
    },
    /// Explicitly retries an interrupted run with a caller-supplied fresh attempt ID.
    /// The route, task, scope, and owner are recovered from the immutable persisted run history.
    RetryInterrupted {
        command_id: CommandId,
        project: ProjectId,
        run: RunId,
        attempt: AttemptId,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
    },
    Cancel {
        command_id: CommandId,
        run: RunId,
    },
}

/// Shutdown behavior for active provider streams.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShutdownMode {
    /// Persist cancellation for every active run, signal tokens only after commit, and wait for
    /// accepted work to terminate before returning.
    CancelActive,
    /// Stop accepting new commands and wait for accepted work to finish before returning.
    Drain,
}

/// Result of an orderly shutdown request.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ShutdownReport {
    /// Number of active runs for which cancellation was durably committed.
    pub cancelled: usize,
    /// Number of runs still active when a successful shutdown completed. Normally zero.
    pub still_running: usize,
}

/// Replaceable, non-durable stream data. It is separate from the Store's `EventCursor` sequence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProvisionalOutput {
    pub run: RunId,
    pub attempt: AttemptId,
    pub sequence: u64,
    pub text: String,
}

/// A Generate command whose running state and owner fence are durably admitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RunAdmitted {
    pub project: ProjectId,
    pub task: TaskId,
    pub run: RunId,
    pub attempt: AttemptId,
    pub owner: SeatId,
}

/// An adapter registration binds a provider identity to a concrete implementation.
#[derive(Clone)]
pub struct ProviderRegistration {
    pub id: ProviderId,
    pub name: String,
    pub adapter: Arc<dyn Provider>,
}

#[derive(Clone)]
struct ActiveRun {
    cancellation: CancellationToken,
    fence: OwnerFence,
    attempt: Option<AttemptId>,
    cancellation_committed: Arc<AtomicBool>,
    terminal_persisted: Arc<AtomicBool>,
    finalization: Arc<AsyncMutex<()>>,
    operation: crate::project_operation::ProjectOperationOwner,
}

struct RunReservation {
    inner: Arc<RuntimeInner>,
    run: RunId,
}

impl Drop for RunReservation {
    fn drop(&mut self) {
        if let Ok(mut reservations) = self.inner.reservations.lock() {
            reservations.remove(&self.run);
        }
        self.inner.changed.notify_waiters();
    }
}

struct ActiveRunGuard {
    inner: Arc<RuntimeInner>,
    run: RunId,
}

struct StoreCallGuard {
    inner: Arc<RuntimeInner>,
}

impl Drop for StoreCallGuard {
    fn drop(&mut self) {
        self.inner
            .in_flight_store_calls
            .fetch_sub(1, Ordering::AcqRel);
        self.inner.store_calls_changed.notify_waiters();
    }
}

struct LeaseHeartbeat {
    stop: CancellationToken,
    task: Option<JoinHandle<()>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ToolDispatchMode {
    Enabled,
    Disabled,
}

impl LeaseHeartbeat {
    async fn stop(mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for LeaseHeartbeat {
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Drop for ActiveRunGuard {
    fn drop(&mut self) {
        if let Ok(mut active) = self.inner.active.lock() {
            active.remove(&self.run);
        }
        self.inner.changed.notify_one();
    }
}

type SeatControlKey = (ProjectId, SeatId);
type ActiveControlState = (Option<hull_core::Generation>, u64);
type SeatControlObservation = (
    u64,
    hull_core::DeliveryGuardState,
    hull_core::ExecutionState,
    hull_core::QuiescenceState,
    Option<hull_core::SeatControlReason>,
);

struct RuntimeInner {
    store: Arc<Mutex<Option<Store>>>,
    artifact_root: PathBuf,
    hook_config_paths: Option<hooks::HookConfigPaths>,
    host_project: Mutex<Option<ProjectId>>,
    route_registry: RwLock<RouteRegistry>,
    provider_rate_limits: Mutex<HashMap<RouteId, Vec<ProviderRateLimitWindow>>>,
    tools: HashMap<(Option<ProjectId>, String), ToolRegistration>,
    project_host_contexts: RwLock<HashMap<ProjectId, ProjectHostContext>>,
    project_file_reads: Mutex<project_edit::ReadLedger>,
    mcp_sessions: Vec<Arc<McpSession>>,
    store_permits: Arc<Semaphore>,
    active: Mutex<HashMap<RunId, ActiveRun>>,
    runtime_epoch: CommandId,
    active_control: Mutex<HashMap<SeatControlKey, ActiveControlState>>,
    issued_control_leases: Mutex<HashMap<CommandId, crate::seat_view::ControlLease>>,
    seat_control_observations: Mutex<HashMap<SeatControlKey, SeatControlObservation>>,
    reservations: Mutex<HashSet<RunId>>,
    user_model_rewrites: Mutex<HashSet<(UserModelId, ProjectId)>>,
    provisional: broadcast::Sender<ProvisionalOutput>,
    admitted: broadcast::Sender<RunAdmitted>,
    shutting_down: AtomicBool,
    changed: tokio::sync::Notify,
    routine_scheduler_changed: Arc<tokio::sync::Notify>,
    routine_scheduler_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    routine_scheduler_clock: Mutex<Option<Arc<dyn SchedulerClock>>>,
    in_flight_store_calls: AtomicUsize,
    store_calls_changed: Notify,
    active_public_operations: AtomicUsize,
    admission_gate: Mutex<()>,
    startup_reconciled: AsyncMutex<HashSet<ProjectId>>,
    terminals: Arc<terminal::TerminalRuntime>,
    shell_tasks: Arc<shell::ShellTasks>,
    terminal_input_gate: AsyncMutex<()>,
    terminal_input_queue: Semaphore,
    #[cfg(target_os = "macos")]
    voice: voice::VoiceRuntime,
    #[cfg(test)]
    checkpoint_after_write_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    checkpoint_after_verify_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

#[derive(Clone, Default)]
pub(crate) struct RouteRegistry {
    pub(crate) routes: HashMap<RouteId, Route>,
    pub(crate) providers: HashMap<ProviderId, ProviderRegistration>,
    pub(crate) host_settings: Option<HostProviderRouteSettings>,
}

impl Runtime {
    pub(crate) fn route_registry_snapshot(&self) -> Result<RouteRegistry, RuntimeError> {
        self.inner
            .route_registry
            .read()
            .map(|registry| registry.clone())
            .map_err(|_| RuntimeError::UnknownRoute)
    }

    pub(crate) fn route_provider_snapshot(
        &self,
        route_id: &RouteId,
    ) -> Result<(Route, ProviderRegistration), RuntimeError> {
        let registry = self.route_registry_snapshot()?;
        let route = registry
            .routes
            .get(route_id)
            .cloned()
            .ok_or(RuntimeError::UnknownRoute)?;
        let provider = registry
            .providers
            .get(&route.provider)
            .cloned()
            .ok_or(RuntimeError::UnknownRoute)?;
        Ok((route, provider))
    }
}

#[derive(Clone)]
struct ProjectHostContext {
    root: PathBuf,
    tools: HashMap<String, ToolRegistration>,
    hooks: hooks::HookConfigPaths,
    mcp_sessions: Vec<Arc<McpSession>>,
}

struct PreToolUseSpec<'a> {
    paths: &'a hooks::HookConfigPaths,
    context: &'a RunContext,
    attempt: AttemptId,
    schema: &'a serde_json::Value,
    call: ToolCall,
    sequence: &'a mut u64,
    cancellation: CancellationToken,
    operation: hull_store::ProjectOperationRef,
}

#[derive(Clone)]
struct UserModelRewriteDispatchPin {
    model: UserModelId,
    scope: hull_core::ModelScope,
    state_revision: hull_core::ModelStateRevision,
    evidence_cursor: hull_core::EvidenceCursor,
    source_set_revision: u64,
    sources: Vec<hull_core::ModelSource>,
}

/// The only owner of the initial headless run loop.
#[derive(Clone)]
pub struct Runtime {
    inner: Arc<RuntimeInner>,
}

impl Runtime {
    pub(crate) fn hook_paths_for_project(
        &self,
        project: ProjectId,
    ) -> Option<hooks::HookConfigPaths> {
        let project_context = self
            .inner
            .project_host_contexts
            .read()
            .ok()
            .and_then(|contexts| contexts.get(&project).map(|context| context.hooks.clone()));
        if project_context.is_some() {
            return project_context;
        }
        match self
            .inner
            .host_project
            .lock()
            .ok()
            .and_then(|project| *project)
        {
            Some(host_project) if host_project == project => self.inner.hook_config_paths.clone(),
            Some(_) => None,
            None => self.inner.hook_config_paths.clone(),
        }
    }

    /// Receives bounded provisional generation output. Durable lifecycle and usage are read through
    /// `snapshot` and `events_after`; lagged provisional text may be omitted by design.
    #[must_use]
    pub fn subscribe_provisional(&self) -> broadcast::Receiver<ProvisionalOutput> {
        self.inner.provisional.subscribe()
    }

    /// Receives notifications after Generate admission and durable run start succeed.
    #[must_use]
    pub fn subscribe_run_admitted(&self) -> broadcast::Receiver<RunAdmitted> {
        self.inner.admitted.subscribe()
    }

    /// Sets the tool-round limit used for unattended work dispatched to this seat.
    ///
    /// A missing configuration leaves unattended work unlimited. Interactive user-to-seat messages
    /// remain unlimited regardless of this setting. `SeatTurnLimit::Limited` opts this seat into a
    /// tool-round cap, while `SeatTurnLimit::Unlimited` explicitly clears that cap.
    ///
    /// # Errors
    /// Returns [`RuntimeError::InvalidSeatTurnLimit`] for a zero-round limit, or
    /// [`RuntimeError::StoreWorkerFailed`] if Runtime configuration is poisoned.
    pub async fn set_seat_turn_limit(
        &self,
        seat: SeatId,
        limit: SeatTurnLimit,
    ) -> Result<(), RuntimeError> {
        if matches!(limit, SeatTurnLimit::Limited(0)) {
            return Err(RuntimeError::InvalidSeatTurnLimit);
        }
        self.store_call(move |store| store.set_seat_turn_limit(seat, limit))
            .await
    }

    /// Clears a seat's explicit unattended turn limit so unattended work is unlimited again.
    ///
    /// # Errors
    /// Returns [`RuntimeError::Store`] if the seat is missing or persistence fails.
    pub async fn clear_seat_turn_limit(&self, seat: SeatId) -> Result<(), RuntimeError> {
        self.store_call(move |store| store.clear_seat_turn_limit(seat))
            .await
    }

    /// Reads a seat's explicit unattended turn limit. `None` means unattended work is unlimited.
    ///
    /// # Errors
    /// Returns [`RuntimeError::Store`] if reading the setting fails.
    pub async fn seat_turn_limit(
        &self,
        seat: SeatId,
    ) -> Result<Option<SeatTurnLimit>, RuntimeError> {
        self.store_call(move |store| store.seat_turn_limit(seat))
            .await
    }

    /// Reads wall time from the clock shared by scheduled routines and host wake dispatch.
    ///
    /// Before the scheduler starts, this uses the system clock. Once started, it uses the
    /// scheduler's injected clock so wake eligibility and occurrence timestamps share one source.
    ///
    /// # Errors
    /// Returns an error if the scheduler clock state lock is poisoned.
    pub fn scheduler_now(&self) -> Result<Timestamp, RuntimeError> {
        let clock = self
            .inner
            .routine_scheduler_clock
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        Ok(clock
            .as_ref()
            .map_or_else(Timestamp::now, |clock| clock.now()))
    }

    /// Submits one project, task, generation or cancellation command.
    ///
    /// # Errors
    ///
    /// Returns a Store, provider, routing, shutdown, or artifact error when the command cannot be
    /// safely accepted or finalized.
    pub async fn submit(&self, command: RuntimeCommand) -> Result<CommandReceipt, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let result = match command {
            RuntimeCommand::StartTerminal(input) => self.start_terminal(input).await,
            RuntimeCommand::StopTerminal(input) => self.stop_terminal(input).await,
            command @ (RuntimeCommand::CreateProject { .. }
            | RuntimeCommand::RenameProject { .. }
            | RuntimeCommand::ArchiveProject { .. }
            | RuntimeCommand::ReorderProject { .. }
            | RuntimeCommand::CreateSeat { .. }
            | RuntimeCommand::CreatePod(_)
            | RuntimeCommand::RenamePod(_)
            | RuntimeCommand::SetSeatPod(_)
            | RuntimeCommand::CreateTask { .. }
            | RuntimeCommand::SetWorkExecutionInput { .. }
            | RuntimeCommand::CreateDecision(_)
            | RuntimeCommand::AdvanceDecisionRoute(_)
            | RuntimeCommand::AnswerDecision(_)
            | RuntimeCommand::CancelDecision(_)) => self.submit_store_command(command).await,
            command @ (RuntimeCommand::CreateMission { .. }
            | RuntimeCommand::CreateSlice { .. }
            | RuntimeCommand::CreateWork { .. }
            | RuntimeCommand::HandoffWork { .. }
            | RuntimeCommand::SetObligationBlocked { .. }
            | RuntimeCommand::AttachWorkEvidence { .. }
            | RuntimeCommand::CompleteWorkWithEvidence { .. }
            | RuntimeCommand::AcceptWork { .. }) => self.submit_workflow_command(command).await,
            RuntimeCommand::Generate {
                command_id,
                run,
                attempt,
                task,
                scope,
                owner,
                route,
                route_source,
                messages,
                max_output_tokens,
                effort,
            } => {
                self.generate_or_retry_interrupted(
                    command_id,
                    run,
                    attempt,
                    task,
                    scope,
                    owner,
                    route,
                    route_source,
                    messages,
                    max_output_tokens,
                    effort,
                    ToolDispatchMode::Enabled,
                )
                .await
            }
            command @ RuntimeCommand::GenerateRoutes { .. } => {
                self.submit_generate_routes(command).await
            }
            RuntimeCommand::RetryInterrupted {
                command_id,
                project,
                run,
                attempt,
                messages,
                max_output_tokens,
            } => {
                self.retry_interrupted(
                    command_id,
                    project,
                    run,
                    attempt,
                    messages,
                    max_output_tokens,
                    None,
                )
                .await
            }
            RuntimeCommand::Cancel { command_id, run } => self.cancel(command_id, run).await,
        };
        if result.is_ok() {
            self.inner.routine_scheduler_changed.notify_one();
        }
        result
    }

    /// Discovers the project's command and skill shortcuts from the shared on-disk registry.
    ///
    /// The project root comes from the durable project record, so callers cannot accidentally
    /// discover commands for a different workspace than the selected project.
    ///
    /// # Errors
    /// Returns a Store or Runtime error if the project roster cannot be read.
    pub async fn command_registry(
        &self,
        project: ProjectId,
        user_root: Option<&Path>,
    ) -> Result<commands::CommandRegistry, RuntimeError> {
        let roster = self.project_roster(project, 1).await?;
        let project_root = roster.project.root.as_deref();
        let skills = SkillRegistry::discover(project_root, user_root);
        Ok(commands::CommandRegistry::discover(
            project_root,
            user_root,
            &skills,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    async fn generate_or_retry_interrupted(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: Scope,
        owner: SeatId,
        route: RouteId,
        route_source: SourceRevision,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
        effort: Option<ProviderEffort>,
        tool_dispatch: ToolDispatchMode,
    ) -> Result<CommandReceipt, RuntimeError> {
        let snapshot_project = scope.project();
        let snapshot = self
            .store_call(move |store| {
                store.generation_retry_snapshot(snapshot_project, run, attempt)
            })
            .await?;
        let interrupted = snapshot
            .run
            .as_ref()
            .filter(|record| record.state == RunState::Interrupted);
        let attempt_already_exists = snapshot.requested_attempt.is_some();
        if let Some(record) = interrupted.filter(|_| !attempt_already_exists) {
            if tool_dispatch == ToolDispatchMode::Disabled {
                return Err(RuntimeError::StartupReconciliationRequired);
            }
            let context = &record.context;
            let prior_route = snapshot.latest_attempt.as_ref().map(|record| &record.route);
            if context.task != task
                || context.scope != scope
                || context.owner.seat != owner
                || prior_route.is_none_or(|prior| {
                    prior.route != route.as_str() || prior.source_revision != route_source
                })
            {
                return Err(RuntimeError::StartupReconciliationRequired);
            }
            return self
                .retry_interrupted(
                    command_id,
                    scope.project(),
                    run,
                    attempt,
                    messages,
                    max_output_tokens,
                    effort,
                )
                .await;
        }

        self.generate(
            command_id,
            run,
            attempt,
            task,
            scope,
            owner,
            route,
            route_source,
            messages,
            max_output_tokens,
            effort,
            false,
            None,
            None,
            None,
            tool_dispatch,
            None,
            None,
        )
        .await
    }

    async fn submit_generate_routes(
        &self,
        command: RuntimeCommand,
    ) -> Result<CommandReceipt, RuntimeError> {
        let RuntimeCommand::GenerateRoutes {
            command_id,
            run,
            task,
            scope,
            owner,
            routes,
            route_source,
            messages,
            max_output_tokens,
        } = command
        else {
            unreachable!("only GenerateRoutes commands are dispatched here")
        };
        self.generate_routes(
            command_id,
            run,
            task,
            scope,
            owner,
            routes,
            route_source,
            messages,
            max_output_tokens,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn generate_routes(
        &self,
        command_id: CommandId,
        run: RunId,
        task: TaskId,
        scope: Scope,
        owner: SeatId,
        routes: Vec<(AttemptId, RouteId)>,
        route_source: SourceRevision,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
    ) -> Result<CommandReceipt, RuntimeError> {
        // The common generation path performs durable replay before route validation. Empty
        // route plans therefore use inert placeholders that never reach Store or provider setup.
        let (attempt, route_id) = routes
            .first()
            .cloned()
            .unwrap_or_else(|| (AttemptId::new(), RouteId::from("")));
        self.generate(
            command_id,
            run,
            attempt,
            task,
            scope,
            owner,
            route_id,
            route_source,
            messages,
            max_output_tokens,
            None,
            false,
            Some(routes),
            None,
            None,
            ToolDispatchMode::Enabled,
            None,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn retry_interrupted(
        &self,
        command_id: CommandId,
        project: ProjectId,
        run: RunId,
        attempt: AttemptId,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
        effort: Option<ProviderEffort>,
    ) -> Result<CommandReceipt, RuntimeError> {
        let snapshot = self
            .store_call(move |store| store.generation_retry_snapshot(project, run, attempt))
            .await?;
        let run_record = snapshot
            .run
            .as_ref()
            .ok_or(RuntimeError::StartupReconciliationRequired)?;
        let context = run_record.context.clone();
        let existing_attempt = snapshot.requested_attempt.as_ref();
        if let Some(existing_attempt) = existing_attempt {
            let route = existing_attempt.route.clone();
            return self
                .generate(
                    command_id,
                    run,
                    attempt,
                    context.task,
                    context.scope,
                    context.owner.seat,
                    RouteId::from(route.route.as_str()),
                    route.source_revision,
                    messages,
                    max_output_tokens,
                    effort,
                    false,
                    None,
                    None,
                    None,
                    ToolDispatchMode::Enabled,
                    None,
                    None,
                )
                .await;
        }
        if run_record.state != RunState::Interrupted {
            return Err(RuntimeError::StartupReconciliationRequired);
        }
        let prior_attempt = snapshot.latest_attempt.as_ref();
        let route = prior_attempt
            .map(|record| record.route.clone())
            .ok_or(RuntimeError::StartupReconciliationRequired)?;
        let route_id = RouteId::from(route.route.as_str());
        self.generate(
            command_id,
            run,
            attempt,
            context.task,
            context.scope,
            context.owner.seat,
            route_id,
            route.source_revision,
            messages,
            max_output_tokens,
            effort,
            true,
            None,
            None,
            None,
            ToolDispatchMode::Enabled,
            None,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    async fn generate(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: Scope,
        owner: SeatId,
        route_id: RouteId,
        route_source: SourceRevision,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
        effort: Option<ProviderEffort>,
        retry_interrupted: bool,
        route_plan: Option<Vec<(AttemptId, RouteId)>>,
        held_submission: Option<hull_store::HeldGenerateAdmission>,
        wake_admission: Option<hull_store::WakeGenerateAdmission>,
        tool_dispatch: ToolDispatchMode,
        rewrite_pin: Option<UserModelRewriteDispatchPin>,
        operation: Option<crate::project_operation::ProjectOperationOwner>,
    ) -> Result<CommandReceipt, RuntimeError> {
        let result = Box::pin(self.generate_inner(generation_payload::GenerateInnerInput {
            command_id,
            run,
            attempt,
            task,
            scope,
            owner,
            route_id,
            route_source,
            messages,
            max_output_tokens,
            effort,
            retry_interrupted,
            route_plan,
            held_submission,
            wake_admission,
            tool_dispatch,
            rewrite_pin,
            seat_message: None,
            operation,
        }))
        .await;
        self.inner.shell_tasks.finish_run(run).await;
        match result? {
            GenerateOutcome::Submitted(receipt) => Ok(receipt),
            GenerateOutcome::Held { .. } => Err(StoreError::InvalidTransition.into()),
        }
    }

    async fn generate_for_seat_message(
        &self,
        input: crate::DeliverSeatMessageInput,
        seat_message: hull_store::SeatMessageAdmissionInput,
    ) -> Result<GenerateOutcome, RuntimeError> {
        let execution = input.execution;
        let run = execution.run;
        let result = Box::pin(self.generate_inner(generation_payload::GenerateInnerInput {
            command_id: input.command_id,
            run: execution.run,
            attempt: execution.attempt,
            task: execution.task,
            scope: execution.scope,
            owner: input.seat,
            route_id: execution.route,
            route_source: execution.route_source,
            messages: vec![input.message],
            max_output_tokens: execution.max_output_tokens,
            effort: None,
            retry_interrupted: false,
            route_plan: None,
            held_submission: None,
            wake_admission: None,
            tool_dispatch: ToolDispatchMode::Enabled,
            rewrite_pin: None,
            seat_message: Some(seat_message),
            operation: None,
        }))
        .await;
        self.inner.shell_tasks.finish_run(run).await;
        result
    }

    #[allow(
        clippy::too_many_lines,
        reason = "Generation lifecycle ordering remains centralized while route preparation and admission are extracted as phases."
    )]
    #[tracing::instrument(
        name = "runtime.run",
        skip_all,
        fields(
            run_id = %input.run,
            attempt_id = %input.attempt,
            task_id = %input.task,
            project_id = %input.scope.project(),
            seat_id = %input.owner,
            route_id = %input.route_id.as_str(),
        )
    )]
    async fn generate_inner(
        &self,
        input: generation_payload::GenerateInnerInput,
    ) -> Result<GenerateOutcome, RuntimeError> {
        let activation = match generation_activation::activate(self, input).await? {
            generation_activation::ActivationResult::Handled(outcome) => return Ok(outcome),
            generation_activation::ActivationResult::Started(activation) => *activation,
        };
        let generation_activation::GenerationActivation {
            run,
            attempt,
            scope,
            owner,
            route_source,
            messages,
            max_output_tokens,
            effort,
            retry_interrupted,
            route_plan,
            tool_dispatch,
            rewrite_pin,
            seat_message,
            has_tools,
            candidate_routes,
            admission_receipt,
            context,
            lease,
            mut transcript_history,
            mut prior_transcript_sequence,
            default_system_message,
            default_system_is_persisted,
            holder_for_lease,
            start_receipt,
            cancellation,
            finalization,
            active_run,
            _active_guard,
            heartbeat,
            operation: operation_owner,
        } = activation;
        let operation_ref = operation_owner.reference();
        let agents_message = self.project_agents_context(scope.project()).await?;

        let prior_hook_calls = hook_runtime::hook_audit_call_ids(&transcript_history);
        let hooks_already_ran = !prior_hook_calls.is_empty();
        if let Some(paths) = self.hook_paths_for_project(scope.project())
            && !hooks_already_ran
        {
            let event_matcher = if retry_interrupted {
                "resume"
            } else {
                "startup"
            };
            let (hook_messages, next_sequence) = self
                .run_session_start_hooks(
                    paths,
                    &context,
                    attempt,
                    event_matcher,
                    prior_transcript_sequence,
                    cancellation.clone(),
                    operation_ref.clone(),
                )
                .await?;
            prior_transcript_sequence = next_sequence;
            transcript_history.extend(hook_messages);
        } else if hooks_already_ran && !has_hook_completion(&transcript_history) {
            let notice = Message::new(
                MessageId::new(),
                Role::System,
                vec![ContentBlock::Text {
                    text: "The SessionStart hook event was interrupted. Hull did not replay completed or remaining handlers because external outcomes may be uncertain.".to_owned(),
                }],
            );
            prior_transcript_sequence = prior_transcript_sequence.saturating_add(1);
            self.persist_transcript(
                scope.project(),
                run,
                attempt,
                prior_transcript_sequence,
                notice.clone(),
                lease.fence,
                operation_ref.clone(),
            )
            .await?;
            transcript_history.push(notice);
        }

        let mut prompt_veto = None;
        if let Some(paths) = self.hook_paths_for_project(scope.project()) {
            let prompt = latest_user_prompt(&messages);
            if let Some(prompt) = prompt {
                let (hook_messages, decision, next_sequence) = self
                    .run_user_prompt_submit_hooks(
                        paths,
                        &context,
                        attempt,
                        prior_transcript_sequence,
                        prompt,
                        cancellation.clone(),
                        operation_ref.clone(),
                    )
                    .await?;
                prior_transcript_sequence = next_sequence;
                transcript_history.extend(hook_messages);
                if let Some(context_text) = decision.additional_context() {
                    let message = Message::new(
                        MessageId::new(),
                        Role::System,
                        vec![ContentBlock::Text {
                            text: format!("Context from UserPromptSubmit hooks:\n{context_text}"),
                        }],
                    );
                    prior_transcript_sequence = prior_transcript_sequence.saturating_add(1);
                    self.persist_transcript(
                        scope.project(),
                        run,
                        attempt,
                        prior_transcript_sequence,
                        message.clone(),
                        lease.fence,
                        operation_ref.clone(),
                    )
                    .await?;
                    transcript_history.push(message);
                }
                if let hooks::BeforeDispatchDecision::Veto { reason } = decision {
                    prompt_veto = Some(reason);
                }
            }
        }

        // This guard belongs to the user message, not an individual provider route. Keep it
        // outside the candidate loop so route fallback cannot reset repeated-failure counts.
        let mut tool_failure_loop = tool_failure_loop::ToolFailureLoop::default();
        for (route_index, (attempt, route, provider)) in candidate_routes.iter().enumerate() {
            let attempt = *attempt;
            let route = route.clone();
            let provider = provider.clone();
            let provider_name = provider.name.clone();
            let model_name = route.model.clone();

            let project = scope.project();
            let has_project_team_tools = has_tools
                && (self
                    .inner
                    .tools
                    .iter()
                    .any(|((tool_project, _), registration)| {
                        (tool_project.is_none() || *tool_project == Some(project))
                            && registration.backend.requires_project_lead().is_some()
                    })
                    || self
                        .inner
                        .project_host_contexts
                        .read()
                        .is_ok_and(|contexts| {
                            contexts.get(&project).is_some_and(|context| {
                                context.tools.values().any(|registration| {
                                    registration.backend.requires_project_lead().is_some()
                                })
                            })
                        }));
            let project_lead_matches = if has_project_team_tools {
                self.active_project_lead_matches(project, lease.fence)
                    .await?
            } else {
                false
            };
            let mut tool_schemas = self
                .inner
                .tools
                .iter()
                .filter(|_| has_tools)
                .filter(|((tool_project, _), _)| {
                    tool_project.is_none() || *tool_project == Some(project)
                })
                .filter(|(_, registration)| {
                    registration.backend.requires_project_lead().is_none() || project_lead_matches
                })
                .map(|(_, registration)| registration)
                .map(|registration| registration.schema().clone())
                .collect::<Vec<_>>();
            if has_tools
                && let Ok(contexts) = self.inner.project_host_contexts.read()
                && let Some(context) = contexts.get(&project)
            {
                tool_schemas.extend(
                    context
                        .tools
                        .values()
                        .filter(|registration| {
                            registration.backend.requires_project_lead().is_none()
                                || project_lead_matches
                        })
                        .map(|registration| registration.schema().clone()),
                );
            }
            if has_tools
                && !tool_schemas.iter().any(|schema| schema.name == "skill")
                && let Some(registration) = self.project_skill_registration(project).await
            {
                tool_schemas.push(registration.schema().clone());
            }
            tool_schemas.sort_by(|left, right| left.name.cmp(&right.name));
            let mut conversation = messages.clone();
            if let Some(agents_message) = &agents_message {
                conversation.push(agents_message.clone());
            }
            let hook_call_ids = hook_runtime::hook_audit_call_ids(&transcript_history);
            let projected_transcript =
                generation_activation::transcript_without_builtin_prompt(&transcript_history)
                    .into_iter()
                    .filter(|message| !hook_runtime::is_hook_audit_message(message, &hook_call_ids))
                    .collect::<Vec<_>>();
            conversation.extend(projected_transcript.iter().cloned());
            let mut transcript_sequence = prior_transcript_sequence;
            let configured_limit = if seat_message.is_some() {
                SeatTurnLimit::Unlimited
            } else {
                self.store_call(move |store| store.seat_turn_limit(owner))
                    .await?
                    .unwrap_or(SeatTurnLimit::Unlimited)
            };
            let turn_limit = match configured_limit {
                SeatTurnLimit::Limited(limit) => Some(limit),
                SeatTurnLimit::Unlimited => None,
            };
            let mut turn_loop = turn_loop::TurnLoop::new(turn_limit);
            let mut final_text = String::new();
            let mut tokens = None;
            let mut usage_aggregation_overflowed = false;
            let mut every_provider_turn_reported_usage = true;
            let mut provider_error = None;
            let mut context_window_retry_used = false;
            let mut context_window_retry_pending = false;
            let mut context_window_retry_original = None;
            let mut retry_call_kind = None;
            let mut generation_activity_started = false;
            let mut committed_turn = false;
            let mut stop_continuation_used = false;
            let mut stopped_for_takeover = false;
            let mut todo_nudge_sent = false;
            let generation_result: Result<(), RuntimeError> = async {
                conversation.insert(0, default_system_message.clone());
                if has_tools
                    && tool_dispatch != ToolDispatchMode::Disabled
                    && let Some(index) = self.skill_model_index(project).await
                {
                    conversation.insert(
                        1,
                        Message::new(
                            MessageId::new(),
                            Role::System,
                            vec![ContentBlock::Text { text: index }],
                        ),
                    );
                }
                let transcript_ids = projected_transcript
                    .iter()
                    .map(Message::id)
                    .collect::<Vec<_>>();
                let mut protected_context = conversation
                    .iter()
                    .filter(|message| !transcript_ids.contains(&message.id()))
                    .cloned()
                    .collect::<Vec<_>>();
                protected_context.extend(
                    projected_transcript
                        .iter()
                        .filter(|message| message.role() == Role::System)
                        .cloned(),
                );
                let mut compaction_history = projected_transcript
                    .iter()
                    .filter(|message| message.role() != Role::System)
                    .cloned()
                    .collect::<Vec<_>>();
                let mut todo_nudge = None;
                let mut compaction_applied = false;
                if let Some(reason) = &prompt_veto {
                    final_text = format!("Prompt blocked by configured hook: {reason}");
                    return Ok(());
                }
                'generation_turns: loop {
                    let call_kind = retry_call_kind
                        .take()
                        .unwrap_or_else(|| turn_loop.next_call());
                    if call_kind == turn_loop::CallKind::Stop {
                        provider_error = Some(RuntimeError::ToolRoundLimit);
                        break;
                    }
                    if call_kind == turn_loop::CallKind::ToolEnabled
                        && has_tools
                        && tool_dispatch != ToolDispatchMode::Disabled
                        && !todo_nudge_sent
                        && !cancellation.is_cancelled()
                        && let Some(nudge) = self.unfinished_todo_nudge(project, owner).await
                        && !cancellation.is_cancelled()
                    {
                        conversation.push(nudge.clone());
                        todo_nudge = Some(nudge);
                        todo_nudge_sent = true;
                    }
                    if let Some(pin) = &rewrite_pin {
                        self.validate_user_model_rewrite_pin(pin).await?;
                    }
                    let call_tools = if call_kind == turn_loop::CallKind::Landing {
                        Vec::new()
                    } else {
                        tool_schemas.clone()
                    };
                    let call_output_tokens = if call_kind == turn_loop::CallKind::Landing {
                        Some(
                            max_output_tokens
                                .unwrap_or(turn_loop::LANDING_OUTPUT_TOKEN_LIMIT)
                                .min(turn_loop::LANDING_OUTPUT_TOKEN_LIMIT),
                        )
                    } else {
                        max_output_tokens
                    };
                    let mut compaction_required_this_turn = false;
                    let mut checkpoint_repaired_this_turn = false;
                    'prepare_compaction: {
                    let compaction_limits = context_compaction::CompactionLimits::for_model(
                        &route.model,
                        call_output_tokens,
                    );
                    let full_projection = context_compaction::complete_projection(
                        &protected_context,
                        &compaction_history,
                        todo_nudge.as_ref(),
                    );
                    let count_messages = if compaction_applied {
                        full_projection.clone()
                    } else {
                        conversation.clone()
                    };
                    let request_count = context_compaction::count_request_input(
                        context_compaction::CountRequest {
                            adapter: provider.adapter.clone(),
                            run,
                            attempt,
                            route: route.clone(),
                            messages: count_messages,
                            tools: call_tools.clone(),
                            max_output_tokens: call_output_tokens,
                            effort,
                        },
                        cancellation.clone(),
                    )
                    .await?;
                    let Some(prompt_tokens) = request_count else {
                        if self
                            .store_call(move |store| {
                                if !store.context_checkpoint_subject_is_registered(project, owner)? {
                                    return Ok(false);
                                }
                                store.context_checkpoint_recovery_required(project, owner)
                            })
                            .await?
                        {
                            provider_error =
                                Some(RuntimeError::ContextCheckpointRecoveryRequired);
                            break 'generation_turns;
                        }
                        if compaction_applied {
                            conversation = full_projection;
                            compaction_applied = false;
                        }
                        // No complete provider count is available for this exact request shape.
                        // Preserve history and let the ordinary request report its own outcome.
                        break 'prepare_compaction;
                    };
                    if compaction_limits.budget(prompt_tokens).needs_compaction
                        || context_window_retry_pending
                    {
                        compaction_required_this_turn = true;
                        let checkpoint_state = self
                            .load_summary_candidate_for_generation(
                                context_compaction::LoadSummaryCandidateRequest {
                                    project,
                                    seat: owner,
                                    authority_run: run,
                                    authority_attempt: attempt,
                                    fence: lease.fence,
                                    history: compaction_history.clone(),
                                    finalization: finalization.clone(),
                                    cancellation: cancellation.clone(),
                                    operation: operation_ref.clone(),
                                },
                            )
                            .await?;
                        checkpoint_repaired_this_turn = checkpoint_state.repaired;
                        if let Some(candidate) = &checkpoint_state.candidate
                            && let Some(projected) = context_compaction::checkpoint_projection(
                                &protected_context,
                                &candidate.checkpoint,
                                &compaction_history,
                                todo_nudge.as_ref(),
                            )
                        {
                                let candidate_count = context_compaction::count_request_input(
                                    context_compaction::CountRequest {
                                        adapter: provider.adapter.clone(),
                                        run,
                                        attempt,
                                        route: route.clone(),
                                        messages: projected.clone(),
                                        tools: call_tools.clone(),
                                        max_output_tokens: call_output_tokens,
                                        effort,
                                    },
                                    cancellation.clone(),
                                )
                                .await?;
                                let Some(candidate_count) = candidate_count else {
                                    conversation = full_projection;
                                    compaction_applied = false;
                                    break 'prepare_compaction;
                                };
                                if !compaction_limits.budget(candidate_count).needs_compaction {
                                    self.validate_owner(
                                        lease.fence,
                                        Timestamp::from_utc(chrono::Utc::now()),
                                    )
                                    .await?;
                                    conversation = projected;
                                    compaction_applied = true;
                                }
                            }
                        if !compaction_applied {
                            let split = context_compaction::split_for_compaction(
                                context_compaction::SplitRequest {
                                    count: context_compaction::CountRequest {
                                        adapter: provider.adapter.clone(),
                                        run,
                                        attempt,
                                        route: route.clone(),
                                        messages: Vec::new(),
                                        tools: call_tools.clone(),
                                        max_output_tokens: call_output_tokens,
                                        effort,
                                    },
                                    protected_context: protected_context.clone(),
                                    history: compaction_history.clone(),
                                recent_token_target: compaction_limits.recent_target,
                                },
                                cancellation.clone(),
                            )
                            .await?;
                            let Some((source_prefix, recent)) = split else {
                                conversation = full_projection;
                                compaction_applied = false;
                                break 'prepare_compaction;
                            };
                            if source_prefix.is_empty() {
                                provider_error = Some(RuntimeError::ContextWindowExceeded);
                                break 'generation_turns;
                            }
                            let mut summary_source = source_prefix.clone();
                            context_compaction::prune_old_tool_outputs(&mut summary_source);
                            let summary_result = self
                                .summarize_history_prefix(context_compaction::SummaryRequest {
                                    run,
                                    attempt,
                                    route: route.clone(),
                                    adapter: provider.adapter.clone(),
                                    older: summary_source,
                                    limits: compaction_limits,
                                    effort,
                                    what_to_keep: None,
                                    cancellation: cancellation.clone(),
                                })
                                .await;
                            let (summary, summary_usage) = match summary_result {
                                Ok(result) => result,
                                Err(failure) => {
                                    let context_compaction::SummaryFailure { error, usage } =
                                        *failure;
                                    every_provider_turn_reported_usage &= usage.is_some();
                                    usage_aggregation_overflowed |=
                                        usage_counts_overflow(tokens.as_ref(), usage.as_ref());
                                    tokens = merge_usage(tokens, usage);
                                    let retry_original = matches!(
                                        &error,
                                        RuntimeError::ContextCompactionUnavailable
                                    ) || matches!(
                                        &error,
                                        RuntimeError::Provider(provider_error)
                                            if matches!(provider_error.failure_kind(),
                                                hull_providers::FailureKind::UnsupportedCapability
                                                    | hull_providers::FailureKind::Transient)
                                    );
                                    if retry_original {
                                        conversation = full_projection;
                                        compaction_applied = false;
                                        break 'prepare_compaction;
                                    }
                                    provider_error = Some(error);
                                    break 'generation_turns;
                                }
                            };
                            every_provider_turn_reported_usage &= summary_usage.is_some();
                            usage_aggregation_overflowed |=
                                usage_counts_overflow(tokens.as_ref(), summary_usage.as_ref());
                            tokens = merge_usage(tokens, summary_usage);

                            let mut compacted = protected_context.clone();
                            compacted.push(summary.clone());
                            compacted.extend(recent);
                            if let Some(nudge) = &todo_nudge {
                                compacted.push(nudge.clone());
                            }
                            let compacted_count = context_compaction::count_request_input(
                                context_compaction::CountRequest {
                                    adapter: provider.adapter.clone(),
                                    run,
                                    attempt,
                                    route: route.clone(),
                                    messages: compacted.clone(),
                                    tools: call_tools.clone(),
                                    max_output_tokens: call_output_tokens,
                                    effort,
                                },
                                cancellation.clone(),
                            )
                            .await?;
                            let Some(compacted_count) = compacted_count else {
                                conversation = full_projection;
                                compaction_applied = false;
                                break 'prepare_compaction;
                            };
                            if compaction_limits.budget(compacted_count).needs_compaction {
                                provider_error = Some(RuntimeError::ContextWindowExceeded);
                                break 'generation_turns;
                            }
                            let transcript_snapshot = self
                                .store_call(move |store| {
                                    store.context_transcript_snapshot(run)
                                })
                                .await?;
                            if transcript_snapshot.high_water.unwrap_or_default()
                                != transcript_sequence
                            {
                                provider_error = Some(RuntimeError::ContextCheckpointUnavailable);
                                break 'generation_turns;
                            }
                            let checkpoint = context_compaction::SummaryCheckpoint::new(
                                context_compaction::NewCheckpointInput {
                                    project,
                                    seat: owner,
                                    source_run: run,
                                    source_attempt: attempt,
                                    source_high_water: transcript_snapshot.high_water,
                                    source_transcript_fingerprint:
                                        transcript_snapshot.fingerprint,
                                    owner_generation: lease.fence.generation,
                                    source_prefix: &source_prefix,
                                    parent_checkpoint_hash: checkpoint_state
                                        .candidate
                                        .as_ref()
                                        .map(|item| item.content_hash.clone()),
                                    model: route.model.clone(),
                                    summary,
                                    summary_usage,
                                },
                            )?;
                            let candidate = match self
                                .save_summary_candidate(
                                    context_compaction::SaveSummaryCandidateRequest {
                                        checkpoint,
                                        authority_run: run,
                                        authority_attempt: attempt,
                                        expected_revision: checkpoint_state.revision,
                                        fence: lease.fence,
                                        finalization: &finalization,
                                        cancellation: cancellation.clone(),
                                        operation: operation_ref.clone(),
                                    },
                                )
                                .await
                            {
                                Ok(candidate) => candidate,
                                Err(RuntimeError::ArtifactWrite | RuntimeError::ArtifactWriteCause(_)) => {
                                    conversation = full_projection;
                                    compaction_applied = false;
                                    break 'prepare_compaction;
                                }
                                Err(error) => return Err(error),
                            };
                            self.validate_owner(
                                lease.fence,
                                Timestamp::from_utc(chrono::Utc::now()),
                            )
                            .await?;
                            conversation = compacted;
                            let _ = candidate;
                            compaction_applied = true;
                        }
                    }
                    }
                    if context_window_retry_pending {
                        if compaction_applied {
                            context_window_retry_pending = false;
                            context_window_retry_original = None;
                        } else {
                            provider_error = Some(context_window_retry_original.take().unwrap_or(
                                RuntimeError::ContextWindowExceeded,
                            ));
                            break 'generation_turns;
                        }
                    }
                    if compaction_required_this_turn
                        && checkpoint_repaired_this_turn
                        && !compaction_applied
                    {
                        provider_error = Some(RuntimeError::ContextCheckpointRecoveryRequired);
                        break 'generation_turns;
                    }
                    let turn = self
                        .run_provider(
                            run,
                            attempt,
                            route.clone(),
                            provider.adapter.clone(),
                            conversation.clone(),
                            call_tools,
                            call_output_tokens,
                            effort,
                            cancellation.clone(),
                            true,
                        )
                        .await;
                    let turn = match turn {
                        Ok(turn) => turn,
                        Err((error, partial)) => {
                            let partial = *partial;
                            let activity_started = partial.activity_started;
                            generation_activity_started |= activity_started;
                            let retryable_context_error = matches!(
                                &error,
                                RuntimeError::Provider(provider_error)
                                    if provider_error.failure_kind()
                                        == hull_providers::FailureKind::ContextWindowExceeded
                            );
                            final_text = partial.text;
                            every_provider_turn_reported_usage &= partial.tokens.is_some();
                            usage_aggregation_overflowed |=
                                usage_counts_overflow(tokens.as_ref(), partial.tokens.as_ref());
                            tokens = merge_usage(tokens, partial.tokens);
                            if retryable_context_error
                                && !context_window_retry_used
                                && !generation_activity_started
                            {
                                context_window_retry_used = true;
                                context_window_retry_pending = true;
                                context_window_retry_original = Some(error);
                                retry_call_kind = Some(call_kind);
                                continue 'generation_turns;
                            }
                            provider_error = Some(error);
                            break;
                        }
                    };
                    generation_activity_started |= turn.activity_started;
                    every_provider_turn_reported_usage &= turn.tokens.is_some();
                    usage_aggregation_overflowed |=
                        usage_counts_overflow(tokens.as_ref(), turn.tokens.as_ref());
                    tokens = merge_usage(tokens, turn.tokens);
                    if call_kind == turn_loop::CallKind::Landing {
                        final_text = turn.text;
                        provider_error = Some(RuntimeError::ToolRoundLimit);
                        break;
                    }
                    if turn.tool_calls.is_empty() {
                        final_text = turn.text;
                        if call_kind == turn_loop::CallKind::ToolEnabled
                            && tool_dispatch != ToolDispatchMode::Disabled
                            && let Some(paths) = self.hook_paths_for_project(scope.project())
                            && let Some(reason) = self
                                .run_stop_hooks(
                                    &paths,
                                    &context,
                                    attempt,
                                    serde_json::json!({
                                        "last_assistant_message": &final_text,
                                        "stop_hook_active": stop_continuation_used,
                                    }),
                                    &mut transcript_sequence,
                                    cancellation.clone(),
                                    operation_ref.clone(),
                                )
                                .await?
                        {
                            let control_project = project;
                            let control_seat = owner;
                            let generation = lease.fence.generation;
                            let now = Timestamp::from_utc(chrono::Utc::now());
                            let human_has_control = self
                                .store_call(move |store| {
                                    store
                                        .human_control_lease(
                                            control_project,
                                            control_seat,
                                            now,
                                        )
                                        .map(|lease| {
                                            lease.is_some_and(|lease| {
                                                lease.generation == generation
                                            })
                                        })
                                })
                                .await?;
                            if human_has_control {
                                stopped_for_takeover = true;
                                break;
                            }
                            if !stop_continuation_used
                                && turn_loop.can_reserve_continuation_round()
                                && !cancellation.is_cancelled()
                            {
                                let continuation = Message::new(
                                    MessageId::new(),
                                    Role::System,
                                    vec![ContentBlock::Text {
                                        text: format!(
                                            "Stop hook requested one bounded continuation. Reason: {}",
                                            hooks::redact_sensitive_text(&reason)
                                        ),
                                    }],
                                );
                                transcript_sequence = transcript_sequence.saturating_add(1);
                                match self.persist_transcript(
                                    project,
                                    run,
                                    attempt,
                                    transcript_sequence,
                                    continuation.clone(),
                                    lease.fence,
                                    operation_ref.clone(),
                                )
                                .await
                                {
                                    Ok(_) => {}
                                    Err(RuntimeError::Store(StoreError::HumanControlActive)) => {
                                        stopped_for_takeover = true;
                                        break;
                                    }
                                    Err(error) => return Err(error),
                                }
                                conversation.push(continuation.clone());
                                protected_context.push(continuation);
                                turn_loop.record_tool_round();
                                stop_continuation_used = true;
                                continue;
                            }
                            let mut diagnostics = Vec::new();
                            self.persist_hook_diagnostic(
                                &context,
                                attempt,
                                &mut transcript_sequence,
                                "Stop hook",
                                "continuation was not admitted because the remaining turn budget is exhausted",
                                &mut diagnostics,
                                operation_ref.clone(),
                            )
                            .await?;
                        }
                        break;
                    }
                    if tool_dispatch == ToolDispatchMode::Disabled {
                        final_text = turn.text;
                        provider_error = Some(RuntimeError::TextOnlyToolCall);
                        break;
                    }
                    let mut assistant_content = Vec::with_capacity(turn.tool_calls.len() + 1);
                    if !turn.text.is_empty() {
                        assistant_content.push(ContentBlock::Text { text: turn.text });
                    }
                    assistant_content
                        .extend(turn.tool_calls.iter().cloned().map(ContentBlock::ToolCall));
                    let assistant_message =
                        Message::new(MessageId::new(), Role::Assistant, assistant_content);
                    transcript_sequence = transcript_sequence.saturating_add(1);
                    self.persist_transcript(
                        project,
                        run,
                        attempt,
                        transcript_sequence,
                        assistant_message.clone(),
                        lease.fence,
                        operation_ref.clone(),
                    )
                    .await?;
                    committed_turn = true;
                    compaction_history.push(assistant_message.clone());
                    conversation.push(assistant_message);
                    let tool_round = turn_loop.current_tool_round();
                    for call in turn.tool_calls {
                        let blocked_before_dispatch = tool_failure_loop.is_blocked(&call);
                        let (effective_call, tool_result) = if blocked_before_dispatch {
                            let message = "Loop protection blocked this exact tool call for the rest of this user request after five failures with the same error. Change the arguments or use a different approach.";
                            (
                                call.clone(),
                                ToolResult::new(
                                    call.id(),
                                    hull_core::EffectId::new(),
                                    ToolOutcome::Error {
                                        code: "loop_detected".to_owned(),
                                        message: message.to_owned(),
                                    },
                                ),
                            )
                        } else {
                            match self
                                .dispatch_tool(
                                    &context,
                                    attempt,
                                    call.clone(),
                                    tool_round,
                                    &mut transcript_sequence,
                                    cancellation.clone(),
                                    operation_ref.clone(),
                                )
                                .await
                            {
                                Ok(result) => result,
                                Err(error) => {
                                    provider_error = Some(error);
                                    break;
                                }
                            }
                        };
                        let outcome = tool_result.outcome().clone();
                        let uncertain = matches!(
                            tool_result.outcome(),
                            ToolOutcome::Unknown { .. } | ToolOutcome::Cancelled
                        );
                        let result_message = Message::new(
                            MessageId::new(),
                            Role::Tool,
                            vec![ContentBlock::ToolResult(tool_result)],
                        );
                        transcript_sequence = transcript_sequence.saturating_add(1);
                        self.persist_transcript(
                            project,
                            run,
                            attempt,
                            transcript_sequence,
                            result_message.clone(),
                            lease.fence,
                            operation_ref.clone(),
                        )
                        .await?;
                        committed_turn = true;
                        compaction_history.push(result_message.clone());
                        conversation.push(result_message);
                        if blocked_before_dispatch {
                            continue;
                        }
                        if uncertain {
                            provider_error = Some(RuntimeError::EffectOutcomeUncertain);
                            break;
                        }
                        let feedback = self
                            .run_post_tool_use_hooks(
                                &context,
                                attempt,
                                &effective_call,
                                &outcome,
                                &mut transcript_sequence,
                                cancellation.clone(),
                                operation_ref.clone(),
                            )
                            .await?;
                        protected_context.extend(feedback.iter().cloned());
                        conversation.extend(feedback);
                        match tool_failure_loop.observe(&effective_call, &outcome) {
                            tool_failure_loop::FailureAction::None => {}
                            tool_failure_loop::FailureAction::Warn => {
                                let warning = Message::new(
                                    MessageId::new(),
                                    Role::System,
                                    vec![ContentBlock::Text {
                                        text: "LOOP_PROTECTION_WARNING: this exact tool call has failed three times with the same error. Diagnose the cause or change the call. Do not retry it unchanged.".to_owned(),
                                    }],
                                );
                                protected_context.push(warning.clone());
                                conversation.push(warning);
                            }
                            tool_failure_loop::FailureAction::Block => {
                                let notice = Message::new(
                                    MessageId::new(),
                                    Role::System,
                                    vec![ContentBlock::Text {
                                        text: "LOOP_PROTECTION_BLOCK: this exact tool name and arguments are blocked for the rest of this user request. Use different arguments or another approach.".to_owned(),
                                    }],
                                );
                                protected_context.push(notice.clone());
                                conversation.push(notice);
                            }
                        }
                    }
                    if provider_error.is_some() {
                        break;
                    }
                    turn_loop.record_tool_round();
                }
                Ok(())
            }
            .await;
            if let Err(error) = generation_result {
                provider_error = Some(error);
            }
            let finalization_guard = finalization.lock().await;
            let cancelled = cancellation.is_cancelled();
            let cancellation_committed = active_run.cancellation_committed.load(Ordering::Acquire);
            let provider_cancelled = matches!(
                provider_error.as_ref(),
                Some(RuntimeError::Provider(ProviderError::Cancelled))
            );
            let effect_uncertain =
                matches!(provider_error, Some(RuntimeError::EffectOutcomeUncertain));
            let takeover_finished = stopped_for_takeover && !cancelled && !provider_cancelled;
            let was_cancelled = cancelled || provider_cancelled || stopped_for_takeover;
            let mut completed = provider_error.is_none();
            let mut finalization_error = None;

            let may_fallback = route_plan.is_some()
                && route_index + 1 < candidate_routes.len()
                && !was_cancelled
                && !cancellation_committed
                && !effect_uncertain
                && !committed_turn
                && provider_error.as_ref().is_some_and(|error| {
                    matches!(
                        error,
                        RuntimeError::Provider(provider_error)
                            if matches!(
                                provider_error.failure_kind(),
                                hull_providers::FailureKind::RateLimited
                                    | hull_providers::FailureKind::Transient
                            )
                    )
                });
            let mut attempt_settled_for_fallback = false;
            if may_fallback {
                let cost = (!usage_aggregation_overflowed && every_provider_turn_reported_usage)
                    .then_some(tokens)
                    .flatten()
                    .and_then(|usage| calculate_usage_cost(&provider.name, &route.model, usage));
                let usage = UsageRecord {
                    report_key: format!("provider-attempt-{route_index}"),
                    run,
                    attempt,
                    scope,
                    seat: owner,
                    route: UsageRoute {
                        provider: provider.name.clone(),
                        model: route.model.clone(),
                        price_catalog_revision: Some(PRICE_CATALOG_REVISION.to_owned()),
                    },
                    tokens,
                    cost,
                    status: if tokens.is_some() {
                        UsageStatus::ProviderReported
                    } else {
                        UsageStatus::Unknown
                    },
                    terminal_reason: TerminalReason::Failed,
                };
                let operation = operation_ref.clone();
                if let Err(error) = self
                    .store_call(move |store| {
                        store.record_usage(CommandId::new(), usage, lease.fence, &operation)
                    })
                    .await
                {
                    finalization_error.get_or_insert(error);
                }
                if finalization_error.is_none() {
                    let failed_attempt = attempt;
                    let operation = operation_ref.clone();
                    if let Err(error) = self
                        .store_call(move |store| {
                            store.transition_attempt(
                                CommandId::new(),
                                run,
                                failed_attempt,
                                AttemptState::Failed,
                                lease.fence,
                                &operation,
                            )
                        })
                        .await
                    {
                        finalization_error.get_or_insert(error);
                    } else {
                        attempt_settled_for_fallback = true;
                    }
                }
                if finalization_error.is_none() && !cancellation.is_cancelled() {
                    let (next_attempt, next_route, next_provider) =
                        &candidate_routes[route_index + 1];
                    let next_snapshot = AttemptRouteSnapshot {
                        provider: next_provider.name.clone(),
                        route: next_route.id.as_str().to_owned(),
                        model: next_route.model.clone(),
                        source_revision: route_source.clone(),
                        credential_ref: None,
                    };
                    let next_attempt_id = *next_attempt;
                    let operation = operation_ref.clone();
                    match self
                        .store_call(move |store| {
                            store.validate_owner(
                                lease.fence,
                                Timestamp::from_utc(chrono::Utc::now()),
                            )?;
                            store.start_attempt(
                                CommandId::new(),
                                run,
                                next_attempt_id,
                                next_snapshot,
                                lease.fence,
                                &operation,
                            )
                        })
                        .await
                    {
                        Ok(_) => {
                            let next_active = ActiveRun {
                                cancellation: cancellation.clone(),
                                fence: lease.fence,
                                attempt: Some(next_attempt_id),
                                cancellation_committed: active_run.cancellation_committed.clone(),
                                terminal_persisted: active_run.terminal_persisted.clone(),
                                finalization: active_run.finalization.clone(),
                                operation: operation_owner.clone(),
                            };
                            if let Ok(mut active) = self.inner.active.lock() {
                                active.insert(run, next_active);
                            } else {
                                finalization_error.get_or_insert(RuntimeError::StoreWorkerFailed);
                            }
                        }
                        Err(error) => {
                            finalization_error.get_or_insert(error);
                        }
                    }
                }
                if finalization_error.is_none() && !cancellation.is_cancelled() {
                    drop(finalization_guard);
                    continue;
                }
            }

            if completed && !was_cancelled {
                transcript_sequence = transcript_sequence.saturating_add(1);
                let message = Message::new(
                    MessageId::new(),
                    Role::Assistant,
                    vec![ContentBlock::Text {
                        text: final_text.clone(),
                    }],
                );
                if let Err(error) = self
                    .persist_transcript(
                        project,
                        run,
                        attempt,
                        transcript_sequence,
                        message,
                        lease.fence,
                        operation_ref.clone(),
                    )
                    .await
                {
                    completed = false;
                    finalization_error = Some(error);
                }
            }
            if completed
                && !was_cancelled
                && finalization_error.is_none()
                && !default_system_is_persisted
                && let Err(error) = self
                    .persist_transcript(
                        project,
                        run,
                        attempt,
                        0,
                        default_system_message.clone(),
                        lease.fence,
                        operation_ref.clone(),
                    )
                    .await
            {
                completed = false;
                finalization_error = Some(error);
            }

            let terminal_reason = if was_cancelled {
                TerminalReason::Cancelled
            } else if effect_uncertain {
                TerminalReason::Interrupted
            } else if completed {
                TerminalReason::Completed
            } else {
                TerminalReason::Failed
            };
            if !attempt_settled_for_fallback {
                let cost = (!usage_aggregation_overflowed && every_provider_turn_reported_usage)
                    .then_some(tokens)
                    .flatten()
                    .and_then(|usage| calculate_usage_cost(&provider_name, &model_name, usage));
                let usage = UsageRecord {
                    report_key: "provider-final".to_owned(),
                    run,
                    attempt,
                    scope,
                    seat: owner,
                    route: UsageRoute {
                        provider: provider_name,
                        model: model_name,
                        price_catalog_revision: Some(PRICE_CATALOG_REVISION.to_owned()),
                    },
                    tokens,
                    cost,
                    status: if tokens.is_some() {
                        UsageStatus::ProviderReported
                    } else {
                        UsageStatus::Unknown
                    },
                    terminal_reason,
                };
                let operation = operation_ref.clone();
                if let Err(error) = self
                    .store_call(move |store| {
                        store.record_usage(CommandId::new(), usage, lease.fence, &operation)
                    })
                    .await
                {
                    completed = false;
                    finalization_error.get_or_insert(error);
                }
            }

            if cancellation_committed {
                // Cancellation already persisted the terminal state.
            } else if attempt_settled_for_fallback {
                let terminal_state = if was_cancelled {
                    RunState::Cancelled
                } else if effect_uncertain {
                    RunState::Uncertain
                } else {
                    RunState::Failed
                };
                let operation = operation_ref.clone();
                match self
                    .store_call(move |store| {
                        store.transition_run(
                            CommandId::new(),
                            run,
                            terminal_state,
                            lease.fence,
                            &operation,
                        )
                    })
                    .await
                {
                    Ok(_) => {
                        active_run.terminal_persisted.store(true, Ordering::Release);
                    }
                    Err(error) => {
                        finalization_error.get_or_insert(error);
                    }
                }
            } else {
                let attempt_state = if was_cancelled {
                    AttemptState::Cancelled
                } else if effect_uncertain {
                    AttemptState::Interrupted
                } else if completed {
                    AttemptState::Completed
                } else {
                    AttemptState::Failed
                };
                let operation = operation_ref.clone();
                let attempt_transition = self
                    .store_call(move |store| {
                        store.transition_attempt(
                            CommandId::new(),
                            run,
                            attempt,
                            attempt_state,
                            lease.fence,
                            &operation,
                        )
                    })
                    .await;
                match attempt_transition {
                    Err(error) => {
                        finalization_error.get_or_insert(error);
                    }
                    Ok(_attempt_receipt) => {
                        let terminal_state = if was_cancelled {
                            RunState::Cancelled
                        } else if effect_uncertain {
                            RunState::Uncertain
                        } else if completed && finalization_error.is_none() {
                            RunState::Completed
                        } else {
                            RunState::Failed
                        };
                        let operation = operation_ref.clone();
                        match self
                            .store_call(move |store| {
                                store.transition_run(
                                    CommandId::new(),
                                    run,
                                    terminal_state,
                                    lease.fence,
                                    &operation,
                                )
                            })
                            .await
                        {
                            Ok(_) => {
                                active_run.terminal_persisted.store(true, Ordering::Release);
                            }
                            Err(error) => {
                                finalization_error.get_or_insert(error);
                            }
                        }
                    }
                }
            }
            heartbeat.stop().await;
            let release_holder = holder_for_lease;
            let operation = operation_ref.clone();
            if let Err(error) = self
                .store_call(move |store| {
                    store.release_owner(lease.fence, &release_holder, &operation)
                })
                .await
            {
                finalization_error.get_or_insert(error);
            }

            if finalization_error.is_none()
                && let Err(error) = operation_owner.complete_generation(self).await
            {
                // An uncertain run is deliberately not completable: Store leaves the project
                // closed for recovery and reports either a non-quiescent run or unresolved work.
                let durable_uncertainty_blocks_completion = effect_uncertain
                    && matches!(
                        &error,
                        RuntimeError::Store(
                            StoreError::OperationNotQuiescent | StoreError::RecoveryBlocked
                        )
                    );
                if !durable_uncertainty_blocks_completion {
                    return Err(error);
                }
            }
            if was_cancelled && !takeover_finished {
                return Err(RuntimeError::Provider(ProviderError::Cancelled));
            }
            if let Some(error) = finalization_error {
                return Err(error);
            }
            if let Some(error) = provider_error {
                return Err(error);
            }
            return Ok(GenerateOutcome::Submitted(if retry_interrupted {
                start_receipt
            } else {
                admission_receipt
            }));
        }
        Err(RuntimeError::Provider(ProviderError::Transient))
    }

    async fn project_skill_registration(&self, project: ProjectId) -> Option<ToolRegistration> {
        let registration = self
            .inner
            .project_host_contexts
            .read()
            .ok()
            .and_then(|contexts| {
                contexts
                    .get(&project)
                    .and_then(|context| context.tools.get("skill").cloned())
            })
            .or_else(|| {
                self.inner
                    .tools
                    .get(&(Some(project), "skill".to_owned()))
                    .cloned()
            })
            .or_else(|| self.inner.tools.get(&(None, "skill".to_owned())).cloned())
            .or_else(|| {
                self.inner
                    .tools
                    .values()
                    .find(|registration| matches!(registration.backend, ToolBackend::Skill { .. }))
                    .cloned()
            })?;
        if self
            .inner
            .project_host_contexts
            .read()
            .is_ok_and(|contexts| contexts.contains_key(&project))
            || self
                .inner
                .tools
                .contains_key(&(Some(project), "skill".to_owned()))
            || self.inner.tools.contains_key(&(None, "skill".to_owned()))
        {
            return Some(registration);
        }
        let ToolBackend::Skill { user_root, .. } = &registration.backend else {
            return None;
        };
        let root = self.project_roster(project, 1).await.ok()?.project.root?;
        let root = std::fs::canonicalize(root).ok()?;
        Some(ToolRegistration::skill_for_project(
            project,
            &root,
            user_root.clone(),
        ))
    }

    async fn skill_model_index(&self, project: ProjectId) -> Option<String> {
        let registration = self.project_skill_registration(project).await?;
        let ToolBackend::Skill {
            project_root: registered_project_root,
            user_root,
        } = &registration.backend
        else {
            return None;
        };
        let roster = self.project_roster(project, 1).await.ok()?;
        let project_root = registered_project_root
            .as_ref()
            .filter(|(registered_project, _)| *registered_project == project)
            .map(|(_, root)| root.as_path())
            .or(roster.project.root.as_deref().map(Path::new));
        let mut index = SkillRegistry::discover(project_root, user_root.as_deref()).model_index();
        if user_root.is_none() {
            index.push_str(
                "\nUser-level skills are unavailable because HOME is not set. Set HOME to enable them.\n",
            );
        }
        Some(index)
    }

    async fn cleanup_failed_attempt_admission(
        &self,
        project: ProjectId,
        run: RunId,
        attempt: AttemptId,
        fence: OwnerFence,
        holder: String,
        operation: crate::project_operation::ProjectOperationOwner,
    ) -> Result<(), RuntimeError> {
        let operation_ref = operation.reference();
        let mut attempt_was_persisted = false;
        let cleanup_result = async {
            let snapshot = self
                .store_call(move |store| store.generation_retry_snapshot(project, run, attempt))
                .await?;
            let Some(run_record) = snapshot.run else {
                return Ok(());
            };
            if let Some(attempt_record) = snapshot.requested_attempt {
                attempt_was_persisted = true;
                operation.bind_generation(run, attempt)?;
                if attempt_record.state == AttemptState::Running {
                    let operation = operation_ref.clone();
                    self.store_call(move |store| {
                        store.transition_attempt(
                            CommandId::new(),
                            run,
                            attempt,
                            AttemptState::Failed,
                            fence,
                            &operation,
                        )
                    })
                    .await?;
                }
            }
            if run_record.state == RunState::Running {
                let operation = operation_ref.clone();
                self.store_call(move |store| {
                    store.transition_run(CommandId::new(), run, RunState::Failed, fence, &operation)
                })
                .await?;
            }
            Ok::<(), RuntimeError>(())
        }
        .await;
        let release_result = self
            .store_call({
                let operation = operation_ref.clone();
                move |store| store.release_owner(fence, &holder, &operation)
            })
            .await;
        cleanup_result?;
        release_result?;
        if attempt_was_persisted {
            operation.complete_generation(self).await?;
        } else {
            operation
                .complete_rejected_run_admission(self, run, attempt)
                .await?;
        }
        Ok(())
    }

    async fn store_call<T, F>(&self, operation: F) -> Result<T, RuntimeError>
    where
        T: Send + 'static,
        F: FnOnce(Store) -> Result<T, StoreError> + Send + 'static,
    {
        self.store_call_with_runtime_error(move |store| {
            operation(store).map_err(RuntimeError::Store)
        })
        .await
    }

    async fn store_call_with_runtime_error<T, F>(&self, operation: F) -> Result<T, RuntimeError>
    where
        T: Send + 'static,
        F: FnOnce(Store) -> Result<T, RuntimeError> + Send + 'static,
    {
        self.inner
            .in_flight_store_calls
            .fetch_add(1, Ordering::AcqRel);
        let store_call_guard = StoreCallGuard {
            inner: self.inner.clone(),
        };
        let permit = self
            .inner
            .store_permits
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| RuntimeError::ShuttingDown)?;
        let store = self
            .inner
            .store
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .as_ref()
            .cloned()
            .ok_or(RuntimeError::ShuttingDown)?;
        tokio::task::spawn_blocking(move || {
            let _store_call_guard = store_call_guard;
            let _permit = permit;
            operation(store)
        })
        .await
        .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }

    /// Runs blocking non-Store work under the same shutdown accounting as Store workers.
    /// The guard lives inside the blocking closure, so cancelling this async caller cannot make
    /// shutdown believe the worker has drained while filesystem work is still running.
    async fn blocking_call<T, F>(&self, operation: F) -> Result<T, RuntimeError>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T, RuntimeError> + Send + 'static,
    {
        self.inner
            .in_flight_store_calls
            .fetch_add(1, Ordering::AcqRel);
        let worker_guard = StoreCallGuard {
            inner: self.inner.clone(),
        };
        tokio::task::spawn_blocking(move || {
            let _worker_guard = worker_guard;
            operation()
        })
        .await
        .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }

    async fn run_terminal_state(
        &self,
        project: ProjectId,
        run: RunId,
        mut cursor: EventCursor,
    ) -> Result<Option<RunState>, RuntimeError> {
        let mut state = None;
        loop {
            let page = self
                .store_call(move |store| store.events_after(project, cursor, 1_000))
                .await?;
            if page.events.is_empty() || page.next_cursor <= cursor {
                return Ok(state);
            }
            for envelope in page.events {
                if let hull_core::DomainEvent::RunTransitioned {
                    run: event_run,
                    state: event_state,
                } = envelope.event
                    && event_run == run
                {
                    state = Some(event_state);
                }
            }
            cursor = page.next_cursor;
        }
    }

    async fn attempt_terminal_state(
        &self,
        project: ProjectId,
        attempt: AttemptId,
        mut cursor: EventCursor,
    ) -> Result<Option<AttemptState>, RuntimeError> {
        let mut state = None;
        loop {
            let page = self
                .store_call(move |store| store.events_after(project, cursor, 1_000))
                .await?;
            if page.events.is_empty() || page.next_cursor <= cursor {
                return Ok(state);
            }
            for envelope in page.events {
                if let hull_core::DomainEvent::AttemptTransitioned {
                    attempt: event_attempt,
                    state: event_state,
                    ..
                } = envelope.event
                    && event_attempt == attempt
                {
                    state = Some(event_state);
                }
            }
            cursor = page.next_cursor;
        }
    }

    fn start_lease_heartbeat(
        &self,
        fence: OwnerFence,
        holder: String,
        cancellation: CancellationToken,
        operation: hull_store::ProjectOperationRef,
    ) -> LeaseHeartbeat {
        let runtime = self.clone();
        let stop = CancellationToken::new();
        let stop_task = stop.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = stop_task.cancelled() => return,
                    () = tokio::time::sleep(std::time::Duration::from_secs(OWNER_RENEW_INTERVAL_SECONDS)) => {}
                }
                let holder = holder.clone();
                let operation = operation.clone();
                let renewed = runtime
                    .store_call(move |store| {
                        let expires_at = Timestamp::from_utc(
                            chrono::Utc::now() + chrono::Duration::seconds(OWNER_LEASE_SECONDS),
                        );
                        store.renew_owner(fence, &holder, expires_at, &operation)
                    })
                    .await;
                if renewed.is_err() {
                    // The generation must stop if its persisted ownership can no longer be
                    // renewed. Its fenced terminal writes will then fail rather than claim a
                    // result after ownership moved elsewhere.
                    cancellation.cancel();
                    return;
                }
            }
        });
        LeaseHeartbeat {
            stop,
            task: Some(task),
        }
    }
}

pub(crate) use transcript_artifacts::{
    CheckpointArtifactReadError, read_checkpoint_artifact_beneath, verify_private_artifact_beneath,
    write_artifact, write_private_artifact_beneath,
};

fn has_hook_completion(messages: &[Message]) -> bool {
    messages.iter().any(|message| {
        message.role() == Role::System
            && message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text }
                    if text.starts_with("hull_hook.SessionStartComplete:"))
            })
    })
}

fn hook_diagnostic_message(source: &str, detail: &str) -> Message {
    Message::new(
        MessageId::new(),
        Role::System,
        vec![ContentBlock::Text {
            text: format!("Hook diagnostic from {source}: {detail}"),
        }],
    )
}

fn latest_user_prompt(messages: &[Message]) -> Option<String> {
    messages.iter().rev().find_map(|message| {
        if message.role() != Role::User {
            return None;
        }
        let text = message
            .content()
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        (!text.trim().is_empty()).then_some(text)
    })
}

const fn tool_outcome_class(outcome: &ToolOutcome) -> &'static str {
    match outcome {
        ToolOutcome::Success { .. } => "success",
        ToolOutcome::Error { .. } => "error",
        ToolOutcome::Denied { .. } => "denied",
        ToolOutcome::Unknown { .. } => "unknown",
        ToolOutcome::Cancelled => "cancelled",
    }
}

async fn close_mcp_sessions(sessions: &[Arc<McpSession>]) -> Result<(), McpError> {
    let mut first_error = None;
    for session in sessions {
        if let Err(error) = session.close().await
            && first_error.is_none()
        {
            first_error = Some(error);
        }
    }
    first_error.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests;
