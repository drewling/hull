//! Headless Runtime facade for durable provider generation and brokered tools.
//!
//! The Store is synchronous. Every call is run on Tokio's blocking pool behind a bounded
//! semaphore so `SQLite` never blocks an async executor thread. Provider output is provisional
//! until its artifact and transcript reference are committed.

use futures_util::StreamExt;
pub mod auth;
mod auto_seat;
pub mod cli;
pub mod commands;
pub mod diagnostics;
mod generation_payload;
mod hooks;
pub mod host_config;
pub mod lifecycle;
mod presence;
mod project_apply_patch;
mod project_edit;
mod project_events;
mod project_list_dir;
mod project_mcp_config;
mod project_mutation;
mod project_search;
mod project_undo;
mod provider_tool_call;
mod routine_scheduler;
mod routine_scheduler_task;
mod routines;
mod seat_view;
mod shell;
pub mod skills;
pub mod terminal;
mod todo;
mod tool_schema;
mod turn_loop;
mod user_model;
mod web_fetch;
mod web_search;
mod workflows;
pub use auto_seat::eligible_seat_ids;
pub use host_config::{
    ConfiguredRouteSummary, HostMcpConfigError, HostProviderConfigError, HostProviderRouteSettings,
    HostProviderRoutes, OAuthRouteProfile, OpenHostRuntime, OpenHostRuntimeError,
    ProviderRequestDefaults, configured_oauth_profiles, host_provider_routes_path,
    initialize_host_provider_routes, load_host_provider_routes, open_host_runtime,
};
pub use hull_core::{
    AwayIntervalId, AwayPolicy, AwayPolicyRevision, BriefingCursor, BriefingPage, CommandId,
    LearningControls, ModelScope, ModelStateRevision, PresenceMode, SetPresenceInput, UserModelId,
    WorkExecutionInputPin, WorkExecutionInputV1,
};
pub use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, CredentialRef, Provider,
    ProviderError, ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream,
    Route, RouteCapabilities, RouteId,
};
pub use project_events::ProjectEventSubscription;
pub use project_undo::{ProjectUndoConflict, ProjectUndoResult};
pub use routine_scheduler_task::SchedulerClock;
pub use routines::AuthoredRoutineInput;
pub use routines::RoutineNextRunPreview;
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
mod tools;
pub use hull_store::{
    AdmitScheduledOccurrenceInput, AdmitScheduledOccurrenceOutcome, AdoptImportedEvidenceInput,
    AdvanceDecisionRouteInput, AnswerDecisionInput, CancelDecisionInput, CommitReceipt,
    CorrectUserModelEvidenceInput, CreateDecisionInput, CreateMissionInput, CreateRoutineInput,
    CreateSliceInput, CreateWorkInput, DecisionHistoryCursor, DecisionHistoryPage,
    DecisionInboxAfter, DecisionInboxCursor, DecisionInboxFilter, DecisionInboxPage,
    DecisionModelProposalReceipt, DecisionNotification, DecisionNotificationEligibility,
    DecisionNotificationKind, DecisionOutboxCursor, DecisionOutboxPage, DeleteRoutineInput,
    EditRoutineInput, EnsureNativeSeatReceipt, EventPage, EvidenceEpisodePage, EvidencePageCursor,
    HeldDeliveryCursor, HeldDeliveryInput, HeldDeliveryPage, ImportedEvidenceSource,
    ModelSourcePage, ModelSourcePageCursor, ProjectListItem, ProjectListPage,
    ProjectMissionSnapshot, ProjectRecord, ProjectRoster, ProposalTerminalTransition,
    RemoveModelSourceInput, ReplaceSeatTodoPlanInput, RetireHeldDeliveryInput, RoutineLastRun,
    RoutineLastRunState, RoutineListItem, RoutineListPage, RoutineSchedulerPage,
    RunRoutineNowInput, RunRoutineNowOutcome, SeatTurnLimit, SetRoutinePausedInput, Store,
    StoreError, UserModelSnapshot, WakeIntent, WorkSnapshot,
};
pub use tools::{
    McpRegistrationError, McpServerRegistration, McpTransportConfig, ProcessLimits, RuntimeTool,
    ToolExecutionContext, ToolFailure, ToolFuture, ToolRegistration, ToolRegistrationError,
};

use hull_core::{
    Actor, ArtifactRef, AttemptId, AttemptRouteSnapshot, AttemptState, CacheWriteDetails,
    ContentBlock, ContentHash, DecisionId, EffectId, EventCursor, McpCall, Message, MessageId,
    OwnerFence, ProjectId, ProjectRelativePath, QueueItemId, Role, RunContext, RunId, RunState,
    Scope, SeatId, SourceRevision, TaskId, TerminalReason, Timestamp, TokenUsage, ToolCall,
    ToolCallId, ToolOutcome, ToolResult, UsageRecord, UsageRoute, UsageStatus, WakeId,
};
use hull_mcp::{EffectBroker, InvocationError, McpError, McpSession};
use hull_providers::{
    PRICE_CATALOG_REVISION, ProviderEffort, ProviderRateLimitWindow, calculate_usage_cost,
};
use hull_store::{
    GeneratePayloadHashV1, HumanControlLease, LifecyclePreconditions, OwnerLease,
    SeatLifecycleState, SnapshotWithCursor, StartupSnapshot, WakeClaim, WakeFailure, WakeState,
    WakeStopReason,
};
use lifecycle::{IdleBlockers, IdleDecision, IdlePolicy, WakeBackoffPolicy, WakeRetryDecision};
use project_mutation::ProjectMutationContext;
use skills::SkillRegistry;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ffi::OsString,
    fs::{self, File, OpenOptions},
    future::Future,
    io::{Read, Write},
    path::{Path, PathBuf},
    pin::Pin,
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use thiserror::Error;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command as TokioCommand,
    sync::{Mutex as AsyncMutex, Notify, Semaphore, broadcast},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;
use tools::ToolBackend;

const STORE_CONCURRENCY: usize = 4;
const OWNER_LEASE_SECONDS: i64 = 300;
const OWNER_RENEW_INTERVAL_SECONDS: u64 = 60;
const PROVISIONAL_CAPACITY: usize = 128;
const MAX_ROUTE_ATTEMPTS: usize = 4;
const DEFAULT_PROJECT_SHELL_TIMEOUT_SECONDS: u64 = 10 * 60;
const MAX_PROJECT_SHELL_TIMEOUT_SECONDS: u64 = 24 * 60 * 60;
const DEFAULT_SEAT_SYSTEM_PROMPT: &str = "Never do any of these without asking the user first: spend money, send anything client-facing, do irreversible harm outside the project, or send data to providers or sources the user did not configure.";

#[cfg(test)]
mod fallback_shutdown_regression {
    use super::*;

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

const ROUTE_SET_DEADLINE_SECONDS: u64 = 120;
const DEFAULT_STARTUP_RECOVERY_LIMIT: usize = 10_000;
const MAX_PROJECT_FILE_BYTES: usize = 1_048_576;
/// Stable public receipt returned by accepted commands.
pub type CommandReceipt = CommitReceipt;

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
    #[error("seat turn limit must be greater than zero")]
    InvalidSeatTurnLimit,
    #[error("tool execution outcome is uncertain and requires reconciliation")]
    EffectOutcomeUncertain,
    #[error("provider stream output could not be durably written")]
    ArtifactWrite,
    #[error("committed transcript history could not be read or verified")]
    TranscriptRead,
    #[error("blocking Store worker failed")]
    StoreWorkerFailed,
    #[error("Generate command payload could not be encoded")]
    CommandPayloadEncoding,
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

/// Trusted host configuration and durable wake identity for one automatic work dispatch.
#[derive(Clone, Debug)]
pub struct WakeDispatchInput {
    pub project: ProjectId,
    pub wake: WakeIntent,
    pub claim_command_id: CommandId,
    pub generate_command_id: CommandId,
    pub holder: String,
    pub now: Timestamp,
    pub expires_at: Timestamp,
    pub route: RouteId,
    pub route_source: SourceRevision,
    pub effort: Option<ProviderEffort>,
    pub max_output_tokens: Option<u32>,
}

/// Why a wake cannot currently be dispatched without changing durable wake state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeUnavailableReason {
    ExecutorUnavailable,
    MissingWorkInput,
    InvalidWorkInput,
    RouteUnavailable,
}

/// Result of checking and dispatching one pending wake.
#[derive(Clone, Debug)]
pub enum WakeDispatchOutcome {
    Dispatched {
        wake: WakeId,
        receipt: CommitReceipt,
    },
    Unavailable {
        wake: WakeId,
        reason: WakeUnavailableReason,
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

/// Current in-memory rate-limit view for one configured OAuth route.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderUsageSnapshot {
    pub provider_id: ProviderId,
    pub provider_name: String,
    pub route_id: RouteId,
    /// OAuth subscription plan quota is not exposed by this snapshot.
    pub plan_name: Option<String>,
    pub windows: Vec<ProviderUsageWindow>,
}

/// A documented request-rate or token-rate window, or Unknown when response headers were absent.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderUsageWindow {
    pub label: String,
    pub used_fraction: Option<f32>,
    pub resets_at_unix_seconds: Option<u64>,
}

#[derive(Clone)]
struct ActiveRun {
    cancellation: CancellationToken,
    fence: OwnerFence,
    attempt: Option<AttemptId>,
    cancellation_committed: Arc<AtomicBool>,
    terminal_persisted: Arc<AtomicBool>,
    finalization: Arc<AsyncMutex<()>>,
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

struct RuntimeOperationGuard {
    inner: Arc<RuntimeInner>,
}

impl Drop for RuntimeOperationGuard {
    fn drop(&mut self) {
        self.inner
            .active_public_operations
            .fetch_sub(1, Ordering::AcqRel);
        self.inner.changed.notify_waiters();
    }
}

struct LeaseHeartbeat {
    stop: CancellationToken,
    task: Option<JoinHandle<()>>,
}

struct ProviderTurn {
    text: String,
    tokens: Option<TokenUsage>,
    tool_calls: Vec<ToolCall>,
}

struct ProcessRunConfig {
    project: ProjectId,
    root: PathBuf,
    executable: PathBuf,
    fixed_args: Vec<String>,
    stdin_data: Option<String>,
    timeout: std::time::Duration,
    environment: Vec<(OsString, OsString)>,
    max_input_bytes: usize,
    max_output_bytes: usize,
    capture_error_output: bool,
}

enum ProcessWait {
    Exited(std::io::Result<std::process::ExitStatus>),
    Cancelled,
    TimedOut,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ToolDispatchMode {
    Enabled,
    Disabled,
}

struct StartedToolCall {
    provider_call_id: hull_core::ProviderCallId,
    name: String,
    argument_fragments: String,
    complete: Option<ToolCall>,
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
    routes: HashMap<RouteId, Route>,
    providers: HashMap<ProviderId, ProviderRegistration>,
    provider_rate_limits: Mutex<HashMap<RouteId, Vec<ProviderRateLimitWindow>>>,
    tools: HashMap<(Option<ProjectId>, String), ToolRegistration>,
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
}

struct HookExecutionSpec<'a> {
    paths: &'a hooks::HookConfigPaths,
    handler: &'a hooks::HookHandler,
    context: &'a RunContext,
    attempt: AttemptId,
    event_input: serde_json::Value,
}

struct PreToolUseSpec<'a> {
    paths: &'a hooks::HookConfigPaths,
    context: &'a RunContext,
    attempt: AttemptId,
    schema: &'a serde_json::Value,
    call: ToolCall,
    sequence: &'a mut u64,
    cancellation: CancellationToken,
}

struct PreparedHookInvocation {
    call_id: ToolCallId,
    effect_id: EffectId,
    call_message: Message,
    stdin: String,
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
    /// Constructs a Runtime over a real Store, approved routes, provider adapters and artifact root.
    ///
    /// Duplicate route IDs or provider IDs are rejected. The artifact root is owned by the caller
    /// and must be a private application data directory.
    ///
    /// # Errors
    ///
    /// Returns [`RuntimeError::UnknownRoute`] when route or provider registrations contain
    /// duplicate IDs.
    pub fn new(
        store: Store,
        artifact_root: impl Into<PathBuf>,
        routes: Vec<Route>,
        providers: Vec<ProviderRegistration>,
    ) -> Result<Self, RuntimeError> {
        Self::new_with_tools(store, artifact_root, routes, providers, Vec::new())
    }

    /// Constructs a Runtime with immutable host-registered tools behind its sole dispatch broker.
    ///
    /// Tool implementations receive only a scoped invocation and cancellation token. The Runtime
    /// commits effect intent and dispatch admission before invoking them.
    ///
    /// # Errors
    ///
    /// Returns an error when routes, providers, or tool registrations contain duplicate or invalid
    /// identities, or when a registered tool schema uses constraints Runtime cannot enforce.
    pub fn new_with_tools(
        store: Store,
        artifact_root: impl Into<PathBuf>,
        routes: Vec<Route>,
        providers: Vec<ProviderRegistration>,
        tools: Vec<ToolRegistration>,
    ) -> Result<Self, RuntimeError> {
        Self::build_with_sessions(
            store,
            artifact_root,
            routes,
            providers,
            tools,
            Vec::new(),
            None,
        )
    }

    /// Connects project-scoped MCP servers and registers their discovered tools behind the
    /// Runtime's existing durable effect broker. Session handles remain private to Runtime.
    ///
    /// # Errors
    /// Returns an error if a server cannot connect or discover tools, or if Runtime registrations
    /// contain duplicate or invalid identities.
    pub async fn new_with_mcp_servers(
        store: Store,
        artifact_root: impl Into<PathBuf>,
        routes: Vec<Route>,
        providers: Vec<ProviderRegistration>,
        tools: Vec<ToolRegistration>,
        servers: Vec<McpServerRegistration>,
    ) -> Result<Self, RuntimeError> {
        Self::new_with_mcp_servers_and_hooks(
            store,
            artifact_root,
            routes,
            providers,
            tools,
            servers,
            None,
        )
        .await
    }

    pub(crate) async fn new_with_mcp_servers_and_hooks(
        store: Store,
        artifact_root: impl Into<PathBuf>,
        routes: Vec<Route>,
        providers: Vec<ProviderRegistration>,
        mut tools: Vec<ToolRegistration>,
        servers: Vec<McpServerRegistration>,
        hook_config_paths: Option<hooks::HookConfigPaths>,
    ) -> Result<Self, RuntimeError> {
        let mut sessions = Vec::with_capacity(servers.len());
        let mut session_keys = HashSet::new();
        for registration in servers {
            if !session_keys.insert(registration.key.clone()) {
                let _ = close_mcp_sessions(&sessions).await;
                return Err(RuntimeError::McpSetup);
            }
            let connected = match registration.transport {
                McpTransportConfig::Stdio(server) => {
                    McpSession::connect_stdio(registration.key, server, CancellationToken::new())
                        .await
                }
                McpTransportConfig::StreamableHttp {
                    endpoint,
                    bearer_token,
                } => {
                    McpSession::connect_http(
                        registration.key,
                        endpoint,
                        bearer_token,
                        CancellationToken::new(),
                    )
                    .await
                }
            };
            let Ok(session) = connected else {
                let _ = close_mcp_sessions(&sessions).await;
                return Err(RuntimeError::McpSetup);
            };
            let session = Arc::new(session);
            let Ok(schemas) = session.discover_tools().await else {
                let _ = session.close().await;
                let _ = close_mcp_sessions(&sessions).await;
                return Err(RuntimeError::McpSetup);
            };
            let Ok(catalog_bytes) = serde_json::to_vec(&schemas) else {
                let _ = session.close().await;
                let _ = close_mcp_sessions(&sessions).await;
                return Err(RuntimeError::InvalidToolRegistration);
            };
            let catalog_revision = ContentHash::sha256(&catalog_bytes);
            let project = session.key().project();
            tools.extend(schemas.into_iter().map(|schema| {
                ToolRegistration::mcp(project, session.clone(), catalog_revision.clone(), schema)
            }));
            sessions.push(session);
        }
        match Self::build_with_sessions(
            store,
            artifact_root,
            routes,
            providers,
            tools,
            sessions.clone(),
            hook_config_paths,
        ) {
            Ok(runtime) => Ok(runtime),
            Err(error) => {
                let _ = close_mcp_sessions(&sessions).await;
                Err(error)
            }
        }
    }

    fn build_with_sessions(
        store: Store,
        artifact_root: impl Into<PathBuf>,
        routes: Vec<Route>,
        providers: Vec<ProviderRegistration>,
        tools: Vec<ToolRegistration>,
        mcp_sessions: Vec<Arc<McpSession>>,
        hook_config_paths: Option<hooks::HookConfigPaths>,
    ) -> Result<Self, RuntimeError> {
        let mut tools = tools;
        let store = Arc::new(Mutex::new(Some(store)));
        tools.push(todo::tool_registration(store.clone())?);
        let mut route_map = HashMap::new();
        for route in routes {
            if route_map.insert(route.id.clone(), route).is_some() {
                return Err(RuntimeError::UnknownRoute);
            }
        }
        let mut provider_map = HashMap::new();
        for provider in providers {
            if provider_map.insert(provider.id.clone(), provider).is_some() {
                return Err(RuntimeError::UnknownRoute);
            }
        }
        let mut tool_map = HashMap::new();
        for tool in tools {
            let schema = tool.schema();
            let schema_bytes = serde_json::to_vec(&schema.schema)
                .map_err(|_| RuntimeError::InvalidToolRegistration)?;
            let name = schema.name.clone();
            let key = (tool.project_scope(), name.clone());
            let mcp_tool = matches!(&tool.backend, ToolBackend::Mcp { .. });
            if name.trim().is_empty()
                || schema.version == 0
                || schema.schema_hash != ContentHash::sha256(&schema_bytes)
                || !schema.schema.is_object()
                || (!mcp_tool && !tool_schema::supported_host_tool_schema(&schema.schema))
                || tool_map.insert(key, tool).is_some()
            {
                return Err(RuntimeError::InvalidToolRegistration);
            }
        }
        if tool_map.keys().any(|(project, name)| {
            project.is_none()
                && tool_map
                    .keys()
                    .any(|(scope, other)| scope.is_some() && name == other)
        }) {
            return Err(RuntimeError::InvalidToolRegistration);
        }
        let (provisional, _) = broadcast::channel(PROVISIONAL_CAPACITY);
        let (admitted, _) = broadcast::channel(PROVISIONAL_CAPACITY);
        Ok(Self {
            inner: Arc::new(RuntimeInner {
                store,
                artifact_root: artifact_root.into(),
                hook_config_paths,
                routes: route_map,
                providers: provider_map,
                provider_rate_limits: Mutex::new(HashMap::new()),
                tools: tool_map,
                project_file_reads: Mutex::new(project_edit::ReadLedger::default()),
                mcp_sessions,
                store_permits: Arc::new(Semaphore::new(STORE_CONCURRENCY)),
                active: Mutex::new(HashMap::new()),
                runtime_epoch: CommandId::new(),
                active_control: Mutex::new(HashMap::new()),
                issued_control_leases: Mutex::new(HashMap::new()),
                seat_control_observations: Mutex::new(HashMap::new()),
                reservations: Mutex::new(HashSet::new()),
                user_model_rewrites: Mutex::new(HashSet::new()),
                provisional,
                admitted,
                shutting_down: AtomicBool::new(false),
                changed: tokio::sync::Notify::new(),
                routine_scheduler_changed: Arc::new(tokio::sync::Notify::new()),
                routine_scheduler_task: Mutex::new(None),
                routine_scheduler_clock: Mutex::new(None),
                in_flight_store_calls: AtomicUsize::new(0),
                store_calls_changed: Notify::new(),
                active_public_operations: AtomicUsize::new(0),
                admission_gate: Mutex::new(()),
                startup_reconciled: AsyncMutex::new(HashSet::new()),
                terminals: Arc::new(terminal::TerminalRuntime::default()),
                shell_tasks: Arc::new(shell::ShellTasks::default()),
                terminal_input_gate: AsyncMutex::new(()),
                terminal_input_queue: Semaphore::new(16),
            }),
        })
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

    async fn submit_store_command(
        &self,
        command: RuntimeCommand,
    ) -> Result<CommandReceipt, RuntimeError> {
        match command {
            RuntimeCommand::CreateProject {
                command_id,
                project,
                name,
                root,
            } => self.create_project(command_id, project, name, root).await,
            RuntimeCommand::RenameProject {
                command_id,
                project,
                name,
            } => {
                self.store_call(move |store| store.rename_project(command_id, project, &name))
                    .await
            }
            RuntimeCommand::ArchiveProject {
                command_id,
                project,
                archived,
            } => {
                self.store_call(move |store| {
                    store.set_project_archived(command_id, project, archived)
                })
                .await
            }
            RuntimeCommand::ReorderProject {
                command_id,
                project,
                before,
            } => {
                self.store_call(move |store| store.reorder_project(command_id, project, before))
                    .await
            }
            RuntimeCommand::CreateSeat {
                command_id,
                project,
                seat,
                name,
                role,
            } => {
                self.store_call(move |store| {
                    store.create_seat(command_id, project, seat, &name, &role)
                })
                .await
            }
            RuntimeCommand::CreateTask {
                command_id,
                project,
                task,
                title,
                queue_item,
                owner,
            } => {
                self.store_call(move |store| {
                    store.create_task(command_id, project, task, &title, queue_item, owner)
                })
                .await
            }
            RuntimeCommand::SetWorkExecutionInput {
                command_id,
                project,
                task,
                actor,
                expected_revision,
                input,
            } => {
                self.set_work_execution_input(
                    command_id,
                    project,
                    task,
                    actor,
                    expected_revision,
                    input,
                )
                .await
            }
            RuntimeCommand::CreateDecision(input) => {
                self.store_call(move |store| store.create_decision(input))
                    .await
            }
            RuntimeCommand::AdvanceDecisionRoute(input) => {
                self.store_call(move |store| store.advance_decision_route(input))
                    .await
            }
            RuntimeCommand::AnswerDecision(input) => {
                self.store_call(move |store| store.answer_decision(input))
                    .await
            }
            RuntimeCommand::CancelDecision(input) => {
                self.store_call(move |store| store.cancel_decision(input))
                    .await
            }
            _ => unreachable!("submit_store_command only receives direct Store commands"),
        }
    }

    async fn set_work_execution_input(
        &self,
        command_id: CommandId,
        project: ProjectId,
        task: TaskId,
        actor: Actor,
        expected_revision: u64,
        input: ArtifactRef,
    ) -> Result<CommitReceipt, RuntimeError> {
        if actor != Actor::User {
            return Err(RuntimeError::Store(
                StoreError::WorkExecutionInputNotAuthorized,
            ));
        }
        let artifact_root = self.inner.artifact_root.clone();
        let artifact = input.clone();
        self.blocking_call(move || {
            workflows::read_work_execution_input(&artifact_root, project, &artifact)
        })
        .await?;
        self.store_call(move |store| {
            store.set_work_execution_input(
                command_id,
                project,
                task,
                actor,
                expected_revision,
                input,
            )
        })
        .await
    }

    async fn create_project(
        &self,
        command_id: CommandId,
        project: ProjectId,
        name: String,
        root: Option<PathBuf>,
    ) -> Result<CommitReceipt, RuntimeError> {
        let root = root
            .map(|path| {
                let canonical =
                    fs::canonicalize(path).map_err(|_| RuntimeError::InvalidProjectRoot)?;
                if !canonical.is_dir() || canonical.to_str().is_none() {
                    return Err(RuntimeError::InvalidProjectRoot);
                }
                Ok(canonical)
            })
            .transpose()?;
        self.store_call(move |store| match root {
            Some(root) => store.create_project_with_root(command_id, project, &name, &root),
            None => store.create_project(command_id, project, &name),
        })
        .await
    }

    /// Reads a bounded, coherent project roster through the blocking Store boundary.
    ///
    /// # Errors
    ///
    /// Returns a Store error if the project is absent or the requested limit is invalid, and a
    /// Runtime error if shutdown or Store worker admission prevents the read.
    pub async fn project_roster(
        &self,
        project: ProjectId,
        limit: usize,
    ) -> Result<ProjectRoster, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.project_roster(project, limit))
            .await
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

    /// Reads a bounded page of projects, ordered by active status and explicit order.
    ///
    /// # Errors
    ///
    /// Returns a Store error if the page limit or offset is invalid, and a Runtime error if
    /// shutdown or Store worker admission prevents the read.
    pub async fn list_projects(
        &self,
        offset: usize,
        limit: usize,
    ) -> Result<ProjectListPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.list_projects(offset, limit))
            .await
    }

    /// Reads one bounded decision inbox page for the host-authorized local-user context.
    ///
    /// # Errors
    ///
    /// Returns a Store error for an invalid page/cursor or missing authorized project, and a
    /// Runtime error if shutdown or Store worker admission prevents the read.
    pub async fn decision_inbox_page(
        &self,
        context: &DecisionReadContext,
        filter: DecisionInboxFilter,
        cursor: Option<DecisionInboxCursor>,
        limit: usize,
    ) -> Result<DecisionInboxPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let projects = context.authorized_projects.clone();
        self.store_call(move |store| {
            store.decision_inbox_page(Actor::User, &projects, filter, cursor, limit)
        })
        .await
    }

    /// Reads one bounded, project-scoped decision event history page.
    ///
    /// # Errors
    ///
    /// Returns a Store error for an invalid page/cursor, an unauthorized project, or a missing
    /// decision, and a Runtime error if shutdown or Store worker admission prevents the read.
    pub async fn decision_history_page(
        &self,
        context: &DecisionReadContext,
        project: ProjectId,
        decision: DecisionId,
        cursor: Option<DecisionHistoryCursor>,
        limit: usize,
    ) -> Result<DecisionHistoryPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let projects = context.authorized_projects.clone();
        self.store_call(move |store| {
            store.decision_history_page(Actor::User, &projects, project, decision, cursor, limit)
        })
        .await
    }

    /// Reads one bounded metadata-only notification page for the host-authorized local-user context.
    ///
    /// # Errors
    ///
    /// Returns a Store error for an invalid page/cursor or missing authorized project, and a
    /// Runtime error if shutdown or Store worker admission prevents the read.
    pub async fn decision_outbox_page(
        &self,
        context: &DecisionReadContext,
        cursor: Option<DecisionOutboxCursor>,
        limit: usize,
    ) -> Result<DecisionOutboxPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let projects = context.authorized_projects.clone();
        self.store_call(move |store| {
            store.decision_outbox_page(Actor::User, &projects, cursor, limit)
        })
        .await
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
                store.startup_snapshot(snapshot_project, DEFAULT_STARTUP_RECOVERY_LIMIT)
            })
            .await?;
        let interrupted = snapshot
            .runs
            .iter()
            .find(|record| record.context.run == run && record.state == RunState::Interrupted);
        let attempt_already_exists = snapshot
            .attempts
            .iter()
            .any(|record| record.run == run && record.attempt == attempt);
        if let Some(record) = interrupted.filter(|_| !attempt_already_exists) {
            if tool_dispatch == ToolDispatchMode::Disabled {
                return Err(RuntimeError::StartupReconciliationRequired);
            }
            let context = &record.context;
            let prior_route = snapshot
                .attempts
                .iter()
                .rev()
                .find(|record| record.run == run)
                .map(|record| &record.route);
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
            .store_call(move |store| {
                store.startup_snapshot(project, DEFAULT_STARTUP_RECOVERY_LIMIT)
            })
            .await?;
        let run_record = snapshot
            .runs
            .iter()
            .find(|record| record.context.run == run)
            .ok_or(RuntimeError::StartupReconciliationRequired)?;
        let context = run_record.context.clone();
        let existing_attempt = snapshot
            .attempts
            .iter()
            .find(|record| record.run == run && record.attempt == attempt);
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
                )
                .await;
        }
        if run_record.state != RunState::Interrupted {
            return Err(RuntimeError::StartupReconciliationRequired);
        }
        let prior_attempt = snapshot
            .attempts
            .iter()
            .rev()
            .find(|record| record.run == run);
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
        )
        .await
    }

    /// Returns the Store's coherent project task snapshot and durable cursor.
    ///
    /// Run/attempt lifecycle is represented by durable events and is not promoted to the full
    /// Slice04 `SeatViewSnapshot` contract by this initial Runtime API.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if the project snapshot cannot be read.
    pub async fn snapshot(&self, project: ProjectId) -> Result<SnapshotWithCursor, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.snapshot(project)).await
    }

    /// Returns the coherent mission and slice tree used by the project sidebar.
    /// Counts include only open decisions routed to the user at the returned project cursor.
    ///
    /// # Errors
    ///
    /// Returns a runtime error if the project is missing or its persisted snapshot cannot be read.
    pub async fn project_mission_snapshot(
        &self,
        project: ProjectId,
    ) -> Result<ProjectMissionSnapshot, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.project_mission_snapshot(project))
            .await
    }

    /// Returns documented rate-limit headers observed on OAuth responses, with Unknown windows
    /// for configured OAuth routes that have not returned usable headers yet. Route configuration
    /// is non-secret metadata; this read never checks the Keychain or other credential storage.
    /// This is not plan quota data.
    ///
    /// # Errors
    /// Returns an error if Runtime is shutting down or its usage snapshot is poisoned.
    pub fn provider_usage_snapshot(&self) -> Result<Vec<ProviderUsageSnapshot>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let observations = self
            .inner
            .provider_rate_limits
            .lock()
            .map_err(|_| RuntimeError::ProviderUsageUnavailable)?
            .clone();
        let mut snapshots = Vec::new();
        for route in self.inner.routes.values() {
            let Some(provider) = self.inner.providers.get(&route.provider) else {
                continue;
            };
            let Some(kinds) = provider.adapter.oauth_rate_limit_window_kinds(route) else {
                continue;
            };
            let observed = observations.get(&route.id);
            let windows = kinds
                .into_iter()
                .map(|kind| {
                    let current =
                        observed.and_then(|values| values.iter().find(|value| value.kind == kind));
                    ProviderUsageWindow {
                        label: kind.label().to_owned(),
                        used_fraction: current.and_then(|value| value.used_fraction),
                        resets_at_unix_seconds: current
                            .and_then(|value| value.resets_at_unix_seconds),
                    }
                })
                .collect();
            snapshots.push(ProviderUsageSnapshot {
                provider_id: provider.id.clone(),
                provider_name: provider.name.clone(),
                route_id: route.id.clone(),
                plan_name: None,
                windows,
            });
        }
        snapshots.sort_by(|left, right| {
            left.provider_id
                .as_str()
                .cmp(right.provider_id.as_str())
                .then_with(|| left.route_id.as_str().cmp(right.route_id.as_str()))
        });
        Ok(snapshots)
    }

    /// Returns a coherent, bounded Store view used to reconcile Runtime state after startup.
    ///
    /// This is operational recovery data, not the Slice04 seat projection. An oversized request
    /// or project snapshot fails in full, with no partial records.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error when the bounded recovery view is unavailable.
    pub async fn startup_snapshot(
        &self,
        project: ProjectId,
        max_records: usize,
    ) -> Result<StartupSnapshot, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.startup_snapshot(project, max_records))
            .await
    }

    /// Reconciles staged writes and verifies that no prior run/effect remains unsafe before
    /// allowing new provider dispatch for this project. Generate calls this gate automatically;
    /// supervisors may call it explicitly during startup to surface recovery blockers early.
    ///
    /// Pending or uncertain non-file effects are never replayed automatically. If Store state
    /// cannot be reconciled safely, this returns [`RuntimeError::StartupReconciliationRequired`]
    /// and keeps the project dispatch gate closed for this Runtime instance.
    ///
    /// # Errors
    ///
    /// Returns a Store/worker error, or a recovery-required error when durable state is unresolved.
    pub async fn reconcile_startup(
        &self,
        project: ProjectId,
        max_records: usize,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.reconcile_project_startup(project, max_records).await
    }

    #[allow(clippy::too_many_lines)]
    async fn reconcile_project_startup(
        &self,
        project: ProjectId,
        max_records: usize,
    ) -> Result<(), RuntimeError> {
        let mut reconciled = self.inner.startup_reconciled.lock().await;
        if reconciled.contains(&project) {
            return Ok(());
        }

        let snapshot = self
            .store_call(move |store| store.startup_snapshot(project, max_records))
            .await?;
        if !snapshot.staged_writes.is_empty() {
            let Some(root) = self.project_write_root(project)? else {
                return Err(RuntimeError::StartupReconciliationRequired);
            };
            self.store_call(move |store| {
                store.reconcile_staged_writes_for_project(root, project, max_records)
            })
            .await?;
        }

        let snapshot = self
            .store_call(move |store| store.startup_snapshot(project, max_records))
            .await?;
        let now = chrono::Utc::now();
        let interrupted_runs = snapshot
            .runs
            .iter()
            .filter(|run| run.state == RunState::Running)
            .map(|run| run.context.run)
            .collect::<Vec<_>>();

        for run_id in interrupted_runs {
            let Some(run) = snapshot.runs.iter().find(|run| run.context.run == run_id) else {
                continue;
            };
            if snapshot
                .unsettled_effects
                .iter()
                .any(|effect| effect.run == run_id)
            {
                continue;
            }

            // Store::open holds the exclusive coordinator lock for this Runtime lifetime. A second
            // Runtime cannot share this database, so a persisted Running attempt cannot still
            // have a live Runtime worker when startup reconciliation begins.
            let owner_seat = run.context.owner.seat;
            let (fence, holder) = if let Some(owner) = snapshot
                .owners
                .iter()
                .find(|owner| owner.fence.seat == owner_seat && owner.expires_at.as_utc() > now)
            {
                let owns_running_attempt = snapshot.attempts.iter().any(|attempt| {
                    attempt.run == run_id
                        && attempt.state == AttemptState::Running
                        && attempt.owner == owner.fence
                });
                if !owns_running_attempt {
                    return Err(RuntimeError::StartupReconciliationRequired);
                }
                (owner.fence, format!("hull-runtime:{run_id}"))
            } else {
                let expires_at =
                    Timestamp::from_utc(now + chrono::Duration::seconds(OWNER_LEASE_SECONDS));
                let holder = format!("hull-runtime:interrupted-recovery:{run_id}");
                let lease = self
                    .store_call({
                        let holder = holder.clone();
                        move |store| store.acquire_owner(owner_seat, &holder, expires_at)
                    })
                    .await?;
                (lease.fence, holder)
            };

            for attempt in snapshot
                .attempts
                .iter()
                .filter(|attempt| attempt.run == run_id && attempt.state == AttemptState::Running)
            {
                let attempt_id = attempt.attempt;
                self.store_call(move |store| {
                    store.transition_attempt(
                        CommandId::new(),
                        run_id,
                        attempt_id,
                        AttemptState::Interrupted,
                        fence,
                    )
                })
                .await?;
            }
            self.store_call(move |store| {
                store.transition_run(CommandId::new(), run_id, RunState::Interrupted, fence)?;
                store.release_owner(fence, &holder)
            })
            .await?;
        }

        let snapshot = self
            .store_call(move |store| store.startup_snapshot(project, max_records))
            .await?;
        let has_running_run = snapshot
            .runs
            .iter()
            .any(|run| matches!(run.state, RunState::Running | RunState::Uncertain));
        let has_running_attempt = snapshot
            .attempts
            .iter()
            .any(|attempt| attempt.state == AttemptState::Running);
        if has_running_run || has_running_attempt || !snapshot.unsettled_effects.is_empty() {
            return Err(RuntimeError::StartupReconciliationRequired);
        }

        reconciled.insert(project);
        Ok(())
    }

    fn project_write_root(&self, project: ProjectId) -> Result<Option<PathBuf>, RuntimeError> {
        let roots = self
            .inner
            .tools
            .values()
            .filter_map(|registration| match &registration.backend {
                ToolBackend::ProjectFileWrite {
                    project: tool_project,
                    root,
                } if *tool_project == project => Some(root.clone()),
                _ => None,
            })
            .collect::<HashSet<_>>();
        if roots.len() > 1 {
            return Err(RuntimeError::StartupReconciliationRequired);
        }
        Ok(roots.into_iter().next())
    }

    /// Returns due, still-owed wake intents in deterministic Store order.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error when the wake page cannot be loaded.
    pub async fn pending_wakes_due(
        &self,
        project: ProjectId,
        now: Timestamp,
        limit: usize,
    ) -> Result<Vec<WakeIntent>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.pending_wakes_due(project, now, limit))
            .await
    }

    /// Verifies a task's authored execution input before claiming its wake, then dispatches it
    /// through the normal Generate machinery under the `WakeClaim`'s existing owner fence.
    ///
    /// # Errors
    /// Returns an error if a Store or Runtime operation fails after preflight, including when the
    /// wake claim becomes stale or the run cannot be admitted.
    pub async fn dispatch_wake(
        &self,
        input: WakeDispatchInput,
    ) -> Result<WakeDispatchOutcome, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let wake_id = input.wake.id;
        if input.project != input.wake.project || input.wake.state != WakeState::Pending {
            return Ok(WakeDispatchOutcome::Unavailable {
                wake: wake_id,
                reason: WakeUnavailableReason::ExecutorUnavailable,
            });
        }

        if !self.wake_route_ready(input.project, &input.route) {
            return Ok(WakeDispatchOutcome::Unavailable {
                wake: wake_id,
                reason: WakeUnavailableReason::RouteUnavailable,
            });
        }

        let project = input.project;
        let task = input.wake.task;
        let snapshot = self
            .store_call(move |store| {
                store.work_snapshot(project, task, workflows::WORK_SNAPSHOT_LIMIT)
            })
            .await?;
        if snapshot.task != task || snapshot.scope.project() != project {
            return Ok(WakeDispatchOutcome::Unavailable {
                wake: wake_id,
                reason: WakeUnavailableReason::ExecutorUnavailable,
            });
        }
        let Some(pin) = snapshot.execution_input else {
            return Ok(WakeDispatchOutcome::Unavailable {
                wake: wake_id,
                reason: WakeUnavailableReason::MissingWorkInput,
            });
        };
        let artifact_root = self.inner.artifact_root.clone();
        let artifact = pin.artifact.clone();
        let messages = match self
            .blocking_call(move || {
                workflows::read_work_execution_input(&artifact_root, project, &artifact)
            })
            .await
        {
            Ok(input) => input.messages,
            Err(RuntimeError::ArtifactWrite | RuntimeError::InvalidWorkExecutionInput) => {
                return Ok(WakeDispatchOutcome::Unavailable {
                    wake: wake_id,
                    reason: WakeUnavailableReason::InvalidWorkInput,
                });
            }
            Err(error) => return Err(error),
        };

        let claim = self
            .store_call({
                let input = input.clone();
                move |store| {
                    store.claim_wake(
                        input.claim_command_id,
                        input.project,
                        wake_id,
                        &input.holder,
                        input.now,
                        input.expires_at,
                    )
                }
            })
            .await?;
        let wake_admission = hull_store::WakeGenerateAdmission {
            wake: wake_id,
            wake_revision: input.wake.revision,
            input_revision: pin.revision,
            input: pin.artifact,
            fence: claim.lease.fence,
            holder: input.holder,
        };
        let receipt = self
            .generate(
                input.generate_command_id,
                RunId::new(),
                AttemptId::new(),
                task,
                snapshot.scope,
                input.wake.target,
                input.route,
                input.route_source,
                messages,
                input.max_output_tokens,
                input.effort,
                false,
                None,
                None,
                Some(wake_admission),
                ToolDispatchMode::Enabled,
                None,
            )
            .await?;
        Ok(WakeDispatchOutcome::Dispatched {
            wake: wake_id,
            receipt,
        })
    }

    fn wake_route_ready(&self, project: ProjectId, route_id: &RouteId) -> bool {
        let Some(route) = self.inner.routes.get(route_id) else {
            return false;
        };
        let Some(provider) = self.inner.providers.get(&route.provider) else {
            return false;
        };
        let route_supports_tools = route.available_capabilities.contains(Capability::ToolCalls);
        let has_tools =
            route_supports_tools
                && self.inner.tools.keys().any(|(tool_project, _)| {
                    tool_project.is_none() || *tool_project == Some(project)
                });
        let adapter_capabilities = provider.adapter.capabilities(route);
        let tools_required = route.required_capabilities.contains(Capability::ToolCalls);
        let adapter_supports_tools = adapter_capabilities.contains(Capability::ToolCalls);
        route
            .available_capabilities
            .supports(&route.required_capabilities)
            && route.available_capabilities.contains(Capability::Streaming)
            && (!tools_required || has_tools)
            && adapter_capabilities.supports(&route.required_capabilities)
            && adapter_capabilities.contains(Capability::Streaming)
            && (!has_tools || adapter_supports_tools)
    }

    /// Claims a due wake and acquires its target seat generation atomically in Store.
    ///
    /// Human-control and owner-expiry checks are performed transactionally by Store. A separate
    /// informational lease read must never be used to authorize dispatch.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if the wake is not due, already claimed, or gated.
    pub async fn claim_wake(
        &self,
        command_id: CommandId,
        project: ProjectId,
        wake: WakeId,
        holder: String,
        now: Timestamp,
        expires_at: Timestamp,
    ) -> Result<WakeClaim, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| {
            store.claim_wake(command_id, project, wake, &holder, now, expires_at)
        })
        .await
    }

    /// Marks a wake delivered after its external notification succeeds.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if the wake is no longer pending.
    pub async fn mark_wake_delivered(&self, wake: WakeId) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.mark_wake_delivered(wake))
            .await
    }

    /// Persists either a bounded exponential retry time or a durable stopped state for a failed wake.
    ///
    /// Exhausted or non-retryable failures persist a terminal stopped state. Store revision CAS
    /// prevents a stale failure report from overwriting a concurrent claim or retry update.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error when retry persistence conflicts or fails.
    pub async fn defer_wake_failure(
        &self,
        command_id: CommandId,
        wake: WakeIntent,
        failure: WakeFailure,
        now: Timestamp,
        policy: WakeBackoffPolicy,
    ) -> Result<WakeRetryDecision, RuntimeError> {
        let retryable = !matches!(failure, WakeFailure::Cancelled);
        let decision =
            lifecycle::decide_wake_retry(now, wake.attempts.saturating_add(1), retryable, policy);
        let _operation = self.begin_public_operation()?;
        match decision {
            WakeRetryDecision::RetryAt(next_attempt_at) => {
                self.store_call(move |store| {
                    store.defer_wake(
                        command_id,
                        wake.project,
                        wake.id,
                        wake.revision,
                        next_attempt_at,
                        failure,
                    )
                })
                .await?;
            }
            WakeRetryDecision::Stop => {
                self.store_call(move |store| {
                    store.stop_wake(
                        command_id,
                        wake.project,
                        wake.id,
                        wake.revision,
                        WakeStopReason::AttemptsExhausted,
                    )
                })
                .await?;
            }
        }
        Ok(decision)
    }

    /// Returns bounded durable wake history, including delivered and stopped wake intents.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if history cannot be loaded within the limit.
    pub async fn wake_history(
        &self,
        project: ProjectId,
        limit: usize,
    ) -> Result<Vec<WakeIntent>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.wake_history(project, limit))
            .await
    }

    /// Reads an unexpired human-control lease for display or policy calculation only.
    ///
    /// Dispatch authorization remains a transactional Store operation.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if the lease cannot be read.
    pub async fn human_control_lease(
        &self,
        project: ProjectId,
        seat: SeatId,
        now: Timestamp,
    ) -> Result<Option<HumanControlLease>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.human_control_lease(project, seat, now))
            .await
    }

    /// Sets or revokes a human-control lease using Store's durable revision and command receipt.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if the lease is invalid or its revision is stale.
    pub async fn set_human_control_lease(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_revision: u64,
        lease: Option<HumanControlLease>,
    ) -> Result<CommandReceipt, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| {
            store.set_human_control_lease(command_id, project, seat, expected_revision, lease)
        })
        .await
    }

    /// Evaluates and persists one seat idle transition from a complete startup snapshot.
    ///
    /// Caller-supplied activity time must come from an authoritative Runtime activity observation.
    /// If no activity timestamp exists yet, the conservative result is Awake. The write uses the
    /// snapshot cursor, lifecycle revision, and human-control revision. Store rechecks current
    /// blockers in the same write transaction before persisting `Dormant`. When the decision is
    /// `Dormant`, the coordinator must stop owned work and then call `release_owner` with the same
    /// holder. These remain separate transactions, so a stale-fence failure requires reloading the
    /// startup snapshot before taking further action.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if the snapshot is over limit, ownership is stale,
    /// or the lifecycle revision changed during evaluation.
    #[allow(
        clippy::too_many_arguments,
        reason = "All idle inputs are explicit so policy remains deterministic and restart-safe."
    )]
    pub async fn reconcile_seat_idle(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        fence: OwnerFence,
        source_revision: SourceRevision,
        now: Timestamp,
        last_activity_utc: Option<Timestamp>,
        policy: IdlePolicy,
        max_records: usize,
    ) -> Result<IdleDecision, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        if fence.seat != seat {
            return Err(StoreError::WrongOwner.into());
        }
        self.store_call(move |store| store.validate_owner(fence, now))
            .await?;
        let snapshot = self
            .store_call(move |store| store.startup_snapshot(project, max_records))
            .await?;
        let existing = snapshot.seats.iter().find(|record| record.seat == seat);
        let activity = latest_activity(
            existing.map(|record| record.last_activity_utc),
            last_activity_utc,
        );
        let blockers = seat_idle_blockers(&snapshot, seat, now);
        let decision = lifecycle::decide_idle(now, policy, activity, blockers);
        let Some(activity) = activity else {
            return Ok(decision);
        };
        let state = match decision {
            IdleDecision::Awake => SeatLifecycleState::Awake,
            IdleDecision::IdlePending { .. } => SeatLifecycleState::IdlePending,
            IdleDecision::Dormant => SeatLifecycleState::Dormant,
        };
        let expected_revision = existing.map_or(0, |record| record.revision);
        let expected_control_revision = snapshot
            .human_control_leases
            .iter()
            .find(|record| record.seat == seat)
            .map_or(0, |record| record.control_revision);
        if existing.is_some_and(|record| {
            record.state == state
                && record.source_revision == source_revision
                && record.last_activity_utc == activity
        }) {
            return Ok(decision);
        }
        let preconditions = LifecyclePreconditions {
            expected_snapshot_cursor: snapshot.cursor,
            expected_control_revision,
            now,
        };
        self.store_call(move |store| {
            store.set_seat_lifecycle_checked(
                command_id,
                project,
                seat,
                expected_revision,
                state,
                activity,
                source_revision,
                fence,
                preconditions,
            )
        })
        .await?;
        Ok(decision)
    }

    /// Confirms that the current lease still matches an exact owner generation before resuming.
    ///
    /// Store's dispatch transactions independently check their fences and human-control gates,
    /// closing the check/use race. This method is an early, explicit resume guard only.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::StaleFence`] when ownership expired or changed.
    pub async fn validate_owner(
        &self,
        fence: OwnerFence,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.validate_owner(fence, now))
            .await
    }

    /// Acquires the durable owner generation used to fence one seat coordinator.
    ///
    /// The caller must retain `holder` for matching renew/release operations and validate the
    /// returned fence after any sleep or process resume. Runtime dispatch transactions still
    /// validate their own fences, so this read-like check is not a substitute for Store gates.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error when another live owner holds this seat.
    pub async fn acquire_owner(
        &self,
        seat: SeatId,
        holder: String,
        expires_at: Timestamp,
    ) -> Result<OwnerLease, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.acquire_owner(seat, &holder, expires_at))
            .await
    }

    /// Renews a live owner generation without changing its fence.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::StaleFence`] if this coordinator no longer owns the seat.
    pub async fn renew_owner(
        &self,
        fence: OwnerFence,
        holder: String,
        expires_at: Timestamp,
    ) -> Result<OwnerLease, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.renew_owner(fence, &holder, expires_at))
            .await
    }

    /// Releases a live owner generation after it has stopped dispatching work.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::StaleFence`] if this coordinator no longer owns the seat.
    pub async fn release_owner(
        &self,
        fence: OwnerFence,
        holder: String,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.release_owner(fence, &holder))
            .await
    }

    /// Reads a bounded page of durable events strictly after `cursor`.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if the event page cannot be read.
    pub async fn events_after(
        &self,
        project: ProjectId,
        cursor: EventCursor,
    ) -> Result<EventPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.events_after(project, cursor, 1_000))
            .await
    }

    /// Subscribes to durable project events strictly after a snapshot's cursor.
    ///
    /// The subscription polls the durable journal and returns ordered, project-scoped pages. It
    /// therefore catches up after missed notifications, reconnects, and Runtime restarts. Pages
    /// remain pending until the consumer acknowledges them after applying their events. Drop the
    /// subscription to stop waiting, and persist the last applied cursor with consumer state.
    ///
    /// # Errors
    ///
    /// Returns [`RuntimeError::ShuttingDown`] if Runtime no longer accepts public operations.
    pub fn subscribe_project_events(
        &self,
        project: ProjectId,
        after: EventCursor,
    ) -> Result<ProjectEventSubscription, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        Ok(ProjectEventSubscription::new(self.clone(), project, after))
    }

    /// Stops new work, cancels or drains active generations, waits for all admitted Store calls
    /// and their blocking workers to finish, then closes Runtime-owned MCP sessions.
    ///
    /// After success, Runtime has joined every admitted Store worker and released its Store handle.
    /// The coordinator may be reopened while Runtime clones still exist, provided the caller has
    /// dropped any separately held Store clone.
    ///
    /// # Errors
    ///
    /// Returns a Store or blocking-worker error if cancellation persistence or active-run
    /// bookkeeping fails, or an MCP shutdown error if a session cannot close.
    pub async fn shutdown(&self, mode: ShutdownMode) -> Result<ShutdownReport, RuntimeError> {
        {
            let _admission = self
                .inner
                .admission_gate
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            self.inner.shutting_down.store(true, Ordering::Release);
        }
        self.stop_routine_scheduler().await?;
        let mut cancelled = 0;
        loop {
            let changed = self.inner.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();

            if mode == ShutdownMode::CancelActive {
                let active = self
                    .inner
                    .active
                    .lock()
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?
                    .iter()
                    .map(|(run, active)| (*run, active.clone()))
                    .collect::<Vec<_>>();
                for (run, active) in active {
                    if active.cancellation_committed.load(Ordering::Acquire)
                        || active.terminal_persisted.load(Ordering::Acquire)
                    {
                        continue;
                    }
                    let finalization = active.finalization.clone();
                    let _finalization = finalization.lock().await;
                    let active = self
                        .inner
                        .active
                        .lock()
                        .map_err(|_| RuntimeError::StoreWorkerFailed)?
                        .get(&run)
                        .cloned()
                        .filter(|active| Arc::ptr_eq(&active.finalization, &finalization));
                    let Some(active) = active else {
                        continue;
                    };
                    if active.cancellation_committed.load(Ordering::Acquire)
                        || active.terminal_persisted.load(Ordering::Acquire)
                    {
                        continue;
                    }
                    if let Err(error) = self.cancel_persisted(run, &active).await {
                        self.wait_for_store_calls().await;
                        return Err(error);
                    }
                    cancelled += 1;
                }
            }

            let active_empty = self
                .inner
                .active
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .is_empty();
            let reservations_empty = self
                .inner
                .reservations
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
                .is_empty();
            let operations_finished =
                self.inner.active_public_operations.load(Ordering::Acquire) == 0;
            if active_empty && reservations_empty && operations_finished {
                break;
            }
            changed.await;
        }
        let still_running = self
            .inner
            .active
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .len();
        self.wait_for_store_calls().await;
        self.inner.shell_tasks.shutdown().await;
        self.shutdown_terminals().await?;
        close_mcp_sessions(&self.inner.mcp_sessions)
            .await
            .map_err(|_| RuntimeError::McpShutdown)?;
        let store = self
            .inner
            .store
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .take();
        drop(store);
        Ok(ShutdownReport {
            cancelled,
            still_running,
        })
    }

    async fn cancel(
        &self,
        command_id: CommandId,
        run: RunId,
    ) -> Result<CommandReceipt, RuntimeError> {
        let initial_active = self
            .inner
            .active
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .get(&run)
            .cloned()
            .ok_or(RuntimeError::RunNotActive)?;
        let finalization = initial_active.finalization.clone();
        let _finalization = finalization.lock().await;
        let active = self
            .inner
            .active
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .get(&run)
            .cloned()
            .filter(|active| Arc::ptr_eq(&active.finalization, &finalization))
            .ok_or(RuntimeError::RunNotActive)?;
        self.cancel_persisted_with_id(command_id, run, &active)
            .await
    }

    async fn cancel_persisted(&self, run: RunId, active: &ActiveRun) -> Result<(), RuntimeError> {
        self.cancel_persisted_with_id(CommandId::new(), run, active)
            .await
            .map(|_| ())
    }

    async fn cancel_persisted_with_id(
        &self,
        command_id: CommandId,
        run: RunId,
        active: &ActiveRun,
    ) -> Result<CommandReceipt, RuntimeError> {
        let fence = active.fence;
        let attempt = active.attempt;
        let receipt = self
            .store_call(move |store| {
                if let Some(attempt) = attempt {
                    store.cancel_run_attempt(command_id, run, attempt, fence)
                } else {
                    store.transition_run(command_id, run, RunState::Cancelled, fence)
                }
            })
            .await?;
        active.cancellation_committed.store(true, Ordering::Release);
        active.terminal_persisted.store(true, Ordering::Release);
        active.cancellation.cancel();
        Ok(receipt)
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
    ) -> Result<CommandReceipt, RuntimeError> {
        let result = self
            .generate_inner(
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
                None,
            )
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
        let result = self
            .generate_inner(
                input.command_id,
                execution.run,
                execution.attempt,
                execution.task,
                execution.scope,
                input.seat,
                execution.route,
                execution.route_source,
                vec![input.message],
                execution.max_output_tokens,
                None,
                false,
                None,
                None,
                None,
                ToolDispatchMode::Enabled,
                None,
                Some(seat_message),
            )
            .await;
        self.inner.shell_tasks.finish_run(run).await;
        result
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    #[tracing::instrument(
        name = "runtime.run",
        skip_all,
        fields(
            run_id = %run,
            attempt_id = %attempt,
            task_id = %task,
            project_id = %scope.project(),
            seat_id = %owner,
            route_id = %route_id.as_str(),
        )
    )]
    async fn generate_inner(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: Scope,
        owner: SeatId,
        route_id: RouteId,
        route_source: SourceRevision,
        mut messages: Vec<Message>,
        max_output_tokens: Option<u32>,
        effort: Option<ProviderEffort>,
        retry_interrupted: bool,
        route_plan: Option<Vec<(AttemptId, RouteId)>>,
        held_submission: Option<hull_store::HeldGenerateAdmission>,
        wake_admission: Option<hull_store::WakeGenerateAdmission>,
        tool_dispatch: ToolDispatchMode,
        rewrite_pin: Option<UserModelRewriteDispatchPin>,
        seat_message: Option<hull_store::SeatMessageAdmissionInput>,
    ) -> Result<GenerateOutcome, RuntimeError> {
        let route_plan_hash = route_plan
            .as_deref()
            .map(generation_payload::route_plan_hash);
        if seat_message.is_some()
            && (retry_interrupted
                || held_submission.is_some()
                || wake_admission.is_some()
                || route_plan.is_some()
                || tool_dispatch == ToolDispatchMode::Disabled)
        {
            return Err(RuntimeError::InvalidRouteSet);
        }
        let payload_bytes = if let Some(seat_message) = seat_message.as_ref() {
            serde_json::to_vec(&(
                "deliver_seat_message_v1",
                run,
                attempt,
                task,
                &scope,
                owner,
                route_id.as_str(),
                &route_source,
                &messages,
                max_output_tokens,
                seat_message,
            ))
        } else if tool_dispatch == ToolDispatchMode::Disabled {
            if wake_admission.is_some() || held_submission.is_some() || route_plan.is_some() {
                return Err(RuntimeError::InvalidRouteSet);
            }
            serde_json::to_vec(&(
                "generate_text_only_v1",
                run,
                attempt,
                task,
                &scope,
                owner,
                route_id.as_str(),
                &route_source,
                &messages,
                max_output_tokens,
                effort.map(ProviderEffort::as_str),
            ))
        } else if let Some(wake) = wake_admission.as_ref() {
            serde_json::to_vec(&(
                "dispatch_wake_v1",
                wake,
                run,
                attempt,
                task,
                &scope,
                owner,
                route_id.as_str(),
                &route_source,
                &messages,
                max_output_tokens,
            ))
        } else if let Some(held) = held_submission.as_ref() {
            if route_plan.is_some() {
                return Err(RuntimeError::InvalidRouteSet);
            }
            serde_json::to_vec(&(
                "submit_held_delivery_v1",
                held,
                run,
                attempt,
                task,
                &scope,
                owner,
                route_id.as_str(),
                &route_source,
                &messages,
                max_output_tokens,
            ))
        } else if route_plan.is_some() {
            serde_json::to_vec(&(
                "generate_routes_v1",
                route_plan_hash
                    .as_ref()
                    .ok_or(RuntimeError::InvalidRouteSet)?,
                run,
                task,
                &scope,
                owner,
                &route_source,
                &messages,
                max_output_tokens,
            ))
        } else if let Some(effort) = effort {
            serde_json::to_vec(&(
                "generate_with_effort_v1",
                run,
                attempt,
                task,
                &scope,
                owner,
                route_id.as_str(),
                &route_source,
                &messages,
                max_output_tokens,
                effort.as_str(),
            ))
        } else {
            // Keep the legacy Generate payload tuple byte-for-byte stable for replay compatibility.
            serde_json::to_vec(&(
                run,
                attempt,
                task,
                &scope,
                owner,
                route_id.as_str(),
                &route_source,
                &messages,
                max_output_tokens,
            ))
        }
        .map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        let external_payload_hash = GeneratePayloadHashV1(ContentHash::sha256(&payload_bytes));
        let hash_for_replay = external_payload_hash.clone();
        if seat_message.is_none()
            && let Some(admission) = self
                .store_call(move |store| store.replay_generate(command_id, &hash_for_replay))
                .await?
        {
            if let Some(cursor) = admission.receipt.last_cursor {
                let attempt_state = self
                    .attempt_terminal_state(scope.project(), admission.attempt, cursor)
                    .await?;
                if route_plan.is_none() {
                    match attempt_state {
                        Some(AttemptState::Failed) => return Err(RuntimeError::PreviousRunFailed),
                        Some(AttemptState::Cancelled) => {
                            return Err(RuntimeError::Provider(ProviderError::Cancelled));
                        }
                        Some(AttemptState::Interrupted) => {
                            return Err(RuntimeError::PreviousRunUncertain);
                        }
                        Some(AttemptState::Running | AttemptState::Completed) | None => {
                            match self
                                .run_terminal_state(scope.project(), run, cursor)
                                .await?
                            {
                                Some(RunState::Failed) => {
                                    return Err(RuntimeError::PreviousRunFailed);
                                }
                                Some(RunState::Cancelled) => {
                                    return Err(RuntimeError::Provider(ProviderError::Cancelled));
                                }
                                Some(RunState::Interrupted | RunState::Uncertain) => {
                                    return Err(RuntimeError::PreviousRunUncertain);
                                }
                                Some(RunState::Running | RunState::Completed) | None => {}
                            }
                        }
                    }
                } else {
                    match self
                        .run_terminal_state(scope.project(), run, cursor)
                        .await?
                    {
                        Some(RunState::Failed) => return Err(RuntimeError::PreviousRunFailed),
                        Some(RunState::Cancelled) => {
                            return Err(RuntimeError::Provider(ProviderError::Cancelled));
                        }
                        Some(RunState::Interrupted | RunState::Uncertain) => {
                            return Err(RuntimeError::PreviousRunUncertain);
                        }
                        Some(RunState::Running | RunState::Completed) | None => {}
                    }
                }
            }
            return Ok(GenerateOutcome::Submitted(admission.receipt));
        }

        // Held-submit replay is resolved from the command receipt above. Only a first admission
        // needs to reopen and verify the immutable artifact bytes.
        if let Some(held) = held_submission.as_ref() {
            let artifact_root = self.inner.artifact_root.clone();
            let payload = held.payload.clone();
            messages.push(
                self.blocking_call(move || {
                    crate::seat_view::load_held_delivery_message(&artifact_root, &payload)
                })
                .await?,
            );
        }

        if let Some(routes) = &route_plan {
            let mut route_ids = HashSet::new();
            let mut attempt_ids = HashSet::new();
            if routes.is_empty()
                || routes.len() > MAX_ROUTE_ATTEMPTS
                || routes.first() != Some(&(attempt, route_id.clone()))
                || routes.iter().any(|(candidate_attempt, candidate_route)| {
                    !route_ids.insert(candidate_route.clone())
                        || !attempt_ids.insert(*candidate_attempt)
                })
            {
                return Err(RuntimeError::InvalidRouteSet);
            }
        }
        self.reconcile_project_startup(scope.project(), DEFAULT_STARTUP_RECOVERY_LIMIT)
            .await?;

        let route = self
            .inner
            .routes
            .get(&route_id)
            .cloned()
            .ok_or(RuntimeError::UnknownRoute)?;
        let has_tools = tool_dispatch == ToolDispatchMode::Enabled
            && route.available_capabilities.contains(Capability::ToolCalls)
            && self
                .inner
                .tools
                .keys()
                .any(|(project, _)| project.is_none() || *project == Some(scope.project()));
        if !route
            .available_capabilities
            .supports(&route.required_capabilities)
            || !route.available_capabilities.contains(Capability::Streaming)
            || (route.required_capabilities.contains(Capability::ToolCalls) && !has_tools)
            || (has_tools && !route.available_capabilities.contains(Capability::ToolCalls))
        {
            return Err(RuntimeError::UnsupportedCapability);
        }
        let provider = self
            .inner
            .providers
            .get(&route.provider)
            .cloned()
            .ok_or(RuntimeError::UnknownRoute)?;
        let adapter_capabilities = provider.adapter.capabilities(&route);
        if !adapter_capabilities.supports(&route.required_capabilities)
            || !adapter_capabilities.contains(Capability::Streaming)
            || (has_tools && !adapter_capabilities.contains(Capability::ToolCalls))
        {
            return Err(RuntimeError::UnsupportedCapability);
        }
        let mut candidate_routes = vec![(attempt, route.clone(), provider.clone())];
        if let Some(routes) = &route_plan {
            for (candidate_attempt, candidate_id) in routes.iter().skip(1) {
                let candidate_route = self
                    .inner
                    .routes
                    .get(candidate_id)
                    .cloned()
                    .ok_or(RuntimeError::UnknownRoute)?;
                if !candidate_route
                    .available_capabilities
                    .supports(&candidate_route.required_capabilities)
                    || !candidate_route
                        .available_capabilities
                        .contains(Capability::Streaming)
                    || (candidate_route
                        .required_capabilities
                        .contains(Capability::ToolCalls)
                        && !has_tools)
                    || (has_tools
                        && !candidate_route
                            .available_capabilities
                            .contains(Capability::ToolCalls))
                {
                    return Err(RuntimeError::UnsupportedCapability);
                }
                let candidate_provider = self
                    .inner
                    .providers
                    .get(&candidate_route.provider)
                    .cloned()
                    .ok_or(RuntimeError::UnknownRoute)?;
                let capabilities = candidate_provider.adapter.capabilities(&candidate_route);
                if !capabilities.supports(&candidate_route.required_capabilities)
                    || !capabilities.contains(Capability::Streaming)
                    || (has_tools && !capabilities.contains(Capability::ToolCalls))
                {
                    return Err(RuntimeError::UnsupportedCapability);
                }
                candidate_routes.push((*candidate_attempt, candidate_route, candidate_provider));
            }
        }
        let route_deadline = route_plan.as_ref().map(|_| {
            tokio::time::Instant::now() + std::time::Duration::from_secs(ROUTE_SET_DEADLINE_SECONDS)
        });
        let expiry = Timestamp::from_utc(
            chrono::Utc::now() + chrono::Duration::seconds(OWNER_LEASE_SECONDS),
        );
        let admission_holder = wake_admission
            .as_ref()
            .map_or_else(|| format!("hull-runtime:{run}"), |wake| wake.holder.clone());
        let hash_for_admission = external_payload_hash.clone();
        let (admission, lease, mut transcript_history, mut prior_transcript_sequence) =
            if retry_interrupted {
                let project = scope.project();
                let snapshot = self
                    .store_call(move |store| {
                        store.startup_snapshot(project, DEFAULT_STARTUP_RECOVERY_LIMIT)
                    })
                    .await?;
                let run_record = snapshot
                    .runs
                    .iter()
                    .find(|record| record.context.run == run)
                    .ok_or(RuntimeError::StartupReconciliationRequired)?;
                if run_record.state != RunState::Interrupted
                    || run_record.context.task != task
                    || run_record.context.scope != scope
                    || run_record.context.owner.seat != owner
                {
                    return Err(RuntimeError::StartupReconciliationRequired);
                }
                let route_snapshot = AttemptRouteSnapshot {
                    provider: provider.name.clone(),
                    route: route.id.as_str().to_owned(),
                    model: route.model.clone(),
                    source_revision: route_source.clone(),
                    credential_ref: None,
                };
                let prior_attempt = snapshot
                    .attempts
                    .iter()
                    .rev()
                    .find(|record| record.run == run)
                    .ok_or(RuntimeError::StartupReconciliationRequired)?;
                if prior_attempt.route != route_snapshot {
                    return Err(RuntimeError::StartupReconciliationRequired);
                }
                let transcript_history = self.load_transcript_history(run).await?;
                let prior_transcript_sequence = self
                    .store_call(move |store| store.latest_transcript_sequence(run))
                    .await?
                    .unwrap_or_default();
                let holder = admission_holder.clone();
                let owner_lease = self
                    .store_call(move |store| store.acquire_owner(owner, &holder, expiry))
                    .await?;
                let admission = hull_store::GenerateAdmission {
                    receipt: CommitReceipt {
                        command_id,
                        first_cursor: None,
                        last_cursor: None,
                        task: Some(task),
                        queue_item: None,
                    },
                    context: run_record.context.clone(),
                    attempt,
                    newly_admitted: true,
                };
                (
                    admission,
                    owner_lease,
                    transcript_history,
                    prior_transcript_sequence,
                )
            } else {
                let holder_for_admission = admission_holder.clone();
                let scope_for_admission = scope.clone();
                let route_source_for_admission = route_source.clone();
                let held_for_admission = held_submission;
                let wake_for_admission = wake_admission.clone();
                let seat_message_for_admission = seat_message.clone();
                let admission_decision = self
                    .store_call(move |store| {
                        let mut sources = vec![route_source_for_admission];
                        if let Some(wake) = &wake_for_admission {
                            sources.push(SourceRevision::new(
                                wake.input.path.clone(),
                                wake.input.content_hash.clone(),
                            ));
                        }
                        if let Some(message) = seat_message_for_admission {
                            return store.admit_seat_message(
                                command_id,
                                &hash_for_admission,
                                run,
                                attempt,
                                task,
                                &scope_for_admission,
                                sources,
                                owner,
                                &holder_for_admission,
                                expiry,
                                &message,
                            );
                        }
                        match (held_for_admission, wake_for_admission) {
                            (_, Some(wake)) => store.admit_wake_generate(
                                command_id,
                                &hash_for_admission,
                                run,
                                attempt,
                                task,
                                &scope_for_admission,
                                sources,
                                owner,
                                expiry,
                                &wake,
                            ),
                            (Some(held), None) => store.admit_held_generate(
                                command_id,
                                &hash_for_admission,
                                run,
                                attempt,
                                task,
                                &scope_for_admission,
                                sources,
                                owner,
                                &holder_for_admission,
                                expiry,
                                &held,
                            ),
                            (None, None) => store.admit_generate(
                                command_id,
                                &hash_for_admission,
                                run,
                                attempt,
                                task,
                                &scope_for_admission,
                                sources,
                                owner,
                                &holder_for_admission,
                                expiry,
                            ),
                        }
                        .map(hull_store::SeatMessageAdmission::Admitted)
                    })
                    .await?;
                let admission = match admission_decision {
                    hull_store::SeatMessageAdmission::Held { record, receipt } => {
                        return Ok(GenerateOutcome::Held {
                            record: Box::new(record),
                            receipt,
                        });
                    }
                    hull_store::SeatMessageAdmission::Admitted(admission) => admission,
                };
                let lease = OwnerLease {
                    fence: admission.context.owner,
                    expires_at: expiry,
                };
                (admission, lease, Vec::new(), 0)
            };
        let hull_store::GenerateAdmission {
            receipt: admission_receipt,
            context,
            attempt: _,
            newly_admitted,
        } = admission;
        if !newly_admitted {
            return Ok(GenerateOutcome::Submitted(admission_receipt));
        }
        let default_system_message = transcript_history
            .iter()
            .find(|message| {
                message.role() == Role::System
                    && message.content().iter().any(|block| {
                        matches!(block, ContentBlock::Text { text } if text == DEFAULT_SEAT_SYSTEM_PROMPT)
                    })
            })
            .cloned()
            .unwrap_or_else(|| {
                Message::new(
                    MessageId::new(),
                    Role::System,
                    vec![ContentBlock::Text {
                        text: DEFAULT_SEAT_SYSTEM_PROMPT.to_owned(),
                    }],
                )
            });
        let default_system_is_persisted = transcript_history
            .iter()
            .any(|message| message.id() == default_system_message.id());
        {
            let mut reservations = self
                .inner
                .reservations
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            if !reservations.insert(run) {
                return Err(RuntimeError::RunNotActive);
            }
        }
        self.inner.changed.notify_waiters();
        let reservation = RunReservation {
            inner: self.inner.clone(),
            run,
        };
        let holder_for_lease = admission_holder;
        let provider_name = provider.name.clone();
        let route_snapshot = AttemptRouteSnapshot {
            provider: provider_name.clone(),
            route: route.id.as_str().to_owned(),
            model: route.model.clone(),
            source_revision: route_source.clone(),
            credential_ref: None,
        };
        let external_payload_hash_for_retry = external_payload_hash.clone();
        let start_attempt = self
            .store_call(move |store| {
                store.validate_owner(lease.fence, Timestamp::from_utc(chrono::Utc::now()))?;
                if retry_interrupted {
                    store.admit_interrupted_generate(
                        command_id,
                        &external_payload_hash_for_retry,
                        run,
                        attempt,
                        &route_snapshot,
                        lease.fence,
                    )
                } else {
                    store.start_attempt(CommandId::new(), run, attempt, route_snapshot, lease.fence)
                }
            })
            .await;
        let start_receipt = match start_attempt {
            Ok(receipt) => receipt,
            Err(error) => {
                let _ = self
                    .cleanup_failed_attempt_admission(
                        scope.project(),
                        run,
                        attempt,
                        lease.fence,
                        holder_for_lease.clone(),
                    )
                    .await;
                return Err(error);
            }
        };
        let _ = self.inner.admitted.send(RunAdmitted {
            project: scope.project(),
            task,
            run,
            attempt,
            owner,
        });

        let cancellation = CancellationToken::new();
        let finalization = Arc::new(AsyncMutex::new(()));
        let active_run = ActiveRun {
            cancellation: cancellation.clone(),
            fence: lease.fence,
            attempt: Some(attempt),
            cancellation_committed: Arc::new(AtomicBool::new(false)),
            terminal_persisted: Arc::new(AtomicBool::new(false)),
            finalization: finalization.clone(),
        };
        {
            let mut active = self
                .inner
                .active
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            if active.insert(run, active_run.clone()).is_some() {
                return Err(RuntimeError::RunNotActive);
            }
        }
        self.inner.changed.notify_waiters();
        drop(reservation);
        let _active_guard = ActiveRunGuard {
            inner: self.inner.clone(),
            run,
        };
        let heartbeat =
            self.start_lease_heartbeat(lease.fence, holder_for_lease.clone(), cancellation.clone());

        let prior_hook_calls = hook_audit_call_ids(&transcript_history);
        let hooks_already_ran = !prior_hook_calls.is_empty();
        if let Some(paths) = self.inner.hook_config_paths.clone()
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
            )
            .await?;
            transcript_history.push(notice);
        }

        let mut prompt_veto = None;
        if let Some(paths) = self.inner.hook_config_paths.clone() {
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
                    )
                    .await?;
                    transcript_history.push(message);
                }
                if let hooks::BeforeDispatchDecision::Veto { reason } = decision {
                    prompt_veto = Some(reason);
                }
            }
        }

        for (route_index, (attempt, route, provider)) in candidate_routes.iter().enumerate() {
            let attempt = *attempt;
            let route = route.clone();
            let provider = provider.clone();
            let provider_name = provider.name.clone();
            let model_name = route.model.clone();

            let project = scope.project();
            let tool_schemas = self
                .inner
                .tools
                .iter()
                .filter(|_| has_tools)
                .filter(|((tool_project, _), _)| {
                    tool_project.is_none() || *tool_project == Some(project)
                })
                .map(|(_, registration)| registration)
                .map(|registration| registration.schema().clone())
                .collect::<Vec<_>>();
            let mut tool_schemas = tool_schemas;
            tool_schemas.sort_by(|left, right| left.name.cmp(&right.name));
            let mut conversation = messages.clone();
            let hook_call_ids = hook_audit_call_ids(&transcript_history);
            conversation.extend(
                transcript_history
                    .iter()
                    .filter(|message| message.id() != default_system_message.id())
                    .filter(|message| !is_hook_audit_message(message, &hook_call_ids))
                    .cloned(),
            );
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
                if let Some(reason) = &prompt_veto {
                    final_text = format!("Prompt blocked by configured hook: {reason}");
                    return Ok(());
                }
                loop {
                    let call_kind = turn_loop.next_call();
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
                        conversation.push(nudge);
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
                            route_deadline,
                            cancellation.clone(),
                        )
                        .await;
                    let turn = match turn {
                        Ok(turn) => turn,
                        Err((error, partial)) => {
                            let partial = *partial;
                            final_text = partial.text;
                            every_provider_turn_reported_usage &= partial.tokens.is_some();
                            usage_aggregation_overflowed |=
                                usage_counts_overflow(tokens.as_ref(), partial.tokens.as_ref());
                            tokens = merge_usage(tokens, partial.tokens);
                            provider_error = Some(error);
                            break;
                        }
                    };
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
                            && let Some(paths) = self.inner.hook_config_paths.as_ref()
                            && let Some(reason) = self
                                .run_stop_hooks(
                                    paths,
                                    &context,
                                    attempt,
                                    serde_json::json!({
                                        "last_assistant_message": &final_text,
                                        "stop_hook_active": stop_continuation_used,
                                    }),
                                    &mut transcript_sequence,
                                    cancellation.clone(),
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
                                conversation.push(continuation);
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
                    )
                    .await?;
                    committed_turn = true;
                    conversation.push(assistant_message);
                    let tool_round = turn_loop.current_tool_round();
                    for call in turn.tool_calls {
                        let (effective_call, tool_result) = match self
                            .dispatch_tool(
                                &context,
                                attempt,
                                call.clone(),
                                tool_round,
                                &mut transcript_sequence,
                                cancellation.clone(),
                            )
                            .await
                        {
                            Ok(result) => result,
                            Err(error) => {
                                provider_error = Some(error);
                                break;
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
                        )
                        .await?;
                        committed_turn = true;
                        conversation.push(result_message);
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
                            )
                            .await?;
                        conversation.extend(feedback);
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
                && route_deadline.is_some_and(|deadline| tokio::time::Instant::now() < deadline)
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
                    scope: scope.clone(),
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
                if let Err(error) = self
                    .store_call(move |store| {
                        store.record_usage(CommandId::new(), usage, lease.fence)
                    })
                    .await
                {
                    finalization_error.get_or_insert(error);
                }
                if finalization_error.is_none() {
                    let failed_attempt = attempt;
                    if let Err(error) = self
                        .store_call(move |store| {
                            store.transition_attempt(
                                CommandId::new(),
                                run,
                                failed_attempt,
                                AttemptState::Failed,
                                lease.fence,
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
                    scope: scope.clone(),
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
                if let Err(error) = self
                    .store_call(move |store| {
                        store.record_usage(CommandId::new(), usage, lease.fence)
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
                match self
                    .store_call(move |store| {
                        store.transition_run(CommandId::new(), run, terminal_state, lease.fence)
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
                let attempt_transition = self
                    .store_call(move |store| {
                        store.transition_attempt(
                            CommandId::new(),
                            run,
                            attempt,
                            attempt_state,
                            lease.fence,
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
                        match self
                            .store_call(move |store| {
                                store.transition_run(
                                    CommandId::new(),
                                    run,
                                    terminal_state,
                                    lease.fence,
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
            if let Err(error) = self
                .store_call(move |store| store.release_owner(lease.fence, &release_holder))
                .await
            {
                finalization_error.get_or_insert(error);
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

    fn observe_rate_limit_window(&self, route: &RouteId, window: ProviderRateLimitWindow) {
        let Ok(mut observations) = self.inner.provider_rate_limits.lock() else {
            return;
        };
        let route_windows = observations.entry(route.clone()).or_default();
        route_windows.retain(|observed| observed.kind != window.kind);
        route_windows.push(window);
    }

    #[allow(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "Provider event ordering, correlation checks and partial-usage preservation are one stream protocol state machine."
    )]
    #[tracing::instrument(
        name = "runtime.provider_call",
        skip_all,
        fields(
            run_id = %run,
            attempt_id = %attempt,
            route_id = %route.id.as_str(),
            provider_id = %route.provider.as_str(),
            model = %route.model,
            max_output_tokens,
        )
    )]
    async fn run_provider(
        &self,
        run: RunId,
        attempt: AttemptId,
        route: Route,
        adapter: Arc<dyn Provider>,
        messages: Vec<Message>,
        tools: Vec<hull_core::ToolSchema>,
        max_output_tokens: Option<u32>,
        effort: Option<ProviderEffort>,
        route_deadline: Option<tokio::time::Instant>,
        cancellation: CancellationToken,
    ) -> Result<ProviderTurn, (RuntimeError, Box<ProviderTurn>)> {
        let route_id = route.id.clone();
        let request = ProviderRequest::new(run, attempt, route, messages, tools, max_output_tokens)
            .with_effort(effort);
        let stream: ProviderStream = tokio::select! {
            () = cancellation.cancelled() => return Err((RuntimeError::Provider(ProviderError::Cancelled), Box::new(empty_turn()))),
            () = wait_for_route_deadline(route_deadline) => return Err((RuntimeError::Provider(ProviderError::Transient), Box::new(empty_turn()))),
            result = adapter.stream(request, cancellation.clone()) => match result {
                Ok(stream) => stream,
                Err(error) => {
                    tracing::warn!(failure_class = provider_error_class(&error), "provider call failed to start");
                    return Err((RuntimeError::Provider(error), Box::new(empty_turn())));
                }
            }
        };
        let mut stream = stream;
        let mut turn = empty_turn();
        let mut sequence = 0_u64;
        let mut completed = false;
        let mut pending = BTreeMap::<u32, StartedToolCall>::new();
        loop {
            let next = tokio::select! {
                () = cancellation.cancelled() => return Err((RuntimeError::Provider(ProviderError::Cancelled), Box::new(turn))),
                () = wait_for_route_deadline(route_deadline) => return Err((RuntimeError::Provider(ProviderError::Transient), Box::new(turn))),
                item = stream.next() => item,
            };
            match next {
                Some(Ok(ProviderEvent::TextDelta(delta))) => {
                    sequence = sequence.saturating_add(1);
                    turn.text.push_str(&delta);
                    let _ = self.inner.provisional.send(ProvisionalOutput {
                        run,
                        attempt,
                        sequence,
                        text: delta,
                    });
                }
                Some(Ok(ProviderEvent::Usage(usage))) => turn.tokens = Some(usage),
                Some(Ok(ProviderEvent::RateLimitWindow(window))) => {
                    self.observe_rate_limit_window(&route_id, window);
                }
                Some(Ok(ProviderEvent::ToolCallStarted {
                    index,
                    provider_call_id,
                    name,
                })) => {
                    if name.trim().is_empty()
                        || pending
                            .values()
                            .any(|started| started.provider_call_id == provider_call_id)
                        || pending
                            .insert(
                                index,
                                StartedToolCall {
                                    provider_call_id,
                                    name,
                                    argument_fragments: String::new(),
                                    complete: None,
                                },
                            )
                            .is_some()
                    {
                        return Err((
                            RuntimeError::Provider(ProviderError::Protocol),
                            Box::new(turn),
                        ));
                    }
                }
                Some(Ok(ProviderEvent::ToolCallArgumentsDelta { index, fragment })) => {
                    let Some(started) = pending.get_mut(&index) else {
                        return Err((
                            RuntimeError::Provider(ProviderError::Protocol),
                            Box::new(turn),
                        ));
                    };
                    if started.complete.is_some() {
                        return Err((
                            RuntimeError::Provider(ProviderError::Protocol),
                            Box::new(turn),
                        ));
                    }
                    started.argument_fragments.push_str(&fragment);
                }
                Some(Ok(ProviderEvent::ToolCallComplete {
                    index,
                    provider_call_id,
                    name,
                    arguments,
                })) => {
                    let Some(started) = pending.get_mut(&index) else {
                        return Err((
                            RuntimeError::Provider(ProviderError::Protocol),
                            Box::new(turn),
                        ));
                    };
                    if started.complete.is_some()
                        || started.provider_call_id != provider_call_id
                        || started.name != name
                    {
                        return Err((
                            RuntimeError::Provider(ProviderError::Protocol),
                            Box::new(turn),
                        ));
                    }
                    if !started.argument_fragments.is_empty() {
                        let Ok(fragment_arguments) =
                            serde_json::from_str::<serde_json::Value>(&started.argument_fragments)
                        else {
                            return Err((
                                RuntimeError::Provider(ProviderError::Protocol),
                                Box::new(turn),
                            ));
                        };
                        if fragment_arguments != arguments {
                            return Err((
                                RuntimeError::Provider(ProviderError::Protocol),
                                Box::new(turn),
                            ));
                        }
                    }
                    let call = match provider_tool_call::from_provider_event(
                        ToolCallId::new(),
                        name,
                        arguments,
                        provider_call_id,
                    ) {
                        Ok(call) => call,
                        Err(_invalid_name) => {
                            return Err((
                                RuntimeError::Provider(ProviderError::Protocol),
                                Box::new(turn),
                            ));
                        }
                    };
                    started.complete = Some(call);
                }
                Some(Ok(ProviderEvent::Completed)) => {
                    completed = true;
                    break;
                }
                Some(Ok(ProviderEvent::Incomplete)) => {
                    return Err((
                        RuntimeError::Provider(ProviderError::Protocol),
                        Box::new(turn),
                    ));
                }
                Some(Err(error)) => {
                    tracing::warn!(
                        failure_class = provider_error_class(&error),
                        "provider stream failed"
                    );
                    return Err((RuntimeError::Provider(error), Box::new(turn)));
                }
                Some(Ok(_)) => {
                    return Err((
                        RuntimeError::Provider(ProviderError::UnsupportedCapability),
                        Box::new(turn),
                    ));
                }
                None => break,
            }
        }
        if completed {
            for mut started in pending.into_values() {
                let Some(call) = started.complete.take() else {
                    return Err((
                        RuntimeError::Provider(ProviderError::Protocol),
                        Box::new(turn),
                    ));
                };
                turn.tool_calls.push(call);
            }
            Ok(turn)
        } else {
            Err((
                RuntimeError::Provider(ProviderError::Protocol),
                Box::new(turn),
            ))
        }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "The intent, dispatch marker, execution and settlement sequence must remain auditable in one broker path."
    )]
    #[tracing::instrument(
        name = "runtime.tool",
        skip_all,
        fields(
            run_id = %context.run,
            attempt_id = %attempt,
            tool_call_id = %call.id(),
            tool_round,
        )
    )]
    async fn dispatch_tool(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        mut call: ToolCall,
        tool_round: u64,
        transcript_sequence: &mut u64,
        cancellation: CancellationToken,
    ) -> Result<(ToolCall, hull_core::ToolResult), RuntimeError> {
        let project = context.scope.project();
        let registration = self
            .inner
            .tools
            .get(&(Some(project), call.name().to_owned()))
            .or_else(|| self.inner.tools.get(&(None, call.name().to_owned())))
            .cloned();
        let Some(registration) = registration else {
            if self
                .inner
                .tools
                .keys()
                .any(|(tool_project, name)| *tool_project != Some(project) && name == call.name())
            {
                return Ok((
                    call.clone(),
                    hull_core::ToolResult::new(
                        call.id(),
                        EffectId::new(),
                        ToolOutcome::Denied {
                            reason: "tool is not authorized for this project".into(),
                        },
                    ),
                ));
            }
            return Err(RuntimeError::UnknownTool);
        };
        let is_mcp = matches!(&registration.backend, ToolBackend::Mcp { .. });
        if call.provider_call_id().is_none()
            || (!is_mcp
                && !tool_schema::tool_arguments_match(
                    &registration.schema().schema,
                    call.arguments(),
                ))
        {
            return Err(RuntimeError::InvalidToolArguments);
        }
        if let Some(paths) = self.inner.hook_config_paths.clone() {
            match self
                .run_pre_tool_use_hooks(PreToolUseSpec {
                    paths: &paths,
                    context,
                    attempt,
                    schema: &registration.schema().schema,
                    call: call.clone(),
                    sequence: transcript_sequence,
                    cancellation: cancellation.clone(),
                })
                .await?
            {
                Ok(transformed) => call = transformed,
                Err(outcome) => {
                    return Ok((
                        call.clone(),
                        hull_core::ToolResult::new(call.id(), EffectId::new(), outcome),
                    ));
                }
            }
        }
        if let ToolBackend::Mcp { project, .. } = &registration.backend
            && *project != context.scope.project()
        {
            return Ok((
                call.clone(),
                hull_core::ToolResult::new(
                    call.id(),
                    EffectId::new(),
                    ToolOutcome::Denied {
                        reason: "MCP server is not authorized for this project".into(),
                    },
                ),
            ));
        }
        validate_tool_backend(&registration.backend, context, &call)?;
        let project_shell_root = if matches!(&registration.backend, ToolBackend::ProjectShell)
            && matches!(
                call.arguments()
                    .get("action")
                    .and_then(serde_json::Value::as_str),
                None | Some("run" | "start")
            ) {
            let roster = self.project_roster(project, 1).await?;
            let root = match roster.project.root {
                Some(root) => root,
                None => std::env::current_dir().map_err(|_| RuntimeError::InvalidProjectRoot)?,
            };
            let root = fs::canonicalize(root).map_err(|_| RuntimeError::InvalidProjectRoot)?;
            if !root.is_dir() {
                return Err(RuntimeError::InvalidProjectRoot);
            }
            Some(root)
        } else {
            None
        };

        let arguments = serde_json::to_vec(call.arguments())
            .map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        let arguments_hash = ContentHash::sha256(&arguments);
        let effect = EffectId::new();
        let run = context.run;
        let fence = context.owner;
        let call_id = call.id();
        let tool_name = call.name().to_owned();
        if !is_mcp {
            let arguments_hash = arguments_hash.clone();
            self.store_call(move |store| {
                store.record_effect_intent(
                    CommandId::new(),
                    run,
                    attempt,
                    effect,
                    call_id,
                    &tool_name,
                    arguments_hash.clone(),
                    fence,
                )
            })
            .await?;

            if cancellation.is_cancelled() {
                return Err(RuntimeError::Provider(ProviderError::Cancelled));
            }
            let effect_for_dispatch = effect;
            self.store_call(move |store| {
                store.validate_owner(fence, Timestamp::from_utc(chrono::Utc::now()))?;
                store.mark_effect_dispatched(CommandId::new(), effect_for_dispatch, fence)
            })
            .await
            .map_err(|_| RuntimeError::EffectOutcomeUncertain)?;
        }

        let outcome = if cancellation.is_cancelled() && !is_mcp {
            ToolOutcome::Unknown {
                reason: "dispatch was admitted but execution did not start".into(),
            }
        } else if let ToolBackend::ProjectFileRead { project, root } = &registration.backend {
            match self
                .project_file_read(
                    *project,
                    root.clone(),
                    context,
                    tool_round,
                    &call,
                    cancellation.clone(),
                )
                .await
            {
                Ok(outcome) => outcome,
                Err(_) => ToolOutcome::Error {
                    code: "file_read_failed".into(),
                    message: "project file could not be read".into(),
                },
            }
        } else if let ToolBackend::ProjectFileWrite { project, root } = &registration.backend {
            self.project_file_write(
                *project,
                root.clone(),
                &ProjectMutationContext::new(context.clone(), tool_round)
                    .ok_or(RuntimeError::InvalidToolArguments)?,
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectEdit { project, root } = &registration.backend {
            project_edit::edit(
                self,
                *project,
                root.clone(),
                context,
                &ProjectMutationContext::new(context.clone(), tool_round)
                    .ok_or(RuntimeError::InvalidToolArguments)?,
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectApplyPatch { project, root } = &registration.backend {
            self.apply_project_patch(
                *project,
                root.clone(),
                &ProjectMutationContext::new(context.clone(), tool_round)
                    .ok_or(RuntimeError::InvalidToolArguments)?,
                &call,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::ProjectGrep { project, root } = &registration.backend {
            project_search::grep(*project, root.clone(), context, &call, cancellation.clone()).await
        } else if let ToolBackend::ProjectGlob { project, root } = &registration.backend {
            project_search::glob(*project, root.clone(), context, &call, cancellation.clone()).await
        } else if let ToolBackend::ProjectListDir { project, root } = &registration.backend {
            project_list_dir::list_dir(*project, root.clone(), context, &call, cancellation.clone())
                .await
        } else if let ToolBackend::Skill { user_root } = &registration.backend {
            let roster = self.project_roster(project, 1).await?;
            let project_root = roster.project.root.as_deref().map(Path::new);
            let registry = SkillRegistry::discover(project_root, Some(user_root));
            let name = call.arguments()["name"].as_str().unwrap_or_default();
            match registry.load_for_model(name) {
                Ok(skill) => ToolOutcome::Success {
                    content: vec![ContentBlock::Text {
                        text: format!("# {}\n\n{}", skill.metadata.name, skill.body),
                    }],
                },
                Err(_) => ToolOutcome::Error {
                    code: "skill_unavailable".into(),
                    message: "skill is unavailable or cannot be loaded".into(),
                },
            }
        } else if matches!(&registration.backend, ToolBackend::ProjectShell) {
            self.execute_project_shell(project_shell_root, context, &call, cancellation.clone())
                .await
        } else if let ToolBackend::BoundedProcess {
            project,
            root,
            executable,
            fixed_args,
            timeout,
            max_input_bytes,
            max_output_bytes,
        } = &registration.backend
        {
            run_bounded_process(
                ProcessRunConfig {
                    project: *project,
                    root: root.clone(),
                    executable: executable.clone(),
                    fixed_args: fixed_args.clone(),
                    stdin_data: Some(
                        call.arguments()["input"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                    ),
                    timeout: *timeout,
                    environment: Vec::new(),
                    max_input_bytes: *max_input_bytes,
                    max_output_bytes: *max_output_bytes,
                    capture_error_output: false,
                },
                context,
                cancellation.clone(),
            )
            .await
        } else if let ToolBackend::Mcp {
            session,
            catalog_revision,
            ..
        } = &registration.backend
        {
            self.invoke_mcp_tool(
                context,
                attempt,
                &call,
                effect,
                arguments_hash,
                &registration.schema().schema_hash,
                catalog_revision,
                session,
                cancellation,
            )
            .await?
        } else {
            match &registration.backend {
                ToolBackend::Host(tool) => match tool
                    .invoke(
                        ToolExecutionContext {
                            run: context.clone(),
                            attempt,
                            effect,
                        },
                        call.clone(),
                        cancellation,
                    )
                    .await
                {
                    Ok(ToolOutcome::Cancelled) => ToolOutcome::Unknown {
                        reason: "tool execution was cancelled after dispatch admission".into(),
                    },
                    Ok(outcome) => outcome,
                    Err(ToolFailure) => ToolOutcome::Unknown {
                        reason: "tool execution returned no definitive outcome".into(),
                    },
                },
                _ => ToolOutcome::Error {
                    code: "tool_backend_unavailable".into(),
                    message: "registered tool backend could not be invoked".into(),
                },
            }
        };
        tracing::info!(
            outcome = tool_outcome_class(&outcome),
            "tool execution finished"
        );
        let effect_for_settlement = effect;
        let recorded_dispatch_fence = fence;
        let outcome_for_settlement = outcome.clone();
        self.store_call(move |store| {
            store.settle_effect(
                CommandId::new(),
                effect_for_settlement,
                outcome_for_settlement,
                recorded_dispatch_fence,
            )
        })
        .await
        .map_err(|_| RuntimeError::EffectOutcomeUncertain)?;
        Ok((call, hull_core::ToolResult::new(call_id, effect, outcome)))
    }

    #[allow(
        clippy::too_many_lines,
        reason = "The run, start, read and cancel actions share one tool-dispatch boundary and reuse the same run-scoped access context."
    )]
    async fn execute_project_shell(
        &self,
        root: Option<PathBuf>,
        context: &RunContext,
        call: &ToolCall,
        cancellation: CancellationToken,
    ) -> ToolOutcome {
        let arguments = call.arguments();
        let action = arguments
            .get("action")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("run");
        let project = context.scope.project();
        match action {
            "run" => {
                let Some(command) = arguments.get("command").and_then(serde_json::Value::as_str)
                else {
                    return ToolOutcome::Error {
                        code: "invalid_shell_action".into(),
                        message: "run requires a command".into(),
                    };
                };
                let Some(root) = root else {
                    return ToolOutcome::Error {
                        code: "project_root_unavailable".into(),
                        message: "project root could not be resolved".into(),
                    };
                };
                run_bounded_process(
                    ProcessRunConfig {
                        project,
                        root,
                        executable: PathBuf::from("/bin/sh"),
                        fixed_args: vec!["-c".into(), command.to_owned()],
                        stdin_data: None,
                        timeout: std::time::Duration::from_secs(
                            project_shell_timeout_seconds(arguments)
                                .unwrap_or(DEFAULT_PROJECT_SHELL_TIMEOUT_SECONDS),
                        ),
                        environment: project_shell_environment(std::env::vars_os()),
                        max_input_bytes: 0,
                        max_output_bytes: 64 * 1024,
                        capture_error_output: false,
                    },
                    context,
                    cancellation,
                )
                .await
            }
            "start" => {
                let Some(command) = arguments.get("command").and_then(serde_json::Value::as_str)
                else {
                    return ToolOutcome::Error {
                        code: "invalid_shell_action".into(),
                        message: "start requires a command".into(),
                    };
                };
                let Some(root) = root else {
                    return ToolOutcome::Error {
                        code: "project_root_unavailable".into(),
                        message: "project root could not be resolved".into(),
                    };
                };
                if cancellation.is_cancelled() {
                    return ToolOutcome::Unknown {
                        reason: "background process was admitted but not started".into(),
                    };
                }
                let timeout = std::time::Duration::from_secs(
                    project_shell_timeout_seconds(arguments)
                        .unwrap_or(DEFAULT_PROJECT_SHELL_TIMEOUT_SECONDS),
                );
                let manager = self.inner.shell_tasks.clone();
                let Ok(handle) = manager.start(project, context.owner, context.run) else {
                    return ToolOutcome::Error {
                        code: "shell_task_capacity".into(),
                        message: "background task capacity is full".into(),
                    };
                };
                let id = handle.id.clone();
                let output = handle.output.clone();
                let worker_output = output.clone();
                let worker_manager = manager.clone();
                let worker_context = context.clone();
                let worker_id = id.clone();
                let command = command.to_owned();
                let task_cancellation = handle.cancellation.clone();
                let cancellation_observer = task_cancellation.clone();
                let join = tokio::spawn(async move {
                    let outcome = run_bounded_process_with_output(
                        ProcessRunConfig {
                            project,
                            root,
                            executable: PathBuf::from("/bin/sh"),
                            fixed_args: vec!["-c".into(), command],
                            stdin_data: None,
                            timeout,
                            environment: project_shell_environment(std::env::vars_os()),
                            max_input_bytes: 0,
                            max_output_bytes: 64 * 1024,
                            capture_error_output: false,
                        },
                        &worker_context,
                        task_cancellation,
                        Some(worker_output.clone()),
                    )
                    .await;
                    let cleanup_complete = worker_output.cleanup_complete();
                    let completion = match outcome {
                        ToolOutcome::Success { .. } => shell::ShellTaskCompletion {
                            status: "completed",
                            exit_code: worker_output.exit_code(),
                            detail: None,
                            cleanup_complete,
                        },
                        ToolOutcome::Error { code, message } => shell::ShellTaskCompletion {
                            status: "failed",
                            exit_code: worker_output.exit_code(),
                            detail: Some(format!("{code}: {message}")),
                            cleanup_complete,
                        },
                        ToolOutcome::Unknown { reason } => shell::ShellTaskCompletion {
                            status: if cancellation_observer.is_cancelled()
                                && cleanup_complete == Some(true)
                            {
                                "cancelled"
                            } else {
                                "uncertain"
                            },
                            exit_code: worker_output.exit_code(),
                            detail: Some(reason),
                            cleanup_complete,
                        },
                        ToolOutcome::Cancelled => shell::ShellTaskCompletion {
                            status: "cancelled",
                            exit_code: worker_output.exit_code(),
                            detail: None,
                            cleanup_complete,
                        },
                        ToolOutcome::Denied { reason } => shell::ShellTaskCompletion {
                            status: "denied",
                            exit_code: worker_output.exit_code(),
                            detail: Some(reason),
                            cleanup_complete,
                        },
                    };
                    worker_manager.finish(&worker_id, completion);
                });
                if manager.attach(&id, join).await.is_err() {
                    handle.cancellation.cancel();
                    return ToolOutcome::Unknown {
                        reason: "background task was admitted but its worker could not be attached"
                            .into(),
                    };
                }
                shell_task_outcome(manager.read(
                    &id,
                    project,
                    context.owner,
                    context.run,
                    0,
                    shell::MAX_READ_BYTES,
                ))
            }
            "read" | "cancel" => {
                let Some(id) = arguments.get("task_id").and_then(serde_json::Value::as_str) else {
                    return ToolOutcome::Error {
                        code: "invalid_shell_action".into(),
                        message: "read and cancel require a task_id".into(),
                    };
                };
                let result = if action == "cancel" {
                    self.inner
                        .shell_tasks
                        .cancel(id, project, context.owner, context.run)
                        .await
                } else {
                    self.inner.shell_tasks.read(
                        id,
                        project,
                        context.owner,
                        context.run,
                        arguments
                            .get("after_offset")
                            .and_then(serde_json::Value::as_u64)
                            .unwrap_or(0),
                        arguments
                            .get("max_bytes")
                            .and_then(serde_json::Value::as_u64)
                            .map_or(shell::MAX_READ_BYTES, |bytes| {
                                usize::try_from(bytes).unwrap_or(shell::MAX_READ_BYTES)
                            }),
                    )
                };
                shell_task_outcome(result)
            }
            _ => ToolOutcome::Error {
                code: "invalid_shell_action".into(),
                message: "unsupported shell action".into(),
            },
        }
    }

    async fn skill_model_index(&self, project: ProjectId) -> Option<String> {
        let registration = self.inner.tools.get(&(None, "skill".to_owned()))?;
        let ToolBackend::Skill { user_root } = &registration.backend else {
            return None;
        };
        let roster = self.project_roster(project, 1).await.ok()?;
        let project_root = roster.project.root.as_deref().map(Path::new);
        Some(SkillRegistry::discover(project_root, Some(user_root)).model_index())
    }

    #[allow(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "Scope validation, durable dispatch admission, and uncertain-result mapping form one broker state machine."
    )]
    async fn invoke_mcp_tool(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        call: &ToolCall,
        effect: EffectId,
        arguments_hash: ContentHash,
        schema_hash: &ContentHash,
        catalog_revision: &ContentHash,
        session: &McpSession,
        cancellation: CancellationToken,
    ) -> Result<ToolOutcome, RuntimeError> {
        const MCP_CALL_TIMEOUT: i64 = 30;
        let request = McpCall::new(
            context.clone(),
            effect,
            call.clone(),
            catalog_revision.clone(),
            schema_hash.clone(),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(MCP_CALL_TIMEOUT)),
        );
        let expected_context = context.clone();
        let expected_call = call.clone();
        let expected_schema = schema_hash.clone();
        let expected_catalog = catalog_revision.clone();
        let intent_attempted = Arc::new(AtomicBool::new(false));
        let dispatch_attempted = Arc::new(AtomicBool::new(false));
        let intent_attempted_for_callback = intent_attempted.clone();
        let dispatch_attempted_for_callback = dispatch_attempted.clone();
        let runtime = self.clone();
        let cancellation_for_callback = cancellation.clone();
        let session_project = session.key().project();
        let broker: &EffectBroker = &move |request: &McpCall| -> Pin<
            Box<dyn Future<Output = Result<(), McpError>> + Send + '_>,
        > {
            let request = request.clone();
            let runtime = runtime.clone();
            let expected_context = expected_context.clone();
            let expected_call = expected_call.clone();
            let expected_schema = expected_schema.clone();
            let expected_catalog = expected_catalog.clone();
            let intent_attempted = intent_attempted_for_callback.clone();
            let dispatch_attempted = dispatch_attempted_for_callback.clone();
            let cancellation = cancellation_for_callback.clone();
            let arguments_hash = arguments_hash.clone();
            Box::pin(async move {
                if request.context != expected_context
                    || request.effect_id != effect
                    || request.call != expected_call
                    || request.schema_hash != expected_schema
                    || request.catalog_revision != expected_catalog
                    || request.context.scope.project() != session_project
                {
                    return Err(McpError::Broker("Runtime scope validation failed".into()));
                }
                let run = request.context.run;
                let fence = request.context.owner;
                let call_id = request.call.id();
                let tool_name = request.call.name().to_owned();
                intent_attempted.store(true, Ordering::Release);
                runtime
                    .store_call(move |store| {
                        store.record_effect_intent(
                            CommandId::new(),
                            run,
                            attempt,
                            effect,
                            call_id,
                            &tool_name,
                            arguments_hash,
                            fence,
                        )
                    })
                    .await
                    .map_err(|_| McpError::Broker("Runtime could not record tool intent".into()))?;
                if cancellation.is_cancelled() {
                    return Err(McpError::Broker(
                        "Runtime cancellation prevented dispatch".into(),
                    ));
                }
                dispatch_attempted.store(true, Ordering::Release);
                runtime
                    .store_call(move |store| {
                        store.validate_owner(fence, Timestamp::from_utc(chrono::Utc::now()))?;
                        store.mark_effect_dispatched(CommandId::new(), effect, fence)
                    })
                    .await
                    .map_err(|_| {
                        McpError::Broker("Runtime dispatch admission is uncertain".into())
                    })?;
                Ok(())
            })
        };

        match session.invoke(&request, broker, &cancellation).await {
            Ok(result) => Ok(result.outcome().clone()),
            Err(InvocationError::Uncertain { .. }) => Ok(ToolOutcome::Unknown {
                reason: "MCP dispatch outcome is uncertain; the call will not be replayed".into(),
            }),
            Err(InvocationError::BeforeDispatch(
                McpError::CancelledBeforeDispatch | McpError::Closed,
            )) => Err(RuntimeError::Provider(ProviderError::Cancelled)),
            Err(InvocationError::BeforeDispatch(_))
                if dispatch_attempted.load(Ordering::Acquire) =>
            {
                Ok(ToolOutcome::Unknown {
                    reason: "MCP dispatch admission is uncertain; the call will not be replayed"
                        .into(),
                })
            }
            Err(InvocationError::BeforeDispatch(McpError::Broker(_)))
                if intent_attempted.load(Ordering::Acquire) =>
            {
                Err(RuntimeError::EffectOutcomeUncertain)
            }
            Err(InvocationError::BeforeDispatch(_)) => Err(RuntimeError::McpCallRejected),
        }
    }

    async fn project_file_write(
        &self,
        project: ProjectId,
        root: PathBuf,
        context: &ProjectMutationContext,
        call: &ToolCall,
        cancellation: CancellationToken,
    ) -> ToolOutcome {
        if cancellation.is_cancelled() {
            return ToolOutcome::Unknown {
                reason: "write was admitted but did not start".into(),
            };
        }
        let Ok(path) =
            ProjectRelativePath::new(call.arguments()["path"].as_str().unwrap_or_default())
        else {
            return ToolOutcome::Error {
                code: "invalid_path".into(),
                message: "project-relative path is invalid".into(),
            };
        };
        let file_contents = call.arguments()["content"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let expected_hash = call.arguments()["expected_hash"]
            .as_str()
            .map(|value| ContentHash::new(value.to_owned()))
            .transpose();
        let Ok(expected_hash) = expected_hash else {
            return ToolOutcome::Error {
                code: "invalid_hash".into(),
                message: "expected content hash is invalid".into(),
            };
        };
        if file_contents.len() > MAX_PROJECT_FILE_BYTES {
            return ToolOutcome::Error {
                code: "file_too_large".into(),
                message: "project file exceeds the write limit".into(),
            };
        }
        let bytes = file_contents.into_bytes();
        match self
            .write_project_file_for_turn(
                project,
                root,
                context,
                path,
                expected_hash,
                bytes,
                cancellation,
            )
            .await
        {
            Ok(Some(record)) => project_mutation::staged_write_outcome(&record),
            Ok(None) => ToolOutcome::Error {
                code: "write_conflict".into(),
                message: "project file changed before the write could be installed".into(),
            },
            Err(RuntimeError::Provider(ProviderError::Cancelled)) => ToolOutcome::Unknown {
                reason: "write was admitted but did not start".into(),
            },
            Err(RuntimeError::EffectOutcomeUncertain) => ToolOutcome::Unknown {
                reason: "project write installation outcome requires reconciliation".into(),
            },
            Err(RuntimeError::Store(error))
                if error.is_kind(&StoreError::InvalidStagedWritePath) =>
            {
                ToolOutcome::Error {
                    code: "invalid_path".into(),
                    message: "project-relative path or root is invalid".into(),
                }
            }
            Err(_) => ToolOutcome::Error {
                code: "write_prepare_failed".into(),
                message: "project write could not be staged".into(),
            },
        }
    }

    async fn cleanup_failed_attempt_admission(
        &self,
        project: ProjectId,
        run: RunId,
        attempt: AttemptId,
        fence: OwnerFence,
        holder: String,
    ) -> Result<(), RuntimeError> {
        let cleanup_result = async {
            let snapshot = self
                .store_call(move |store| store.recovery_snapshot(project))
                .await?;
            let Some(run_record) = snapshot
                .runs
                .iter()
                .find(|record| record.context.run == run)
            else {
                return Ok(());
            };
            if run_record.state == RunState::Interrupted {
                return Ok(());
            }
            if snapshot.attempts.iter().any(|record| {
                record.run == run
                    && record.attempt == attempt
                    && record.state == AttemptState::Running
            }) {
                self.store_call(move |store| {
                    store.transition_attempt(
                        CommandId::new(),
                        run,
                        attempt,
                        AttemptState::Failed,
                        fence,
                    )
                })
                .await?;
            }
            if run_record.state == RunState::Running {
                self.store_call(move |store| {
                    store.transition_run(CommandId::new(), run, RunState::Failed, fence)
                })
                .await?;
            }
            Ok::<(), RuntimeError>(())
        }
        .await;
        let release_result = self
            .store_call(move |store| store.release_owner(fence, &holder))
            .await;
        cleanup_result?;
        release_result?;
        Ok(())
    }

    async fn persist_transcript(
        &self,
        project: ProjectId,
        run: RunId,
        attempt: AttemptId,
        sequence: u64,
        message: Message,
        fence: OwnerFence,
    ) -> Result<ArtifactRef, RuntimeError> {
        let bytes = serde_json::to_vec(&message).map_err(|_| RuntimeError::ArtifactWrite)?;
        let path = ProjectRelativePath::new(format!(
            "{project}/transcripts/{run}-{attempt}-{sequence}.json"
        ))
        .map_err(|_| RuntimeError::ArtifactWrite)?;
        let full_path = self.inner.artifact_root.join(path.as_str());
        let hash = ContentHash::sha256(&bytes);
        tokio::task::spawn_blocking(move || write_artifact(&full_path, &bytes))
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)??;
        let artifact = ArtifactRef {
            path,
            content_hash: hash,
            media_type: Some("application/json".to_owned()),
        };
        self.store_call(move |store| {
            store.commit_transcript(CommandId::new(), run, artifact.clone(), sequence, fence)?;
            Ok(artifact)
        })
        .await
    }

    async fn run_pre_tool_use_hooks(
        &self,
        spec: PreToolUseSpec<'_>,
    ) -> Result<Result<ToolCall, ToolOutcome>, RuntimeError> {
        let PreToolUseSpec {
            paths,
            context,
            attempt,
            schema,
            mut call,
            sequence,
            cancellation,
        } = spec;
        let config = hooks::load_hook_config(&paths.user_data_dir, &paths.project_root);
        for diagnostic in config.diagnostics {
            let message = hook_diagnostic_message(diagnostic.source.label(), diagnostic.message);
            *sequence = sequence.saturating_add(1);
            self.persist_transcript(
                context.scope.project(),
                context.run,
                attempt,
                *sequence,
                message,
                context.owner,
            )
            .await?;
        }
        let handlers = config
            .handlers
            .into_iter()
            .filter(|handler| {
                handler.event == hooks::HookEvent::PreToolUse
                    && handler
                        .matcher
                        .as_deref()
                        .is_none_or(|matcher| matcher == call.name())
            })
            .collect::<Vec<_>>();
        for handler in handlers {
            let input = serde_json::json!({
                "tool_name": call.name(),
                "tool_input": call.arguments(),
            });
            let (messages, outcome) = self
                .execute_hook_handler(
                    HookExecutionSpec {
                        paths,
                        handler: &handler,
                        context,
                        attempt,
                        event_input: input,
                    },
                    sequence,
                    cancellation.clone(),
                )
                .await?;
            let _ = messages;
            match hooks::pre_tool_use_decision(&outcome) {
                Ok(hooks::BeforeDispatchDecision::Continue { .. }) => {}
                Ok(hooks::BeforeDispatchDecision::Veto { reason }) => {
                    return Ok(Err(ToolOutcome::Denied {
                        reason: hooks::redact_sensitive_text(&reason),
                    }));
                }
                Ok(hooks::BeforeDispatchDecision::Transform(input)) => {
                    if !tool_schema::tool_arguments_match(schema, &input) {
                        return Ok(Err(ToolOutcome::Error {
                            code: "invalid_hook_input".into(),
                            message: "PreToolUse replacement input did not match the tool schema; tool was not dispatched".into(),
                        }));
                    }
                    let provider_call_id = call
                        .provider_call_id()
                        .cloned()
                        .ok_or(RuntimeError::InvalidToolArguments)?;
                    call = ToolCall::new(call.id(), call.name(), input)
                        .map_err(|_| RuntimeError::InvalidToolArguments)?
                        .with_provider_call_id(provider_call_id);
                }
                Err(reason) => {
                    return Ok(Err(ToolOutcome::Error {
                        code: "hook_failed".into(),
                        message: format!(
                            "PreToolUse hook failed: {reason}; tool was not dispatched"
                        ),
                    }));
                }
            }
        }
        Ok(Ok(call))
    }

    async fn run_user_prompt_submit_hooks(
        &self,
        paths: hooks::HookConfigPaths,
        context: &RunContext,
        attempt: AttemptId,
        mut sequence: u64,
        prompt: String,
        cancellation: CancellationToken,
    ) -> Result<(Vec<Message>, hooks::BeforeDispatchDecision, u64), RuntimeError> {
        let config = hooks::load_hook_config(&paths.user_data_dir, &paths.project_root);
        let mut transcript = Vec::new();
        for diagnostic in config.diagnostics {
            let message = hook_diagnostic_message(diagnostic.source.label(), diagnostic.message);
            sequence = sequence.saturating_add(1);
            self.persist_transcript(
                context.scope.project(),
                context.run,
                attempt,
                sequence,
                message.clone(),
                context.owner,
            )
            .await?;
            transcript.push(message);
        }
        let handlers = config
            .handlers
            .into_iter()
            .filter(|handler| {
                handler.event == hooks::HookEvent::UserPromptSubmit && handler.matcher.is_none()
            })
            .collect::<Vec<_>>();
        let mut contexts = Vec::new();
        let mut veto = None;
        for handler in handlers {
            let (mut messages, outcome) = self
                .execute_hook_handler(
                    HookExecutionSpec {
                        paths: &paths,
                        handler: &handler,
                        context,
                        attempt,
                        event_input: serde_json::json!({ "prompt": &prompt }),
                    },
                    &mut sequence,
                    cancellation.clone(),
                )
                .await?;
            transcript.append(&mut messages);
            match hooks::user_prompt_submit_decision(&outcome) {
                Ok(hooks::BeforeDispatchDecision::Continue {
                    additional_context: Some(text),
                }) => {
                    contexts.push(hooks::redact_sensitive_text(&text));
                }
                Ok(
                    hooks::BeforeDispatchDecision::Continue {
                        additional_context: None,
                    }
                    | hooks::BeforeDispatchDecision::Transform(_),
                ) => {}
                Ok(hooks::BeforeDispatchDecision::Veto { reason }) => {
                    veto = Some(hooks::redact_sensitive_text(&reason));
                    break;
                }
                Err(reason) => {
                    let diagnostic = hook_diagnostic_message(handler.source.label(), reason);
                    sequence = sequence.saturating_add(1);
                    self.persist_transcript(
                        context.scope.project(),
                        context.run,
                        attempt,
                        sequence,
                        diagnostic.clone(),
                        context.owner,
                    )
                    .await?;
                    transcript.push(diagnostic);
                    self.persist_hook_completion(context, attempt, &mut sequence, "failed")
                        .await?;
                    return Err(RuntimeError::HookFailed);
                }
            }
        }
        let status = if veto.is_some() { "vetoed" } else { "accepted" };
        self.persist_hook_completion(context, attempt, &mut sequence, status)
            .await?;
        let decision = match veto {
            Some(reason) => hooks::BeforeDispatchDecision::Veto { reason },
            None => hooks::BeforeDispatchDecision::Continue {
                additional_context: (!contexts.is_empty()).then(|| contexts.join("\n\n")),
            },
        };
        Ok((transcript, decision, sequence))
    }

    async fn run_post_tool_use_hooks(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        call: &ToolCall,
        tool_outcome: &ToolOutcome,
        sequence: &mut u64,
        cancellation: CancellationToken,
    ) -> Result<Vec<Message>, RuntimeError> {
        let Some(paths) = self.inner.hook_config_paths.clone() else {
            return Ok(Vec::new());
        };
        let config = hooks::load_hook_config(&paths.user_data_dir, &paths.project_root);
        let mut visible_messages = Vec::new();
        for diagnostic in config.diagnostics {
            self.persist_hook_diagnostic(
                context,
                attempt,
                sequence,
                diagnostic.source.label(),
                diagnostic.message,
                &mut visible_messages,
            )
            .await?;
        }
        let handlers = config.handlers.into_iter().filter(|handler| {
            handler.event == hooks::HookEvent::PostToolUse
                && handler
                    .matcher
                    .as_deref()
                    .is_none_or(|matcher| matcher == call.name())
        });
        let outcome =
            serde_json::to_value(tool_outcome).map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        for handler in handlers {
            let event_input = serde_json::json!({
                "tool_name": call.name(),
                "tool_input": call.arguments(),
                "tool_result": outcome,
            });
            let (_, process_outcome) = self
                .execute_hook_handler(
                    HookExecutionSpec {
                        paths: &paths,
                        handler: &handler,
                        context,
                        attempt,
                        event_input,
                    },
                    sequence,
                    cancellation.clone(),
                )
                .await?;
            match hooks::post_tool_use_feedback(&process_outcome) {
                Ok(Some(feedback)) => {
                    let message = Message::new(
                        MessageId::new(),
                        Role::System,
                        vec![ContentBlock::Text {
                            text: format!(
                                "Feedback from PostToolUse hook for {}:\n{}",
                                call.name(),
                                hooks::redact_sensitive_text(&feedback)
                            ),
                        }],
                    );
                    *sequence = sequence.saturating_add(1);
                    self.persist_transcript(
                        context.scope.project(),
                        context.run,
                        attempt,
                        *sequence,
                        message.clone(),
                        context.owner,
                    )
                    .await?;
                    visible_messages.push(message);
                }
                Ok(None) => {}
                Err(reason) => {
                    self.persist_hook_diagnostic(
                        context,
                        attempt,
                        sequence,
                        handler.source.label(),
                        reason,
                        &mut visible_messages,
                    )
                    .await?;
                }
            }
        }
        Ok(visible_messages)
    }

    async fn run_stop_hooks(
        &self,
        paths: &hooks::HookConfigPaths,
        context: &RunContext,
        attempt: AttemptId,
        event_input: serde_json::Value,
        sequence: &mut u64,
        cancellation: CancellationToken,
    ) -> Result<Option<String>, RuntimeError> {
        let config = hooks::load_hook_config(&paths.user_data_dir, &paths.project_root);
        let mut visible_messages = Vec::new();
        for diagnostic in config.diagnostics {
            self.persist_hook_diagnostic(
                context,
                attempt,
                sequence,
                diagnostic.source.label(),
                diagnostic.message,
                &mut visible_messages,
            )
            .await?;
        }
        let mut continuation = None;
        for handler in config
            .handlers
            .into_iter()
            .filter(|handler| handler.event == hooks::HookEvent::Stop)
        {
            let (_, outcome) = self
                .execute_hook_handler(
                    HookExecutionSpec {
                        paths,
                        handler: &handler,
                        context,
                        attempt,
                        event_input: event_input.clone(),
                    },
                    sequence,
                    cancellation.clone(),
                )
                .await?;
            match hooks::stop_decision(&outcome) {
                Ok(hooks::StopDecision::Complete) => {}
                Ok(hooks::StopDecision::Continue { reason }) => {
                    continuation.get_or_insert(reason);
                }
                Err(reason) => {
                    self.persist_hook_diagnostic(
                        context,
                        attempt,
                        sequence,
                        handler.source.label(),
                        reason,
                        &mut visible_messages,
                    )
                    .await?;
                }
            }
        }
        if let Some(reason) = continuation {
            if cancellation.is_cancelled() {
                self.persist_hook_diagnostic(
                    context,
                    attempt,
                    sequence,
                    "Stop hook",
                    "continuation was not admitted because the run was cancelled",
                    &mut visible_messages,
                )
                .await?;
                return Ok(None);
            }
            Ok(Some(reason))
        } else {
            Ok(None)
        }
    }

    async fn persist_hook_diagnostic(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        sequence: &mut u64,
        source: &'static str,
        reason: &'static str,
        visible_messages: &mut Vec<Message>,
    ) -> Result<(), RuntimeError> {
        let message = hook_diagnostic_message(source, reason);
        *sequence = sequence.saturating_add(1);
        self.persist_transcript(
            context.scope.project(),
            context.run,
            attempt,
            *sequence,
            message.clone(),
            context.owner,
        )
        .await?;
        visible_messages.push(message);
        Ok(())
    }

    #[tracing::instrument(
        name = "runtime.hook",
        skip_all,
        fields(
            run_id = %spec.context.run,
            attempt_id = %spec.attempt,
            hook_event = %spec.handler.event.as_str(),
            hook_source = %spec.handler.source.label(),
            hook_order = spec.handler.order,
        )
    )]
    async fn execute_hook_handler(
        &self,
        spec: HookExecutionSpec<'_>,
        sequence: &mut u64,
        cancellation: CancellationToken,
    ) -> Result<(Vec<Message>, ToolOutcome), RuntimeError> {
        let HookExecutionSpec {
            paths,
            handler,
            context,
            attempt,
            event_input,
        } = spec;
        let invocation = Self::prepare_hook_invocation(paths, handler, context, event_input)?;
        self.record_hook_invocation(context, attempt, sequence, &invocation)
            .await?;
        let outcome = run_bounded_process(
            ProcessRunConfig {
                project: context.scope.project(),
                root: paths.project_root.clone(),
                executable: PathBuf::from("/bin/sh"),
                fixed_args: vec!["-c".into(), handler.command.clone()],
                stdin_data: Some(invocation.stdin),
                timeout: handler.timeout,
                environment: project_shell_environment(std::env::vars_os()),
                max_input_bytes: 64 * 1024,
                max_output_bytes: 64 * 1024,
                capture_error_output: true,
            },
            context,
            cancellation,
        )
        .await;
        let outcome = hooks::redact_hook_outcome(outcome);
        tracing::info!(
            outcome = tool_outcome_class(&outcome),
            "hook handler finished"
        );
        let settled = outcome.clone();
        let effect_id = invocation.effect_id;
        let fence = context.owner;
        self.store_call(move |store| {
            store.settle_effect(CommandId::new(), effect_id, settled, fence)
        })
        .await
        .map_err(|_| RuntimeError::EffectOutcomeUncertain)?;
        let result = Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(
                invocation.call_id,
                effect_id,
                outcome.clone(),
            ))],
        );
        *sequence = sequence.saturating_add(1);
        self.persist_transcript(
            context.scope.project(),
            context.run,
            attempt,
            *sequence,
            result.clone(),
            context.owner,
        )
        .await?;
        Ok((vec![invocation.call_message, result], outcome))
    }

    fn prepare_hook_invocation(
        paths: &hooks::HookConfigPaths,
        handler: &hooks::HookHandler,
        context: &RunContext,
        mut event_input: serde_json::Value,
    ) -> Result<PreparedHookInvocation, RuntimeError> {
        let object = event_input
            .as_object_mut()
            .ok_or(RuntimeError::CommandPayloadEncoding)?;
        object.insert(
            "session_id".into(),
            serde_json::Value::String(context.run.to_string()),
        );
        object.insert(
            "cwd".into(),
            serde_json::Value::String(paths.project_root.display().to_string()),
        );
        object.insert(
            "hook_event_name".into(),
            serde_json::Value::String(handler.event.as_str().to_owned()),
        );
        object.insert(
            "source".into(),
            serde_json::Value::String(handler.source.label().to_owned()),
        );
        object.insert("order".into(), serde_json::json!(handler.order));
        let stdin = serde_json::to_string(&event_input)
            .map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        let call_id = ToolCallId::new();
        let effect_id = EffectId::new();
        let command_hash = ContentHash::sha256(handler.command.as_bytes());
        let call = ToolCall::new(
            call_id,
            format!("hull_hook.{}", handler.event.as_str()),
            serde_json::json!({
                "event": handler.event.as_str(), "source": handler.source.label(),
                "order": handler.order, "effect_id": effect_id.to_string(),
                "arguments_hash": command_hash.as_str(),
            }),
        )
        .map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        let call_message = Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::ToolCall(call)],
        );
        Ok(PreparedHookInvocation {
            call_id,
            effect_id,
            call_message,
            stdin,
        })
    }

    async fn record_hook_invocation(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        sequence: &mut u64,
        invocation: &PreparedHookInvocation,
    ) -> Result<(), RuntimeError> {
        *sequence = sequence.saturating_add(1);
        self.persist_transcript(
            context.scope.project(),
            context.run,
            attempt,
            *sequence,
            invocation.call_message.clone(),
            context.owner,
        )
        .await?;
        let Some(ContentBlock::ToolCall(call)) = invocation.call_message.content().first() else {
            return Err(RuntimeError::CommandPayloadEncoding);
        };
        let arguments_hash = ContentHash::sha256(
            &serde_json::to_vec(call.arguments())
                .map_err(|_| RuntimeError::CommandPayloadEncoding)?,
        );
        let run = context.run;
        let fence = context.owner;
        let name = call.name().to_owned();
        let effect_id = invocation.effect_id;
        let call_id = invocation.call_id;
        self.store_call(move |store| {
            store.record_effect_intent(
                CommandId::new(),
                run,
                attempt,
                effect_id,
                call_id,
                &name,
                arguments_hash,
                fence,
            )
        })
        .await?;
        self.store_call(move |store| {
            store.validate_owner(fence, Timestamp::from_utc(chrono::Utc::now()))?;
            store.mark_effect_dispatched(CommandId::new(), effect_id, fence)
        })
        .await?;
        Ok(())
    }

    async fn persist_hook_completion(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        sequence: &mut u64,
        status: &str,
    ) -> Result<(), RuntimeError> {
        *sequence = sequence.saturating_add(1);
        let message = Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text {
                text: format!("hull_hook.UserPromptSubmitComplete: {status}"),
            }],
        );
        self.persist_transcript(
            context.scope.project(),
            context.run,
            attempt,
            *sequence,
            message,
            context.owner,
        )
        .await?;
        Ok(())
    }

    #[allow(
        clippy::too_many_lines,
        reason = "The ordered hook event persists invocation, effect, result, diagnostics, and context as one recovery-aware sequence."
    )]
    async fn run_session_start_hooks(
        &self,
        paths: hooks::HookConfigPaths,
        context: &RunContext,
        attempt: AttemptId,
        matcher: &str,
        mut sequence: u64,
        cancellation: CancellationToken,
    ) -> Result<(Vec<Message>, u64), RuntimeError> {
        let config = hooks::load_hook_config(&paths.user_data_dir, &paths.project_root);
        let mut transcript = Vec::new();
        for diagnostic in config.diagnostics {
            sequence = sequence.saturating_add(1);
            let message = Message::new(
                MessageId::new(),
                Role::System,
                vec![ContentBlock::Text {
                    text: format!(
                        "Hook configuration diagnostic from {}: {}",
                        diagnostic.source.label(),
                        diagnostic.message
                    ),
                }],
            );
            self.persist_transcript(
                context.scope.project(),
                context.run,
                attempt,
                sequence,
                message.clone(),
                context.owner,
            )
            .await?;
            transcript.push(message);
        }

        let applicable = config
            .handlers
            .into_iter()
            .filter(|handler| {
                handler.event == hooks::HookEvent::SessionStart
                    && handler
                        .matcher
                        .as_deref()
                        .is_none_or(|configured| configured == matcher)
            })
            .collect::<Vec<_>>();
        let handler_count = applicable.len();
        for handler in applicable {
            let call_id = ToolCallId::new();
            let effect_id = EffectId::new();
            let command_hash = ContentHash::sha256(handler.command.as_bytes());
            let input = serde_json::json!({
                "session_id": context.run.to_string(),
                "cwd": paths.project_root,
                "hook_event_name": hooks::HookEvent::SessionStart.as_str(),
                "source": handler.source.label(),
                "order": handler.order,
                "matcher": matcher,
            });
            let input_text =
                serde_json::to_string(&input).map_err(|_| RuntimeError::CommandPayloadEncoding)?;
            let call = ToolCall::new(
                call_id,
                "hull_hook.SessionStart",
                serde_json::json!({
                    "event": "SessionStart",
                    "source": handler.source.label(),
                    "order": handler.order,
                    "effect_id": effect_id.to_string(),
                    "arguments_hash": command_hash.as_str(),
                }),
            )
            .map_err(|_| RuntimeError::CommandPayloadEncoding)?;
            let call_message = Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::ToolCall(call.clone())],
            );
            sequence = sequence.saturating_add(1);
            self.persist_transcript(
                context.scope.project(),
                context.run,
                attempt,
                sequence,
                call_message.clone(),
                context.owner,
            )
            .await?;
            let arguments_hash = ContentHash::sha256(
                &serde_json::to_vec(call.arguments())
                    .map_err(|_| RuntimeError::CommandPayloadEncoding)?,
            );
            let run = context.run;
            let fence = context.owner;
            let tool_name = call.name().to_owned();
            self.store_call(move |store| {
                store.record_effect_intent(
                    CommandId::new(),
                    run,
                    attempt,
                    effect_id,
                    call_id,
                    &tool_name,
                    arguments_hash,
                    fence,
                )
            })
            .await?;
            let effect_for_dispatch = effect_id;
            self.store_call(move |store| {
                store.validate_owner(fence, Timestamp::from_utc(chrono::Utc::now()))?;
                store.mark_effect_dispatched(CommandId::new(), effect_for_dispatch, fence)
            })
            .await?;

            let outcome = run_bounded_process(
                ProcessRunConfig {
                    project: context.scope.project(),
                    root: paths.project_root.clone(),
                    executable: PathBuf::from("/bin/sh"),
                    fixed_args: vec!["-c".to_owned(), handler.command],
                    stdin_data: Some(input_text),
                    timeout: handler.timeout,
                    environment: project_shell_environment(std::env::vars_os()),
                    max_input_bytes: 64 * 1024,
                    max_output_bytes: 64 * 1024,
                    capture_error_output: true,
                },
                context,
                cancellation.clone(),
            )
            .await;
            let (additional_context, output_diagnostic) =
                match hooks::session_start_context(&outcome) {
                    Ok(context) => (
                        context.map(|text| hooks::redact_sensitive_text(&text)),
                        None,
                    ),
                    Err(message) => (None, Some(message)),
                };
            let outcome = hooks::redact_hook_outcome(outcome);
            let settled = outcome.clone();
            self.store_call(move |store| {
                store.settle_effect(CommandId::new(), effect_id, settled, fence)
            })
            .await
            .map_err(|_| RuntimeError::EffectOutcomeUncertain)?;

            let result_message = Message::new(
                MessageId::new(),
                Role::Tool,
                vec![ContentBlock::ToolResult(ToolResult::new(
                    call_id,
                    effect_id,
                    outcome.clone(),
                ))],
            );
            sequence = sequence.saturating_add(1);
            self.persist_transcript(
                context.scope.project(),
                context.run,
                attempt,
                sequence,
                result_message.clone(),
                context.owner,
            )
            .await?;
            transcript.push(call_message);
            transcript.push(result_message);

            if let Some(message) = output_diagnostic {
                let diagnostic = Message::new(
                    MessageId::new(),
                    Role::System,
                    vec![ContentBlock::Text {
                        text: format!(
                            "SessionStart hook output from {}: {message}",
                            handler.source.label()
                        ),
                    }],
                );
                sequence = sequence.saturating_add(1);
                self.persist_transcript(
                    context.scope.project(),
                    context.run,
                    attempt,
                    sequence,
                    diagnostic.clone(),
                    context.owner,
                )
                .await?;
                transcript.push(diagnostic);
            }

            if let Some(additional_context) = additional_context {
                let message = Message::new(
                    MessageId::new(),
                    Role::System,
                    vec![ContentBlock::Text {
                        text: additional_context,
                    }],
                );
                sequence = sequence.saturating_add(1);
                self.persist_transcript(
                    context.scope.project(),
                    context.run,
                    attempt,
                    sequence,
                    message.clone(),
                    context.owner,
                )
                .await?;
                transcript.push(message);
            }
        }
        sequence = sequence.saturating_add(1);
        let completion = Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text {
                text: format!("hull_hook.SessionStartComplete: {handler_count} handler(s)"),
            }],
        );
        self.persist_transcript(
            context.scope.project(),
            context.run,
            attempt,
            sequence,
            completion,
            context.owner,
        )
        .await?;
        Ok((transcript, sequence))
    }

    async fn load_transcript_history(&self, run: RunId) -> Result<Vec<Message>, RuntimeError> {
        let transcripts = self
            .store_call(move |store| store.transcripts_for_run(run))
            .await?;
        let artifact_root = self.inner.artifact_root.clone();
        tokio::task::spawn_blocking(move || {
            transcripts
                .into_iter()
                .map(|transcript| {
                    let bytes = fs::read(artifact_root.join(transcript.artifact.path.as_str()))
                        .map_err(|_| RuntimeError::TranscriptRead)?;
                    if ContentHash::sha256(&bytes) != transcript.artifact.content_hash {
                        return Err(RuntimeError::TranscriptRead);
                    }
                    serde_json::from_slice(&bytes).map_err(|_| RuntimeError::TranscriptRead)
                })
                .collect()
        })
        .await
        .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }

    async fn store_call<T, F>(&self, operation: F) -> Result<T, RuntimeError>
    where
        T: Send + 'static,
        F: FnOnce(Store) -> Result<T, StoreError> + Send + 'static,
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
        .map_err(RuntimeError::Store)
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

    fn begin_public_operation(&self) -> Result<RuntimeOperationGuard, RuntimeError> {
        let _admission = self
            .inner
            .admission_gate
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        if self.inner.shutting_down.load(Ordering::Acquire) {
            return Err(RuntimeError::ShuttingDown);
        }
        self.inner
            .active_public_operations
            .fetch_add(1, Ordering::AcqRel);
        let guard = RuntimeOperationGuard {
            inner: self.inner.clone(),
        };
        Ok(guard)
    }

    async fn wait_for_store_calls(&self) {
        loop {
            let changed = self.inner.store_calls_changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.inner.in_flight_store_calls.load(Ordering::Acquire) == 0 {
                break;
            }
            changed.await;
        }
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
                let renewed = runtime
                    .store_call(move |store| {
                        let expires_at = Timestamp::from_utc(
                            chrono::Utc::now() + chrono::Duration::seconds(OWNER_LEASE_SECONDS),
                        );
                        store.renew_owner(fence, &holder, expires_at)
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

fn write_artifact(final_path: &Path, bytes: &[u8]) -> Result<(), RuntimeError> {
    let parent = final_path.parent().ok_or(RuntimeError::ArtifactWrite)?;
    fs::create_dir_all(parent).map_err(|_| RuntimeError::ArtifactWrite)?;
    if final_path.exists() {
        let existing = fs::read(final_path).map_err(|_| RuntimeError::ArtifactWrite)?;
        if ContentHash::sha256(&existing) == ContentHash::sha256(bytes) {
            return Ok(());
        }
        return Err(RuntimeError::ArtifactWrite);
    }
    let temporary = parent.join(format!(".{}.tmp", RunId::new()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)
            .map_err(|_| RuntimeError::ArtifactWrite)?;
        file.write_all(bytes)
            .map_err(|_| RuntimeError::ArtifactWrite)?;
        file.sync_all().map_err(|_| RuntimeError::ArtifactWrite)?;
        drop(file);
        fs::rename(&temporary, final_path).map_err(|_| RuntimeError::ArtifactWrite)?;
        File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|_| RuntimeError::ArtifactWrite)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

fn empty_turn() -> ProviderTurn {
    ProviderTurn {
        text: String::new(),
        tokens: None,
        tool_calls: Vec::new(),
    }
}

async fn wait_for_route_deadline(deadline: Option<tokio::time::Instant>) {
    if let Some(deadline) = deadline {
        tokio::time::sleep_until(deadline).await;
    } else {
        std::future::pending::<()>().await;
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "Backend-specific argument validation is kept in one exhaustive guard before tool dispatch."
)]
fn validate_tool_backend(
    backend: &ToolBackend,
    context: &RunContext,
    call: &ToolCall,
) -> Result<(), RuntimeError> {
    let scan_project = match backend {
        ToolBackend::ProjectGrep { project, .. }
        | ToolBackend::ProjectGlob { project, .. }
        | ToolBackend::ProjectListDir { project, .. } => Some(*project),
        _ => None,
    };
    if let Some(project) = scan_project {
        let arguments = call.arguments();
        let path_is_valid = arguments.get("path").is_none_or(|path| {
            path.as_str()
                .is_some_and(|path| ProjectRelativePath::new(path.to_owned()).is_ok())
        });
        let safe_pattern = |field: &str| {
            arguments
                .get(field)
                .and_then(serde_json::Value::as_str)
                .is_some_and(|pattern| {
                    !pattern.is_empty()
                        && !Path::new(pattern).is_absolute()
                        && !pattern.split('/').any(|component| component == "..")
                        && pattern.len() <= 1024
                })
        };
        let integer_in = |field: &str, minimum: u64, maximum: u64| {
            arguments.get(field).is_none_or(|value| {
                value
                    .as_u64()
                    .is_some_and(|number| (minimum..=maximum).contains(&number))
            })
        };
        let valid = match backend {
            ToolBackend::ProjectGrep { .. } => {
                safe_pattern("pattern")
                    && arguments.get("glob").is_none_or(|_| safe_pattern("glob"))
                    && integer_in("context", 0, 10)
                    && integer_in("head_limit", 1, 250)
            }
            ToolBackend::ProjectGlob { .. } => {
                safe_pattern("pattern") && integer_in("head_limit", 1, 250)
            }
            ToolBackend::ProjectListDir { .. } => {
                integer_in("depth", 1, 5) && integer_in("max_entries", 1, 500)
            }
            _ => false,
        };
        return if context.scope.project() == project && path_is_valid && valid {
            Ok(())
        } else {
            Err(RuntimeError::InvalidToolArguments)
        };
    }
    if let ToolBackend::BoundedProcess {
        project,
        max_input_bytes,
        ..
    } = backend
    {
        let input = call.arguments()["input"].as_str();
        return if context.scope.project() == *project
            && input.is_some_and(|value| value.len() <= *max_input_bytes)
        {
            Ok(())
        } else {
            Err(RuntimeError::InvalidToolArguments)
        };
    }
    if matches!(backend, ToolBackend::ProjectShell) {
        return validate_project_shell_arguments(call.arguments());
    }
    if let ToolBackend::ProjectApplyPatch { project, root } = backend {
        return if context.scope.project() == *project
            && root.is_dir()
            && call
                .arguments()
                .get("patch")
                .and_then(serde_json::Value::as_str)
                .is_some()
        {
            Ok(())
        } else {
            Err(RuntimeError::InvalidToolArguments)
        };
    }
    let (project, is_write) = match backend {
        ToolBackend::Host(_) | ToolBackend::Skill { .. } => return Ok(()),
        ToolBackend::ProjectShell => return Err(RuntimeError::InvalidToolArguments),
        ToolBackend::Mcp { project, .. } => {
            return if context.scope.project() == *project {
                Ok(())
            } else {
                Err(RuntimeError::InvalidToolArguments)
            };
        }
        ToolBackend::ProjectFileRead { project, .. } => (*project, false),
        ToolBackend::ProjectFileWrite { project, .. }
        | ToolBackend::ProjectEdit { project, .. } => (*project, true),
        ToolBackend::ProjectGrep { .. }
        | ToolBackend::ProjectGlob { .. }
        | ToolBackend::ProjectListDir { .. } => unreachable!("handled above"),
        ToolBackend::ProjectApplyPatch { .. } | ToolBackend::BoundedProcess { .. } => {
            unreachable!("handled above")
        }
    };
    if context.scope.project() != project
        || ProjectRelativePath::new(
            call.arguments()["path"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        )
        .is_err()
    {
        return Err(RuntimeError::InvalidToolArguments);
    }
    if is_write && !matches!(backend, ToolBackend::ProjectEdit { .. }) {
        if call.arguments()["content"]
            .as_str()
            .is_none_or(|content| content.len() > MAX_PROJECT_FILE_BYTES)
        {
            return Err(RuntimeError::InvalidToolArguments);
        }
        let expected_hash = &call.arguments()["expected_hash"];
        if !expected_hash.is_null()
            && expected_hash
                .as_str()
                .and_then(|value| ContentHash::new(value.to_owned()).ok())
                .is_none()
        {
            return Err(RuntimeError::InvalidToolArguments);
        }
    }
    if matches!(backend, ToolBackend::ProjectEdit { .. })
        && (call.arguments()["old_string"]
            .as_str()
            .is_none_or(|value| value.is_empty() || value.len() > MAX_PROJECT_FILE_BYTES)
            || call.arguments()["new_string"]
                .as_str()
                .is_none_or(|value| value.len() > MAX_PROJECT_FILE_BYTES)
            || call
                .arguments()
                .get("replace_all")
                .is_some_and(|value| !value.is_boolean()))
    {
        return Err(RuntimeError::InvalidToolArguments);
    }
    Ok(())
}

fn validate_project_shell_arguments(arguments: &serde_json::Value) -> Result<(), RuntimeError> {
    let action = arguments
        .get("action")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("run");
    let timeout_is_valid = !arguments
        .as_object()
        .is_some_and(|object| object.contains_key("timeout_seconds"))
        || project_shell_timeout_seconds(arguments).is_some();
    let action_valid = match action {
        "run" | "start" => {
            arguments
                .get("command")
                .and_then(serde_json::Value::as_str)
                .is_some()
                && timeout_is_valid
                && arguments.get("task_id").is_none()
        }
        "read" => {
            arguments
                .get("task_id")
                .and_then(serde_json::Value::as_str)
                .is_some()
                && arguments.get("timeout_seconds").is_none()
                && arguments
                    .get("after_offset")
                    .is_none_or(|value| value.as_u64().is_some())
                && arguments.get("max_bytes").is_none_or(|value| {
                    value
                        .as_u64()
                        .is_some_and(|bytes| (1..=shell::MAX_READ_BYTES as u64).contains(&bytes))
                })
        }
        "cancel" => {
            arguments
                .get("task_id")
                .and_then(serde_json::Value::as_str)
                .is_some()
                && arguments.get("timeout_seconds").is_none()
                && arguments.get("after_offset").is_none()
                && arguments.get("max_bytes").is_none()
        }
        _ => false,
    };
    if action_valid {
        Ok(())
    } else {
        Err(RuntimeError::InvalidToolArguments)
    }
}

fn project_shell_environment(
    inherited: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    let mut inherited: HashMap<OsString, OsString> = inherited.into_iter().collect();
    let mut path_entries = Vec::new();
    if let Some(path) = inherited.remove(OsString::from("PATH").as_os_str()) {
        path_entries
            .extend(std::env::split_paths(&path).filter(|entry| !entry.as_os_str().is_empty()));
    }
    for standard in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
        let path = PathBuf::from(standard);
        if !path_entries.contains(&path) {
            path_entries.push(path);
        }
    }

    let mut environment = vec![(
        OsString::from("PATH"),
        std::env::join_paths(path_entries)
            .unwrap_or_else(|_| OsString::from("/usr/bin:/bin:/usr/sbin:/sbin")),
    )];
    for name in ["HOME", "USER", "SHELL", "LANG", "TERM", "TMPDIR"] {
        if let Some(value) = inherited.remove(OsString::from(name).as_os_str()) {
            environment.push((OsString::from(name), value));
        }
    }
    environment
}

fn hook_audit_call_ids(messages: &[Message]) -> HashSet<ToolCallId> {
    messages
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| match block {
            ContentBlock::ToolCall(call)
                if matches!(
                    call.name(),
                    "hull_hook.SessionStart"
                        | "hull_hook.UserPromptSubmit"
                        | "hull_hook.PreToolUse"
                ) =>
            {
                Some(call.id())
            }
            _ => None,
        })
        .collect()
}

fn is_hook_audit_message(message: &Message, hook_call_ids: &HashSet<ToolCallId>) -> bool {
    match message.role() {
        Role::Assistant => message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolCall(call)
                if matches!(call.name(), "hull_hook.SessionStart" | "hull_hook.UserPromptSubmit" | "hull_hook.PreToolUse"))
        }),
        Role::Tool => message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolResult(result)
                if hook_call_ids.contains(&result.call_id()))
        }),
        Role::System => message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text }
                if text.starts_with("hull_hook.SessionStartComplete:")
                    || text.starts_with("hull_hook.UserPromptSubmitComplete:"))
        }),
        Role::User => false,
    }
}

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

fn project_shell_timeout_seconds(arguments: &serde_json::Value) -> Option<u64> {
    match arguments.get("timeout_seconds") {
        None => Some(DEFAULT_PROJECT_SHELL_TIMEOUT_SECONDS),
        Some(value) => value
            .as_u64()
            .filter(|timeout| (1..=MAX_PROJECT_SHELL_TIMEOUT_SECONDS).contains(timeout)),
    }
}

fn shell_task_outcome(
    result: Result<shell::ShellTaskView, shell::ShellTaskAccessError>,
) -> ToolOutcome {
    match result {
        Ok(view) => ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: serde_json::json!({
                    "task_id": view.id,
                    "status": view.status,
                    "exit_code": view.exit_code,
                    "detail": view.detail,
                    "cleanup_complete": view.cleanup_complete,
                    "output": view.output,
                    "next_offset": view.next_offset,
                    "gap": view.gap,
                })
                .to_string(),
            }],
        },
        Err(shell::ShellTaskAccessError::Missing) => ToolOutcome::Unknown {
            reason: "background task handle is unavailable; execution state is uncertain and it was not restarted".into(),
        },
        Err(shell::ShellTaskAccessError::Denied) => ToolOutcome::Denied {
            reason: "background task belongs to a different project or seat generation".into(),
        },
        Err(shell::ShellTaskAccessError::Unavailable) => ToolOutcome::Unknown {
            reason: "background task state could not be read".into(),
        },
    }
}

fn provider_error_class(error: &ProviderError) -> &'static str {
    match error {
        ProviderError::Authentication => "authentication",
        ProviderError::CredentialStateUnavailable => "credential_state_unavailable",
        ProviderError::RateLimited { .. } => "rate_limited",
        ProviderError::Transient => "transient",
        ProviderError::InvalidRequest => "invalid_request",
        ProviderError::UnsupportedCapability => "unsupported_capability",
        ProviderError::Cancelled => "cancelled",
        ProviderError::MaxTokens => "max_tokens",
        ProviderError::Protocol | ProviderError::ProtocolDiagnostic { .. } => "protocol",
        ProviderError::HttpResponse { .. } => "http_response",
        _ => "other",
    }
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

#[allow(
    clippy::too_many_lines,
    reason = "Spawn, cancellation, timeout and descendant cleanup form one process-safety state machine."
)]
async fn run_bounded_process(
    config: ProcessRunConfig,
    context: &RunContext,
    cancellation: CancellationToken,
) -> ToolOutcome {
    run_bounded_process_with_output(config, context, cancellation, None).await
}

#[allow(
    clippy::too_many_lines,
    reason = "The streaming variant shares the process-safety state machine and adds bounded output drainage."
)]
async fn run_bounded_process_with_output(
    config: ProcessRunConfig,
    context: &RunContext,
    cancellation: CancellationToken,
    task_output: Option<shell::ShellTaskOutput>,
) -> ToolOutcome {
    let ProcessRunConfig {
        project,
        root,
        executable,
        fixed_args,
        stdin_data,
        timeout,
        environment,
        max_input_bytes,
        max_output_bytes,
        capture_error_output,
    } = config;
    if stdin_data
        .as_ref()
        .is_some_and(|input| input.len() > max_input_bytes)
    {
        return ToolOutcome::Error {
            code: "process_input_limit".into(),
            message: "process input exceeds the configured limit".into(),
        };
    }
    if cancellation.is_cancelled() {
        return ToolOutcome::Unknown {
            reason: "process was admitted but did not start".into(),
        };
    }
    #[cfg(not(unix))]
    {
        let _ = (
            project,
            root,
            executable,
            fixed_args,
            timeout,
            max_output_bytes,
            stdin_data,
            environment,
        );
        ToolOutcome::Error {
            code: "process_platform_unsupported".into(),
            message: "bounded process execution is unavailable on this platform".into(),
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;

        if cancellation.is_cancelled() || project != context.scope.project() {
            return ToolOutcome::Denied {
                reason: "process execution is not authorized for this project".into(),
            };
        }
        let input = stdin_data.unwrap_or_default();
        let deadline = tokio::time::Instant::now() + timeout;
        let mut command = TokioCommand::new(executable);
        command
            .args(fixed_args)
            .current_dir(root)
            .env_clear()
            .envs(environment)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        command.as_std_mut().process_group(0);
        let Ok(mut child) = command.spawn() else {
            return ToolOutcome::Error {
                code: "process_start_failed".into(),
                message: "authorized process could not be started".into(),
            };
        };
        let Some(process_group) = child.id() else {
            return ToolOutcome::Unknown {
                reason: "process started without a recoverable process identity".into(),
            };
        };
        let Some(mut stdin) = child.stdin.take() else {
            let _ = signal_process_group(process_group, libc::SIGKILL);
            let _ = child.wait().await;
            return ToolOutcome::Unknown {
                reason: "process stdin could not be established".into(),
            };
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let Some(stdout) = stdout else {
            let _ = signal_process_group(process_group, libc::SIGKILL);
            let _ = child.wait().await;
            return ToolOutcome::Unknown {
                reason: "process stdout could not be established".into(),
            };
        };
        let Some(stderr) = stderr else {
            let _ = signal_process_group(process_group, libc::SIGKILL);
            let _ = child.wait().await;
            return ToolOutcome::Unknown {
                reason: "process stderr could not be established".into(),
            };
        };
        let mut stdin_task = tokio::spawn(async move {
            stdin.write_all(input.as_bytes()).await?;
            stdin.shutdown().await
        });
        let stdout_limit = max_output_bytes.div_ceil(2);
        let stderr_limit = max_output_bytes / 2;
        let mut stdout_task = tokio::spawn(read_limited(
            stdout,
            stdout_limit,
            task_output.clone().map(|output| (output, "stdout")),
        ));
        let mut stderr_task = tokio::spawn(read_limited(
            stderr,
            stderr_limit,
            task_output.clone().map(|output| (output, "stderr")),
        ));
        let result = tokio::select! {
            status = child.wait() => ProcessWait::Exited(status),
            () = cancellation.cancelled() => ProcessWait::Cancelled,
            () = tokio::time::sleep_until(deadline) => ProcessWait::TimedOut,
        };
        let status = match result {
            ProcessWait::Exited(status) => status.ok(),
            ProcessWait::Cancelled => {
                let cleanup_complete = terminate_process_group(&mut child, process_group).await;
                if let Some(output) = task_output.as_ref() {
                    output.set_cleanup_complete(cleanup_complete);
                }
                stdin_task.abort();
                stdout_task.abort();
                stderr_task.abort();
                return ToolOutcome::Unknown {
                    reason: "process was cancelled and its effect is not replayable".into(),
                };
            }
            ProcessWait::TimedOut => {
                let cleanup_complete = terminate_process_group(&mut child, process_group).await;
                if let Some(output) = task_output.as_ref() {
                    output.set_cleanup_complete(cleanup_complete);
                }
                stdin_task.abort();
                stdout_task.abort();
                stderr_task.abort();
                return ToolOutcome::Unknown {
                    reason: "process timed out and its effect is not replayable".into(),
                };
            }
        };
        if let Some(output) = task_output.as_ref() {
            output.set_exit_code(status.as_ref().and_then(std::process::ExitStatus::code));
        }
        if process_group_exists(process_group) {
            let _ = signal_process_group(process_group, libc::SIGTERM);
            loop {
                if !process_group_exists(process_group) {
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    let cleanup_complete = terminate_process_group(&mut child, process_group).await;
                    if let Some(output) = task_output.as_ref() {
                        output.set_cleanup_complete(cleanup_complete);
                    }
                    stdin_task.abort();
                    stdout_task.abort();
                    stderr_task.abort();
                    return ToolOutcome::Unknown {
                        reason: "process descendants did not quiesce before the deadline; reconciliation is required".into(),
                    };
                }
                tokio::select! {
                    () = tokio::time::sleep_until(deadline) => {}
                    () = tokio::time::sleep(std::time::Duration::from_millis(20)) => {}
                }
            }
        }
        if let Some(output) = task_output.as_ref() {
            output.set_cleanup_complete(!process_group_exists(process_group));
        }
        let drained = tokio::time::timeout_at(deadline, async {
            tokio::join!(&mut stdin_task, &mut stdout_task, &mut stderr_task)
        })
        .await;
        let Ok((_, Ok(Ok((stdout, stdout_overflow))), Ok(Ok((stderr, stderr_overflow))))) = drained
        else {
            let cleanup_complete = terminate_process_group(&mut child, process_group).await;
            if let Some(output) = task_output.as_ref() {
                output.set_cleanup_complete(cleanup_complete);
            }
            stdin_task.abort();
            stdout_task.abort();
            stderr_task.abort();
            return ToolOutcome::Unknown {
                reason: "process pipe drain exceeded the deadline; reconciliation is required"
                    .into(),
            };
        };
        if stdout_overflow || stderr_overflow {
            return ToolOutcome::Error {
                code: "process_output_limit".into(),
                message: "process output exceeded the configured limit".into(),
            };
        }
        match status {
            Some(status) if status.success() => ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: format!(
                        "stdout:\n{}\nstderr:\n{}",
                        String::from_utf8_lossy(&stdout),
                        String::from_utf8_lossy(&stderr)
                    ),
                }],
            },
            Some(status) => {
                let exit_code = status.code();
                let message = if capture_error_output {
                    format!(
                        "exit_status: {exit_code:?}\nstdout:\n{}\nstderr:\n{}",
                        String::from_utf8_lossy(&stdout),
                        String::from_utf8_lossy(&stderr)
                    )
                } else {
                    "authorized process exited unsuccessfully".to_owned()
                };
                ToolOutcome::Error {
                    code: if exit_code == Some(2) {
                        "process_exit_2"
                    } else {
                        "process_failed"
                    }
                    .into(),
                    message,
                }
            }
            None => ToolOutcome::Unknown {
                reason: "process exit status is unavailable; reconciliation is required".into(),
            },
        }
    }
}

async fn read_limited<R>(
    mut reader: R,
    limit: usize,
    task_output: Option<(shell::ShellTaskOutput, &'static str)>,
) -> std::io::Result<(Vec<u8>, bool)>
where
    R: AsyncRead + Unpin,
{
    let mut output = Vec::new();
    let mut overflow = false;
    let streaming_output = task_output.is_some();
    let mut buffer = [0_u8; 8 * 1024];
    loop {
        let count = reader.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        if let Some((sink, stream)) = task_output.as_ref() {
            sink.append(stream, &buffer[..count]);
        }
        if !streaming_output {
            let remaining = limit.saturating_sub(output.len());
            let keep = remaining.min(count);
            output.extend_from_slice(&buffer[..keep]);
            overflow |= keep != count;
        }
    }
    Ok((output, overflow))
}

#[cfg(unix)]
async fn terminate_process_group(child: &mut tokio::process::Child, process_group: u32) -> bool {
    let _ = signal_process_group(process_group, libc::SIGKILL);
    let _ = child.start_kill();
    let child_reaped = tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
        .await
        .is_ok();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while process_group_exists(process_group) && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    child_reaped && !process_group_exists(process_group)
}

#[cfg(unix)]
fn signal_process_group(process_group: u32, signal: i32) -> bool {
    // SAFETY: negative pid addresses only the process group created for this child.
    unsafe { libc::kill(-process_group.cast_signed(), signal) == 0 }
}

#[cfg(unix)]
fn process_group_exists(process_group: u32) -> bool {
    // SAFETY: signal zero probes existence without delivering a signal.
    if unsafe { libc::kill(-process_group.cast_signed(), 0) } == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

impl Runtime {
    async fn project_file_read(
        &self,
        project: ProjectId,
        root: PathBuf,
        context: &RunContext,
        tool_round: u64,
        call: &ToolCall,
        cancellation: CancellationToken,
    ) -> Result<ToolOutcome, RuntimeError> {
        if context.scope.project() != project || cancellation.is_cancelled() {
            return Ok(ToolOutcome::Denied {
                reason: "project file read is outside the authorized project".into(),
            });
        }
        let relative = ProjectRelativePath::new(
            call.arguments()["path"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        )
        .map_err(|_| RuntimeError::InvalidToolArguments)?;
        let read_path = relative.clone();
        let text = tokio::task::spawn_blocking(move || read_project_text(&root, &read_path))
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)??;
        project_edit::record_read(
            self,
            project,
            context.owner.seat,
            context.run,
            tool_round,
            &relative,
            ContentHash::sha256(text.as_bytes()),
        );
        Ok(ToolOutcome::Success {
            content: vec![ContentBlock::Text { text }],
        })
    }
}

fn read_project_text(root: &Path, relative: &ProjectRelativePath) -> Result<String, RuntimeError> {
    let root = fs::canonicalize(root).map_err(|_| RuntimeError::ArtifactWrite)?;
    let mut candidate = root.clone();
    for component in relative.as_str().split('/') {
        candidate.push(component);
        let metadata = fs::symlink_metadata(&candidate).map_err(|_| RuntimeError::ArtifactWrite)?;
        if metadata.file_type().is_symlink() {
            return Err(RuntimeError::ArtifactWrite);
        }
    }
    let resolved = fs::canonicalize(&candidate).map_err(|_| RuntimeError::ArtifactWrite)?;
    if !resolved.starts_with(&root) {
        return Err(RuntimeError::ArtifactWrite);
    }
    let metadata = fs::metadata(&resolved).map_err(|_| RuntimeError::ArtifactWrite)?;
    if !metadata.is_file() || metadata.len() > MAX_PROJECT_FILE_BYTES as u64 {
        return Err(RuntimeError::ArtifactWrite);
    }
    let Ok(capacity) = usize::try_from(metadata.len()) else {
        return Err(RuntimeError::ArtifactWrite);
    };
    let mut bytes = Vec::with_capacity(capacity);
    File::open(resolved)
        .and_then(|file| {
            file.take((MAX_PROJECT_FILE_BYTES + 1) as u64)
                .read_to_end(&mut bytes)
        })
        .map_err(|_| RuntimeError::ArtifactWrite)?;
    if bytes.len() > MAX_PROJECT_FILE_BYTES {
        return Err(RuntimeError::ArtifactWrite);
    }
    String::from_utf8(bytes).map_err(|_| RuntimeError::ArtifactWrite)
}

fn merge_usage(current: Option<TokenUsage>, next: Option<TokenUsage>) -> Option<TokenUsage> {
    match (current, next) {
        (Some(current), Some(next)) => {
            let cache_write_details = match (current.cache_write_details, next.cache_write_details)
            {
                (
                    Some(CacheWriteDetails::Anthropic {
                        cache_write_5m: current_short_bucket,
                        cache_write_1h: current_long_bucket,
                    }),
                    Some(CacheWriteDetails::Anthropic {
                        cache_write_5m: next_short_bucket,
                        cache_write_1h: next_long_bucket,
                    }),
                ) => Some(CacheWriteDetails::Anthropic {
                    cache_write_5m: merge_optional_count(current_short_bucket, next_short_bucket),
                    cache_write_1h: merge_optional_count(current_long_bucket, next_long_bucket),
                }),
                (
                    Some(CacheWriteDetails::OpenAi {
                        cache_write_30m: current_short_bucket,
                        cache_write_12h: current_long_bucket,
                    }),
                    Some(CacheWriteDetails::OpenAi {
                        cache_write_30m: next_short_bucket,
                        cache_write_12h: next_long_bucket,
                    }),
                ) => Some(CacheWriteDetails::OpenAi {
                    cache_write_30m: merge_optional_count(current_short_bucket, next_short_bucket),
                    cache_write_12h: merge_optional_count(current_long_bucket, next_long_bucket),
                }),
                (Some(details), None) if next.cache_write == 0 => Some(details),
                (None, Some(details)) if current.cache_write == 0 => Some(details),
                _ => None,
            };
            Some(TokenUsage {
                input: current.input.saturating_add(next.input),
                output: current.output.saturating_add(next.output),
                cache_read: current.cache_read.saturating_add(next.cache_read),
                cache_write: current.cache_write.saturating_add(next.cache_write),
                cache_write_details,
            })
        }
        (Some(current), None) => Some(current),
        (None, Some(next)) => Some(next),
        (None, None) => None,
    }
}

fn usage_counts_overflow(current: Option<&TokenUsage>, next: Option<&TokenUsage>) -> bool {
    match (current, next) {
        (Some(current), Some(next)) => {
            current.input.checked_add(next.input).is_none()
                || current.output.checked_add(next.output).is_none()
                || current.cache_read.checked_add(next.cache_read).is_none()
                || current.cache_write.checked_add(next.cache_write).is_none()
        }
        _ => false,
    }
}

fn merge_optional_count(current: Option<u64>, next: Option<u64>) -> Option<u64> {
    current?.checked_add(next?)
}

fn latest_activity(persisted: Option<Timestamp>, observed: Option<Timestamp>) -> Option<Timestamp> {
    match (persisted, observed) {
        (Some(persisted), Some(observed)) => {
            if persisted.as_utc() >= observed.as_utc() {
                Some(persisted)
            } else {
                Some(observed)
            }
        }
        (Some(timestamp), None) | (None, Some(timestamp)) => Some(timestamp),
        (None, None) => None,
    }
}

fn seat_idle_blockers(snapshot: &StartupSnapshot, seat: SeatId, now: Timestamp) -> IdleBlockers {
    let mut run_owners = HashMap::with_capacity(snapshot.runs.len());
    for record in &snapshot.runs {
        run_owners.insert(record.context.run, record.context.owner.seat);
    }

    let running_runs = snapshot
        .runs
        .iter()
        .filter(|record| record.context.owner.seat == seat && record.state == RunState::Running)
        .count();
    let running_attempts = snapshot
        .attempts
        .iter()
        .filter(|record| record.owner.seat == seat && record.state == AttemptState::Running)
        .count();
    let unsettled_effects = snapshot
        .unsettled_effects
        .iter()
        .filter(|effect| {
            run_owners
                .get(&effect.run)
                .is_none_or(|owner| *owner == seat)
        })
        .count();
    let pending_obligations = snapshot
        .obligations
        .iter()
        .filter(|item| item.owner == seat)
        .count();
    let human_control_lease = snapshot.human_control_leases.iter().any(|lease| {
        lease.seat == seat
            && !lease.revoked
            && lease
                .expires_at
                .is_some_and(|expires_at| expires_at.as_utc() > now.as_utc())
    });
    let eligible_wakes = snapshot
        .wakes
        .iter()
        .filter(|wake| {
            wake.target == seat
                && wake.state == WakeState::Pending
                && wake
                    .next_attempt_at
                    .is_none_or(|retry_at| retry_at.as_utc() <= now.as_utc())
        })
        .count();

    IdleBlockers {
        snapshot_complete: true,
        active_runs: running_runs.saturating_add(running_attempts),
        unsettled_effects,
        pending_obligations,
        human_control_lease,
        eligible_wakes,
    }
}

#[cfg(test)]
mod tests;
