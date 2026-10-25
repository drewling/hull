//! Headless Runtime facade for durable provider generation and brokered tools.
//!
//! The Store is synchronous. Every call is run on Tokio's blocking pool behind a bounded
//! semaphore so `SQLite` never blocks an async executor thread. Provider output is provisional
//! until its artifact and transcript reference are committed.

use futures_util::StreamExt;
pub mod auth;
mod auto_seat;
pub mod cli;
pub mod host_config;
pub mod lifecycle;
mod presence;
mod routine_scheduler;
mod routine_scheduler_task;
mod routines;
mod seat_view;
pub mod terminal;
mod user_model;
mod workflows;
pub use auto_seat::eligible_seat_ids;
pub use host_config::{
    ConfiguredRouteSummary, HostProviderConfigError, HostProviderRouteSettings, HostProviderRoutes,
    OAuthRouteProfile, OpenHostRuntime, OpenHostRuntimeError, ProviderRequestDefaults,
    configured_oauth_profiles, host_provider_routes_path, initialize_host_provider_routes,
    load_host_provider_routes, open_host_runtime,
};
pub use hull_core::{
    AwayIntervalId, AwayPolicy, AwayPolicyRevision, BriefingCursor, BriefingPage, CommandId,
    LearningControls, ModelScope, ModelStateRevision, PresenceMode, SetPresenceInput, UserModelId,
    WorkExecutionInputPin, WorkExecutionInputV1,
};
pub use hull_providers::RouteId;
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
    AdmitScheduledOccurrenceInput, AdmitScheduledOccurrenceOutcome, AdvanceDecisionRouteInput,
    AnswerDecisionInput, CancelDecisionInput, CorrectUserModelEvidenceInput, CreateDecisionInput,
    CreateMissionInput, CreateRoutineInput, CreateSliceInput, CreateWorkInput,
    DecisionHistoryCursor, DecisionHistoryPage, DecisionInboxAfter, DecisionInboxCursor,
    DecisionInboxFilter, DecisionInboxPage, DecisionModelProposalReceipt, DecisionNotification,
    DecisionNotificationEligibility, DecisionNotificationKind, DecisionOutboxCursor,
    DecisionOutboxPage, DeleteRoutineInput, EditRoutineInput, EnsureNativeSeatReceipt,
    EvidenceEpisodePage, EvidencePageCursor, HeldDeliveryCursor, HeldDeliveryInput,
    HeldDeliveryPage, ModelSourcePage, ModelSourcePageCursor, ProjectListItem, ProjectListPage,
    ProposalTerminalTransition, RemoveModelSourceInput, RetireHeldDeliveryInput, RoutineLastRun,
    RoutineLastRunState, RoutineListItem, RoutineListPage, RoutineSchedulerPage,
    RunRoutineNowInput, RunRoutineNowOutcome, SetRoutinePausedInput, UserModelSnapshot, WakeIntent,
    WorkSnapshot,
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
    ToolCallId, ToolOutcome, UsageRecord, UsageRoute, UsageStatus, WakeId,
};
use hull_mcp::{EffectBroker, InvocationError, McpError, McpSession};
use hull_providers::{
    Capability, DisclosureCategory, PRICE_CATALOG_REVISION, Provider, ProviderEffort,
    ProviderError, ProviderEvent, ProviderId, ProviderRateLimitWindow, ProviderRequest,
    ProviderStream, Route, calculate_usage_cost,
};
use hull_store::{
    CommitReceipt, EventPage, GeneratePayloadHashV1, HumanControlLease, LifecyclePreconditions,
    OwnerLease, ProjectRoster, SeatLifecycleState, SnapshotWithCursor, StartupSnapshot, Store,
    StoreError, WakeClaim, WakeFailure, WakeState, WakeStopReason,
};
use lifecycle::{IdleBlockers, IdleDecision, IdlePolicy, WakeBackoffPolicy, WakeRetryDecision};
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
const MAX_TOOL_ROUNDS: usize = 16;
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

    #[tokio::test]
    #[allow(
        clippy::too_many_lines,
        reason = "This reproduces the ordered provider, SQLite, and shutdown scheduling boundary end to end."
    )]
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
                    [DisclosureCategory::Project].into_iter().collect(),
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
const SUPPORTED_TOOL_SCHEMA_KEYS: &[&str] = &[
    "type",
    "properties",
    "required",
    "additionalProperties",
    "enum",
    "items",
    "minLength",
    "maxLength",
];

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
    #[error("route does not approve project data disclosure")]
    DisclosureNotApproved,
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
    #[error("provider exceeded the Runtime tool-round limit")]
    ToolRoundLimit,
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
    store: Mutex<Option<Store>>,
    artifact_root: PathBuf,
    routes: HashMap<RouteId, Route>,
    providers: HashMap<ProviderId, ProviderRegistration>,
    provider_rate_limits: Mutex<HashMap<RouteId, Vec<ProviderRateLimitWindow>>>,
    tools: HashMap<(Option<ProjectId>, String), ToolRegistration>,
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
    terminal_input_gate: AsyncMutex<()>,
    terminal_input_queue: Semaphore,
}

#[derive(Clone)]
struct UserModelRewriteDispatchPin {
    model: UserModelId,
    scope: hull_core::ModelScope,
    state_revision: hull_core::ModelStateRevision,
    evidence_cursor: hull_core::EvidenceCursor,
    source_set_revision: u64,
    route: RouteId,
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
        Self::build_with_sessions(store, artifact_root, routes, providers, tools, Vec::new())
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
        mut tools: Vec<ToolRegistration>,
        servers: Vec<McpServerRegistration>,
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
    ) -> Result<Self, RuntimeError> {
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
            if name.trim().is_empty()
                || schema.version == 0
                || schema.schema_hash != ContentHash::sha256(&schema_bytes)
                || !schema.schema.is_object()
                || !supported_tool_schema(&schema.schema)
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
                store: Mutex::new(Some(store)),
                artifact_root: artifact_root.into(),
                routes: route_map,
                providers: provider_map,
                provider_rate_limits: Mutex::new(HashMap::new()),
                tools: tool_map,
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
        let has_tools = self
            .inner
            .tools
            .keys()
            .any(|(tool_project, _)| tool_project.is_none() || *tool_project == Some(project));
        let adapter_capabilities = provider.adapter.capabilities(route);
        let tools_required = route.required_capabilities.contains(Capability::ToolCalls);
        let route_supports_tools = route.available_capabilities.contains(Capability::ToolCalls);
        let adapter_supports_tools = adapter_capabilities.contains(Capability::ToolCalls);
        route
            .allowed_disclosures
            .contains(DisclosureCategory::Project)
            && route
                .available_capabilities
                .supports(&route.required_capabilities)
            && route.available_capabilities.contains(Capability::Streaming)
            && (!tools_required || has_tools)
            && (!has_tools || route_supports_tools)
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
        match self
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
            .await?
        {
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
        self.generate_inner(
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
        .await
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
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
        let route_plan_hash = route_plan.as_ref().map(|routes| {
            routes
                .iter()
                .map(|(attempt, route)| (attempt.to_string(), route.as_str().to_owned()))
                .collect::<Vec<_>>()
        });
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
                    .expect("route plan hash is present"),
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
        if !route
            .allowed_disclosures
            .contains(DisclosureCategory::Project)
        {
            return Err(RuntimeError::DisclosureNotApproved);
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
                    || !candidate_route
                        .allowed_disclosures
                        .contains(DisclosureCategory::Project)
                {
                    return Err(
                        if candidate_route
                            .allowed_disclosures
                            .contains(DisclosureCategory::Project)
                        {
                            RuntimeError::UnsupportedCapability
                        } else {
                            RuntimeError::DisclosureNotApproved
                        },
                    );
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
        let (admission, lease, transcript_history, prior_transcript_sequence) = if retry_interrupted
        {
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
                .filter(|_| tool_dispatch == ToolDispatchMode::Enabled)
                .filter(|((tool_project, _), _)| {
                    tool_project.is_none() || *tool_project == Some(project)
                })
                .map(|(_, registration)| registration)
                .map(|registration| registration.schema().clone())
                .collect::<Vec<_>>();
            let mut tool_schemas = tool_schemas;
            tool_schemas.sort_by(|left, right| left.name.cmp(&right.name));
            let mut conversation = messages.clone();
            conversation.extend(
                transcript_history
                    .iter()
                    .filter(|message| message.id() != default_system_message.id())
                    .cloned(),
            );
            let mut transcript_sequence = prior_transcript_sequence;
            let mut tool_round = 0;
            let mut final_text = String::new();
            let mut tokens = None;
            let mut usage_aggregation_overflowed = false;
            let mut every_provider_turn_reported_usage = true;
            let mut provider_error = None;
            let mut committed_turn = false;
            let generation_result: Result<(), RuntimeError> = async {
                conversation.insert(0, default_system_message.clone());
                loop {
                    if let Some(pin) = &rewrite_pin {
                        self.validate_user_model_rewrite_pin(pin).await?;
                    }
                    let turn = self
                        .run_provider(
                            run,
                            attempt,
                            route.clone(),
                            provider.adapter.clone(),
                            conversation.clone(),
                            tool_schemas.clone(),
                            max_output_tokens,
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
                    if turn.tool_calls.is_empty() {
                        final_text = turn.text;
                        break;
                    }
                    if tool_dispatch == ToolDispatchMode::Disabled {
                        final_text = turn.text;
                        provider_error = Some(RuntimeError::TextOnlyToolCall);
                        break;
                    }
                    if tool_round >= MAX_TOOL_ROUNDS {
                        final_text = turn.text;
                        provider_error = Some(RuntimeError::ToolRoundLimit);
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
                    tool_round += 1;
                    for call in turn.tool_calls {
                        let tool_result = match self
                            .dispatch_tool(&context, attempt, call.clone(), cancellation.clone())
                            .await
                        {
                            Ok(result) => result,
                            Err(error) => {
                                provider_error = Some(error);
                                break;
                            }
                        };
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
                    }
                    if provider_error.is_some() {
                        break;
                    }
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
            let was_cancelled = cancelled || provider_cancelled;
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

            if was_cancelled {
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
                Err(error) => return Err((RuntimeError::Provider(error), Box::new(empty_turn()))),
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
                    let call = ToolCall::new(ToolCallId::new(), name, arguments)
                        .expect("provider tool names were checked above")
                        .with_provider_call_id(provider_call_id);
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
                Some(Err(error)) => return Err((RuntimeError::Provider(error), Box::new(turn))),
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
    async fn dispatch_tool(
        &self,
        context: &RunContext,
        attempt: AttemptId,
        call: ToolCall,
        cancellation: CancellationToken,
    ) -> Result<hull_core::ToolResult, RuntimeError> {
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
                return Ok(hull_core::ToolResult::new(
                    call.id(),
                    EffectId::new(),
                    ToolOutcome::Denied {
                        reason: "tool is not authorized for this project".into(),
                    },
                ));
            }
            return Err(RuntimeError::UnknownTool);
        };
        if call.provider_call_id().is_none()
            || !tool_arguments_match(&registration.schema().schema, call.arguments())
        {
            return Err(RuntimeError::InvalidToolArguments);
        }
        if let ToolBackend::Mcp { project, .. } = &registration.backend
            && *project != context.scope.project()
        {
            return Ok(hull_core::ToolResult::new(
                call.id(),
                EffectId::new(),
                ToolOutcome::Denied {
                    reason: "MCP server is not authorized for this project".into(),
                },
            ));
        }
        validate_tool_backend(&registration.backend, context, &call)?;
        let project_shell_root = if matches!(&registration.backend, ToolBackend::ProjectShell) {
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
        let is_mcp = matches!(&registration.backend, ToolBackend::Mcp { .. });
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
            match project_file_read(*project, root.clone(), context, &call, cancellation.clone())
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
                context,
                &call,
                fence,
                cancellation.clone(),
            )
            .await
        } else if matches!(&registration.backend, ToolBackend::ProjectShell) {
            if let Some(root) = project_shell_root {
                let command = call.arguments()["command"].as_str().unwrap_or_default();
                run_bounded_process(
                    ProcessRunConfig {
                        project,
                        root,
                        executable: PathBuf::from("/bin/sh"),
                        fixed_args: vec!["-c".into(), command.to_owned()],
                        stdin_data: None,
                        timeout: std::time::Duration::from_secs(
                            project_shell_timeout_seconds(call.arguments())
                                .unwrap_or(DEFAULT_PROJECT_SHELL_TIMEOUT_SECONDS),
                        ),
                        environment: project_shell_environment(std::env::vars_os()),
                        max_input_bytes: 0,
                        max_output_bytes: 64 * 1024,
                    },
                    context,
                    cancellation.clone(),
                )
                .await
            } else {
                ToolOutcome::Error {
                    code: "project_root_unavailable".into(),
                    message: "project root could not be resolved".into(),
                }
            }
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
        Ok(hull_core::ToolResult::new(call_id, effect, outcome))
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
        context: &RunContext,
        call: &ToolCall,
        fence: OwnerFence,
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
        let run = context.run;
        let root_for_prepare = root.clone();
        let prepared = self
            .store_call(move |store| {
                store.prepare_staged_write(
                    CommandId::new(),
                    root_for_prepare,
                    project,
                    run,
                    path,
                    expected_hash,
                    &bytes,
                    fence,
                )
            })
            .await;
        let Ok(prepared) = prepared else {
            return ToolOutcome::Error {
                code: "write_prepare_failed".into(),
                message: "project write could not be staged".into(),
            };
        };
        if cancellation.is_cancelled() {
            return ToolOutcome::Unknown {
                reason: "write was staged after dispatch admission and awaits reconciliation"
                    .into(),
            };
        }
        let command = prepared.command_id;
        let installed = self
            .store_call(move |store| store.install_staged_write(root, command, fence))
            .await;
        match installed {
            Ok(record) if record.status == hull_core::FileWriteStatus::Installed => {
                ToolOutcome::Success {
                    content: vec![ContentBlock::Text {
                        text: format!("installed {} {}", record.path, record.new_hash),
                    }],
                }
            }
            Ok(record) if record.status == hull_core::FileWriteStatus::Conflict => {
                ToolOutcome::Error {
                    code: "write_conflict".into(),
                    message: "project file changed before the write could be installed".into(),
                }
            }
            Ok(_) => ToolOutcome::Error {
                code: "write_stage_invalid".into(),
                message: "project write stage is unavailable or corrupt".into(),
            },
            Err(_) => ToolOutcome::Unknown {
                reason: "project write installation outcome requires reconciliation".into(),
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

fn validate_tool_backend(
    backend: &ToolBackend,
    context: &RunContext,
    call: &ToolCall,
) -> Result<(), RuntimeError> {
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
        let timeout_is_valid = project_shell_timeout_seconds(call.arguments()).is_some();
        return if call.arguments()["command"].as_str().is_some() && timeout_is_valid {
            Ok(())
        } else {
            Err(RuntimeError::InvalidToolArguments)
        };
    }
    let (project, is_write) = match backend {
        ToolBackend::Host(_) => return Ok(()),
        ToolBackend::ProjectShell => return Err(RuntimeError::InvalidToolArguments),
        ToolBackend::Mcp { project, .. } => {
            return if context.scope.project() == *project {
                Ok(())
            } else {
                Err(RuntimeError::InvalidToolArguments)
            };
        }
        ToolBackend::ProjectFileRead { project, .. } => (*project, false),
        ToolBackend::ProjectFileWrite { project, .. } => (*project, true),
        ToolBackend::BoundedProcess { .. } => unreachable!("handled above"),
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
    if is_write {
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
    Ok(())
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

fn project_shell_timeout_seconds(arguments: &serde_json::Value) -> Option<u64> {
    match arguments.get("timeout_seconds") {
        None => Some(DEFAULT_PROJECT_SHELL_TIMEOUT_SECONDS),
        Some(value) => value
            .as_u64()
            .filter(|timeout| (1..=MAX_PROJECT_SHELL_TIMEOUT_SECONDS).contains(timeout)),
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
            let _ = signal_process_group(process_group, "-KILL").await;
            let _ = child.wait().await;
            return ToolOutcome::Unknown {
                reason: "process stdin could not be established".into(),
            };
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let Some(stdout) = stdout else {
            let _ = signal_process_group(process_group, "-KILL").await;
            let _ = child.wait().await;
            return ToolOutcome::Unknown {
                reason: "process stdout could not be established".into(),
            };
        };
        let Some(stderr) = stderr else {
            let _ = signal_process_group(process_group, "-KILL").await;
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
        let mut stdout_task = tokio::spawn(read_limited(stdout, stdout_limit));
        let mut stderr_task = tokio::spawn(read_limited(stderr, stderr_limit));
        let result = tokio::select! {
            status = child.wait() => ProcessWait::Exited(status),
            () = cancellation.cancelled() => ProcessWait::Cancelled,
            () = tokio::time::sleep_until(deadline) => ProcessWait::TimedOut,
        };
        let status = match result {
            ProcessWait::Exited(status) => status.ok(),
            ProcessWait::Cancelled => {
                let _ = signal_process_group(process_group, "-KILL").await;
                let _ = child.start_kill();
                stdin_task.abort();
                stdout_task.abort();
                stderr_task.abort();
                return ToolOutcome::Unknown {
                    reason: "process was cancelled and its effect is not replayable".into(),
                };
            }
            ProcessWait::TimedOut => {
                let _ = signal_process_group(process_group, "-KILL").await;
                let _ = child.start_kill();
                stdin_task.abort();
                stdout_task.abort();
                stderr_task.abort();
                return ToolOutcome::Unknown {
                    reason: "process timed out and its effect is not replayable".into(),
                };
            }
        };
        if process_group_exists(process_group).await {
            let _ = signal_process_group(process_group, "-TERM").await;
            loop {
                if !process_group_exists(process_group).await {
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    let _ = signal_process_group(process_group, "-KILL").await;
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
        let drained = tokio::time::timeout_at(deadline, async {
            tokio::join!(&mut stdin_task, &mut stdout_task, &mut stderr_task)
        })
        .await;
        let Ok((_, Ok(Ok((stdout, stdout_overflow))), Ok(Ok((stderr, stderr_overflow))))) = drained
        else {
            let _ = signal_process_group(process_group, "-KILL").await;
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
            Some(_) => ToolOutcome::Error {
                code: "process_failed".into(),
                message: "authorized process exited unsuccessfully".into(),
            },
            None => ToolOutcome::Unknown {
                reason: "process exit status is unavailable; reconciliation is required".into(),
            },
        }
    }
}

async fn read_limited<R>(mut reader: R, limit: usize) -> std::io::Result<(Vec<u8>, bool)>
where
    R: AsyncRead + Unpin,
{
    let mut output = Vec::new();
    let mut overflow = false;
    let mut buffer = [0_u8; 8 * 1024];
    loop {
        let count = reader.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        let remaining = limit.saturating_sub(output.len());
        let keep = remaining.min(count);
        output.extend_from_slice(&buffer[..keep]);
        overflow |= keep != count;
    }
    Ok((output, overflow))
}

#[cfg(unix)]
async fn signal_process_group(process_group: u32, signal: &str) -> bool {
    TokioCommand::new("/bin/kill")
        .arg(signal)
        .arg(format!("-{process_group}"))
        .env_clear()
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .is_ok_and(|status| status.success())
}

#[cfg(unix)]
async fn process_group_exists(process_group: u32) -> bool {
    TokioCommand::new("/bin/kill")
        .arg("-0")
        .arg(format!("-{process_group}"))
        .env_clear()
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .is_ok_and(|status| status.success())
}

async fn project_file_read(
    project: ProjectId,
    root: PathBuf,
    context: &RunContext,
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
    let text = tokio::task::spawn_blocking(move || read_project_text(&root, &relative))
        .await
        .map_err(|_| RuntimeError::StoreWorkerFailed)??;
    Ok(ToolOutcome::Success {
        content: vec![ContentBlock::Text { text }],
    })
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

fn tool_arguments_match(schema: &serde_json::Value, arguments: &serde_json::Value) -> bool {
    let Some(argument_object) = arguments.as_object() else {
        return false;
    };
    let Some(schema_object) = schema.as_object() else {
        return false;
    };
    if schema_object
        .get("type")
        .is_some_and(|kind| kind.as_str() != Some("object"))
    {
        return false;
    }
    if let Some(required) = schema_object.get("required") {
        let Some(required) = required.as_array() else {
            return false;
        };
        if required
            .iter()
            .filter_map(serde_json::Value::as_str)
            .any(|key| !argument_object.contains_key(key))
        {
            return false;
        }
    }
    let properties = schema_object
        .get("properties")
        .and_then(serde_json::Value::as_object);
    if let Some(properties) = properties {
        for (name, value) in argument_object {
            match properties.get(name) {
                Some(property_schema) if value_matches_schema(value, property_schema) => {}
                Some(_) => return false,
                None if schema_object
                    .get("additionalProperties")
                    .and_then(serde_json::Value::as_bool)
                    == Some(false) =>
                {
                    return false;
                }
                None => {}
            }
        }
    }
    true
}

fn supported_tool_schema(schema: &serde_json::Value) -> bool {
    let Some(object) = schema.as_object() else {
        return false;
    };
    if object
        .keys()
        .any(|key| !SUPPORTED_TOOL_SCHEMA_KEYS.contains(&key.as_str()))
    {
        return false;
    }
    if let Some(schema_type) = object.get("type") {
        let valid_type = |value: &serde_json::Value| {
            matches!(
                value.as_str(),
                Some("object" | "string" | "boolean" | "integer" | "number" | "array" | "null")
            )
        };
        let valid = schema_type.as_array().map_or_else(
            || valid_type(schema_type),
            |types| !types.is_empty() && types.iter().all(valid_type),
        );
        if !valid {
            return false;
        }
    }
    if (object.contains_key("minLength") || object.contains_key("maxLength"))
        && !object.get("type").is_some_and(|kind| {
            kind.as_str() == Some("string")
                || kind
                    .as_array()
                    .is_some_and(|types| types.iter().any(|value| value.as_str() == Some("string")))
        })
    {
        return false;
    }
    if let Some(properties) = object.get("properties") {
        let Some(properties) = properties.as_object() else {
            return false;
        };
        if !properties.values().all(supported_tool_schema) {
            return false;
        }
    }
    if let Some(items) = object.get("items")
        && !supported_tool_schema(items)
    {
        return false;
    }
    if let Some(minimum) = object.get("minLength")
        && minimum.as_u64().is_none()
    {
        return false;
    }
    if let Some(maximum) = object.get("maxLength")
        && maximum.as_u64().is_none()
    {
        return false;
    }
    if let (Some(minimum), Some(maximum)) = (
        object.get("minLength").and_then(serde_json::Value::as_u64),
        object.get("maxLength").and_then(serde_json::Value::as_u64),
    ) && minimum > maximum
    {
        return false;
    }
    if object
        .get("additionalProperties")
        .is_some_and(|value| !value.is_boolean())
    {
        return false;
    }
    if object.get("required").is_some_and(|value| {
        !value
            .as_array()
            .is_some_and(|items| items.iter().all(serde_json::Value::is_string))
    }) {
        return false;
    }
    if object.get("enum").is_some_and(|value| !value.is_array()) {
        return false;
    }
    true
}

fn value_matches_schema(value: &serde_json::Value, schema: &serde_json::Value) -> bool {
    if let Some(values) = schema.get("enum").and_then(serde_json::Value::as_array)
        && !values.contains(value)
    {
        return false;
    }
    let matches_kind = |kind: &str| match kind {
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
        "number" => value.is_number(),
        "object" => value.is_object(),
        "array" => value.is_array(),
        "null" => value.is_null(),
        _ => false,
    };
    let type_matches = match schema.get("type") {
        Some(serde_json::Value::String(kind)) => matches_kind(kind),
        Some(serde_json::Value::Array(kinds)) => kinds
            .iter()
            .filter_map(serde_json::Value::as_str)
            .any(matches_kind),
        Some(_) => false,
        None => true,
    };
    if !type_matches {
        return false;
    }
    match schema.get("type").and_then(serde_json::Value::as_str) {
        Some("string") => string_length_matches(value, schema),
        Some("object") => tool_arguments_match(schema, value),
        Some("array") => schema
            .get("items")
            .and_then(|item_schema| value.as_array().map(|items| (item_schema, items)))
            .is_some_and(|(item_schema, items)| {
                items
                    .iter()
                    .all(|item| value_matches_schema(item, item_schema))
            }),
        _ if schema
            .get("type")
            .and_then(serde_json::Value::as_array)
            .is_some() =>
        {
            let kinds = schema["type"].as_array().expect("guarded above");
            if value.is_string() && kinds.iter().any(|kind| kind == "string") {
                string_length_matches(value, schema)
            } else if value.is_object() && kinds.iter().any(|kind| kind == "object") {
                tool_arguments_match(schema, value)
            } else if value.is_array() && kinds.iter().any(|kind| kind == "array") {
                schema
                    .get("items")
                    .and_then(|item_schema| value.as_array().map(|items| (item_schema, items)))
                    .is_some_and(|(item_schema, items)| {
                        items
                            .iter()
                            .all(|item| value_matches_schema(item, item_schema))
                    })
            } else {
                true
            }
        }
        _ => true,
    }
}

fn string_length_matches(value: &serde_json::Value, schema: &serde_json::Value) -> bool {
    let Some(text) = value.as_str() else {
        return false;
    };
    let character_count = text.chars().count() as u64;
    schema
        .get("minLength")
        .and_then(serde_json::Value::as_u64)
        .is_none_or(|minimum| character_count >= minimum)
        && schema
            .get("maxLength")
            .and_then(serde_json::Value::as_u64)
            .is_none_or(|maximum| character_count <= maximum)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;
    use hull_core::{
        ContentHash, EffectId, HeldDeliveryId, MessageId, ProjectRelativePath, ProviderCallId,
        QueueItemCloseReason, Role, ToolCallId, ToolResult, ToolSchema,
    };
    use hull_providers::{
        CapabilityAvailability, CredentialRef, ProviderFuture, ProviderId, ProviderRateLimitWindow,
        RateLimitWindowKind, RouteCapabilities, RouteId,
    };
    use std::{
        collections::BTreeSet,
        sync::{Arc, atomic::AtomicUsize},
    };
    use tokio::sync::Notify;

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn user_seat_message_is_artifact_backed_and_held_replay_never_dispatches() {
        let root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let route = Route::new(
            RouteId::from("seat-message-test"),
            ProviderId::from("openai"),
            "https://api.openai.com/v1",
            "fixture-model",
            None,
            RouteCapabilities {
                required: [Capability::Streaming].into_iter().collect(),
                available: [Capability::Streaming].into_iter().collect(),
            },
            [DisclosureCategory::Project].into_iter().collect(),
        );
        let provider_calls = Arc::new(AtomicUsize::new(0));
        let runtime = Runtime::new(
            Store::open(root.path().join("store.sqlite")).unwrap(),
            root.path().join("artifacts"),
            vec![route],
            vec![ProviderRegistration {
                id: ProviderId::from("openai"),
                name: "OpenAI fixture".into(),
                adapter: Arc::new(ScriptedProvider {
                    calls: Some(provider_calls.clone()),
                }),
            }],
        )
        .unwrap();
        runtime
            .store_call(move |store| store.create_project(CommandId::new(), project, "Messages"))
            .await
            .unwrap();
        runtime
            .store_call(move |store| {
                store.create_seat(CommandId::new(), project, seat, "Builder", "builder")
            })
            .await
            .unwrap();
        runtime
            .store_call(move |store| {
                store.create_task(
                    CommandId::new(),
                    project,
                    task,
                    "Review feedback",
                    QueueItemId::new(),
                    seat,
                )
            })
            .await
            .unwrap();
        runtime
            .store_call(move |store| {
                store.set_seat_delivery_policy(
                    CommandId::new(),
                    project,
                    seat,
                    None,
                    0,
                    hull_core::DeliveryPolicy::Paused,
                )
            })
            .await
            .unwrap();

        let delivery = HeldDeliveryId::new();
        let message = Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Review the latest customer feedback".into(),
            }],
        );
        let input = DeliverSeatMessageInput {
            command_id: CommandId::new(),
            delivery,
            project,
            seat,
            expected_generation: None,
            expected_control_revision: 1,
            message,
            execution: SeatMessageExecution {
                run: RunId::new(),
                attempt: AttemptId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                route: RouteId::from("seat-message-test"),
                route_source: SourceRevision::new(
                    ProjectRelativePath::new("provider-routes.json").unwrap(),
                    ContentHash::sha256(b"fixture route"),
                ),
                max_output_tokens: Some(32),
            },
        };
        let result = runtime.deliver_seat_message(input.clone()).await.unwrap();
        let SeatMessageDelivery::Held { record, receipt } = result else {
            panic!("paused user message should be held");
        };
        assert_eq!(record.source.actor, Actor::User);
        assert_eq!(record.source.command, input.command_id);
        assert_eq!(record.id, delivery);
        let artifact_path = root
            .path()
            .join("artifacts")
            .join(record.payload.path.as_str());
        let artifact_bytes = std::fs::read(artifact_path).unwrap();
        assert_eq!(
            ContentHash::sha256(&artifact_bytes),
            record.payload.content_hash
        );
        assert_eq!(
            serde_json::from_slice::<Message>(&artifact_bytes).unwrap(),
            input.message
        );
        assert_eq!(provider_calls.load(Ordering::SeqCst), 0);

        runtime
            .store_call(move |store| {
                store.set_seat_delivery_policy(
                    CommandId::new(),
                    project,
                    seat,
                    None,
                    1,
                    hull_core::DeliveryPolicy::Automatic,
                )
            })
            .await
            .unwrap();
        let replay = runtime.deliver_seat_message(input.clone()).await.unwrap();
        assert_eq!(
            replay,
            SeatMessageDelivery::Held { record, receipt },
            "retry must return the original held disposition even after policy changes"
        );
        assert_eq!(provider_calls.load(Ordering::SeqCst), 0);

        let mut admitted_input = input;
        admitted_input.command_id = CommandId::new();
        admitted_input.delivery = HeldDeliveryId::new();
        admitted_input.expected_control_revision = 2;
        admitted_input.message = Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: "Review the latest customer feedback again".into(),
            }],
        );
        admitted_input.execution.run = RunId::new();
        admitted_input.execution.attempt = AttemptId::new();
        let admitted = runtime
            .deliver_seat_message(admitted_input.clone())
            .await
            .unwrap();
        assert!(matches!(
            admitted,
            SeatMessageDelivery::Submitted { run, .. } if run == admitted_input.execution.run
        ));
        assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
    }

    struct ScriptedProvider {
        calls: Option<Arc<AtomicUsize>>,
    }

    struct OAuthUsageProvider {
        session_status_reads: Arc<AtomicUsize>,
    }

    impl Provider for OAuthUsageProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming].into_iter().collect()
        }

        fn oauth_rate_limit_window_kinds(&self, route: &Route) -> Option<Vec<RateLimitWindowKind>> {
            route
                .credential
                .as_ref()
                .map(|_| vec![RateLimitWindowKind::Requests, RateLimitWindowKind::Tokens])
        }

        fn oauth_session_expires_at(
            &self,
            route: &Route,
        ) -> Option<ProviderFuture<'_, Result<Option<u64>, ProviderError>>> {
            self.session_status_reads.fetch_add(1, Ordering::SeqCst);
            let signed_in = route
                .credential
                .as_ref()
                .is_some_and(|reference| reference.as_str() == "signed-in");
            Some(Box::pin(
                async move { Ok(signed_in.then_some(1_900_000_000)) },
            ))
        }

        fn stream(
            &self,
            _request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            Box::pin(async {
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::RateLimitWindow(ProviderRateLimitWindow {
                        kind: RateLimitWindowKind::Requests,
                        used_fraction: Some(0.25),
                        resets_at_unix_seconds: Some(1_900_000_100),
                    })),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            })
        }
    }

    #[tokio::test]
    async fn oauth_usage_snapshot_never_reads_credentials_and_updates_observed_headers() {
        let root = tempfile::tempdir().unwrap();
        let provider_id = ProviderId::from("openai");
        let route = usage_test_route("signed-in", "signed-in");
        let routes = vec![route.clone()];
        let session_status_reads = Arc::new(AtomicUsize::new(0));
        let adapter = Arc::new(OAuthUsageProvider {
            session_status_reads: session_status_reads.clone(),
        });
        let runtime = Runtime::new(
            Store::open(root.path().join("store.sqlite")).unwrap(),
            root.path().join("artifacts"),
            routes,
            vec![ProviderRegistration {
                id: provider_id,
                name: "OpenAI".into(),
                adapter: adapter.clone(),
            }],
        )
        .unwrap();

        let before = runtime.provider_usage_snapshot().unwrap();
        assert_eq!(session_status_reads.load(Ordering::SeqCst), 0);
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].plan_name, None);
        assert_eq!(before[0].windows[0].label, "request rate limit");
        assert_eq!(before[0].windows[0].used_fraction, None);
        assert_eq!(before[0].windows[1].used_fraction, None);

        let result = runtime
            .run_provider(
                RunId::new(),
                AttemptId::new(),
                route,
                adapter,
                Vec::new(),
                Vec::new(),
                None,
                None,
                None,
                CancellationToken::new(),
            )
            .await;
        assert!(result.is_ok(), "provider turn should complete");

        let after = runtime.provider_usage_snapshot().unwrap();
        assert_eq!(session_status_reads.load(Ordering::SeqCst), 0);
        assert_eq!(after[0].windows[0].used_fraction, Some(0.25));
        assert_eq!(
            after[0].windows[0].resets_at_unix_seconds,
            Some(1_900_000_100)
        );
        assert_eq!(after[0].windows[1].used_fraction, None);
    }

    fn usage_test_route(route_id: &str, credential: &str) -> Route {
        Route::new(
            RouteId::from(route_id),
            ProviderId::from("openai"),
            "https://api.openai.com/v1",
            "gpt-6-luna",
            Some(CredentialRef::from(credential)),
            RouteCapabilities {
                required: [Capability::Streaming].into_iter().collect(),
                available: [Capability::Streaming].into_iter().collect(),
            },
            [DisclosureCategory::Project].into_iter().collect(),
        )
    }

    struct RetryHistoryProvider {
        calls: Arc<AtomicUsize>,
        saw_committed_tool_history: Arc<AtomicBool>,
    }

    struct ToolLoopProvider {
        calls: Arc<AtomicUsize>,
        saw_tool_result: Arc<AtomicBool>,
    }

    struct ConfigurableToolProvider {
        calls: Arc<AtomicUsize>,
        saw_tool_result: Arc<AtomicBool>,
        arguments: serde_json::Value,
        fragment: String,
    }

    struct DetachedChildCleanup(std::path::PathBuf);

    impl Drop for DetachedChildCleanup {
        fn drop(&mut self) {
            let Ok(pid) = std::fs::read_to_string(&self.0) else {
                return;
            };
            let _ = std::process::Command::new("/bin/kill")
                .args(["-KILL", pid.trim()])
                .stderr(std::process::Stdio::null())
                .status();
        }
    }

    struct DuplicateNativeIdProvider {
        calls: Arc<AtomicUsize>,
    }

    impl Provider for DuplicateNativeIdProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming, Capability::ToolCalls]
                .into_iter()
                .collect()
        }

        fn stream(
            &self,
            _request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async {
                let native_id = ProviderCallId::new("same-native-call").unwrap();
                let events = (0..2)
                    .flat_map(|index| {
                        let native_id = native_id.clone();
                        [
                            Ok(ProviderEvent::ToolCallStarted {
                                index,
                                provider_call_id: native_id.clone(),
                                name: "echo".into(),
                            }),
                            Ok(ProviderEvent::ToolCallComplete {
                                index,
                                provider_call_id: native_id,
                                name: "echo".into(),
                                arguments: serde_json::json!({"text": "hello"}),
                            }),
                        ]
                    })
                    .chain([Ok(ProviderEvent::Completed)])
                    .collect::<Vec<Result<ProviderEvent, ProviderError>>>();
                Ok(Box::pin(stream::iter(events)) as ProviderStream)
            })
        }
    }

    impl Provider for ConfigurableToolProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming, Capability::ToolCalls]
                .into_iter()
                .collect()
        }

        fn stream(
            &self,
            request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            let calls = self.calls.clone();
            let saw_tool_result = self.saw_tool_result.clone();
            let arguments = self.arguments.clone();
            let fragment = self.fragment.clone();
            Box::pin(async move {
                let invocation = calls.fetch_add(1, Ordering::SeqCst);
                if invocation > 0 {
                    saw_tool_result.store(
                        request.messages().iter().any(|message| {
                            message
                                .content()
                                .iter()
                                .any(|block| matches!(block, ContentBlock::ToolResult(_)))
                        }),
                        Ordering::SeqCst,
                    );
                    return Ok(Box::pin(stream::iter(vec![
                        Ok(ProviderEvent::TextDelta("done".into())),
                        Ok(ProviderEvent::Completed),
                    ])) as ProviderStream);
                }
                let provider_call_id = ProviderCallId::new("file-call-1").unwrap();
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: provider_call_id.clone(),
                        name: request.tools()[0].name.clone(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id,
                        name: request.tools()[0].name.clone(),
                        arguments,
                    }),
                    Ok(ProviderEvent::Usage(TokenUsage {
                        input: 5,
                        output: 2,
                        cache_read: 0,
                        cache_write: 0,
                        cache_write_details: None,
                    })),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            })
        }
    }

    impl Provider for ToolLoopProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming, Capability::ToolCalls]
                .into_iter()
                .collect()
        }

        fn stream(
            &self,
            request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            let calls = self.calls.clone();
            let saw_tool_result = self.saw_tool_result.clone();
            Box::pin(async move {
                let invocation = calls.fetch_add(1, Ordering::SeqCst);
                if invocation == 0 {
                    assert_eq!(request.tools().len(), 1);
                    let provider_call_id = ProviderCallId::new("provider-call-1").unwrap();
                    let events = vec![
                        Ok(ProviderEvent::ToolCallStarted {
                            index: 0,
                            provider_call_id: provider_call_id.clone(),
                            name: "echo".into(),
                        }),
                        Ok(ProviderEvent::ToolCallArgumentsDelta {
                            index: 0,
                            fragment: r#"{"text":"hello"}"#.into(),
                        }),
                        Ok(ProviderEvent::ToolCallComplete {
                            index: 0,
                            provider_call_id,
                            name: "echo".into(),
                            arguments: serde_json::json!({"text":"hello"}),
                        }),
                        Ok(ProviderEvent::Usage(TokenUsage {
                            input: 3,
                            output: 1,
                            cache_read: 0,
                            cache_write: 0,
                            cache_write_details: None,
                        })),
                        Ok(ProviderEvent::Completed),
                    ];
                    Ok(Box::pin(stream::iter(events)) as ProviderStream)
                } else {
                    saw_tool_result.store(
                        request.messages().iter().any(|message| {
                            message
                                .content()
                                .iter()
                                .any(|block| matches!(block, ContentBlock::ToolResult(_)))
                        }),
                        Ordering::SeqCst,
                    );
                    Ok(Box::pin(stream::iter(vec![
                        Ok(ProviderEvent::TextDelta("done".into())),
                        Ok(ProviderEvent::Completed),
                    ])) as ProviderStream)
                }
            })
        }
    }

    struct EchoTool {
        schema: ToolSchema,
        calls: Arc<AtomicUsize>,
    }

    struct CancelledTool {
        schema: ToolSchema,
    }

    impl RuntimeTool for EchoTool {
        fn schema(&self) -> &ToolSchema {
            &self.schema
        }

        fn invoke(
            &self,
            _context: ToolExecutionContext,
            call: ToolCall,
            _cancellation: CancellationToken,
        ) -> ToolFuture<'_> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let value = call.arguments()["text"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            Box::pin(async move {
                Ok(ToolOutcome::Success {
                    content: vec![ContentBlock::Text { text: value }],
                })
            })
        }
    }

    impl RuntimeTool for CancelledTool {
        fn schema(&self) -> &ToolSchema {
            &self.schema
        }

        fn invoke(
            &self,
            _context: ToolExecutionContext,
            _call: ToolCall,
            _cancellation: CancellationToken,
        ) -> ToolFuture<'_> {
            Box::pin(async { Ok(ToolOutcome::Cancelled) })
        }
    }

    impl Provider for ScriptedProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming].into_iter().collect()
        }

        fn stream(
            &self,
            _request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            let calls = self.calls.clone();
            Box::pin(async move {
                if let Some(calls) = calls {
                    calls.fetch_add(1, Ordering::SeqCst);
                }
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("durable ".to_owned())),
                    Ok(ProviderEvent::TextDelta("answer".to_owned())),
                    Ok(ProviderEvent::Usage(TokenUsage {
                        input: 4,
                        output: 2,
                        cache_read: 0,
                        cache_write: 0,
                        cache_write_details: None,
                    })),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            })
        }
    }

    impl Provider for RetryHistoryProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming].into_iter().collect()
        }

        fn stream(
            &self,
            request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            let calls = self.calls.clone();
            let saw_committed_tool_history = self.saw_committed_tool_history.clone();
            Box::pin(async move {
                let messages = request.messages();
                let tool_call_position = messages.iter().position(|message| {
                    message
                        .content()
                        .iter()
                        .any(|block| matches!(block, ContentBlock::ToolCall(_)))
                });
                let tool_result_position = messages.iter().position(|message| {
                    message
                        .content()
                        .iter()
                        .any(|block| matches!(block, ContentBlock::ToolResult(_)))
                });
                saw_committed_tool_history.store(
                    matches!(
                        (tool_call_position, tool_result_position),
                        (Some(call), Some(result)) if call < result
                    ),
                    Ordering::SeqCst,
                );
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("retry completed".to_owned())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            })
        }
    }

    struct HangingProvider {
        started: Arc<Notify>,
    }

    impl Provider for HangingProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming].into_iter().collect()
        }

        fn stream(
            &self,
            _request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            let started = self.started.clone();
            Box::pin(async move {
                started.notify_one();
                Ok(
                    Box::pin(stream::pending::<Result<ProviderEvent, ProviderError>>())
                        as ProviderStream,
                )
            })
        }
    }

    struct FailingProvider;

    impl Provider for FailingProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming].into_iter().collect()
        }

        fn stream(
            &self,
            _request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            Box::pin(async {
                Ok(Box::pin(stream::iter(vec![Err(ProviderError::Transient)])) as ProviderStream)
            })
        }
    }

    struct IncompleteProvider;

    impl Provider for IncompleteProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming].into_iter().collect()
        }

        fn stream(
            &self,
            _request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            Box::pin(async {
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::Usage(TokenUsage {
                        input: 7,
                        output: 3,
                        cache_read: 0,
                        cache_write: 0,
                        cache_write_details: None,
                    })),
                    Ok(ProviderEvent::Incomplete),
                ])) as ProviderStream)
            })
        }
    }

    struct GatedProvider {
        started: Arc<Notify>,
        release: Arc<Notify>,
    }

    impl Provider for GatedProvider {
        fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
            [Capability::Streaming].into_iter().collect()
        }

        fn stream(
            &self,
            _request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            let started = self.started.clone();
            let release = self.release.clone();
            Box::pin(async move {
                started.notify_one();
                let events = stream::once(async move {
                    release.notified().await;
                    Ok(ProviderEvent::Completed)
                });
                Ok(Box::pin(events) as ProviderStream)
            })
        }
    }

    fn test_runtime(root: &Path) -> Runtime {
        test_runtime_with(root, Arc::new(ScriptedProvider { calls: None }))
    }

    fn test_runtime_with(root: &Path, adapter: Arc<dyn Provider>) -> Runtime {
        let store = Store::open(root.join("store.sqlite")).unwrap();
        let route_id = RouteId::from("scripted-route");
        let provider_id = ProviderId::from("scripted");
        let route = Route::new(
            route_id,
            provider_id.clone(),
            "https://example.invalid",
            "test-model",
            None,
            RouteCapabilities {
                required: BTreeSet::from([Capability::Streaming]).into(),
                available: BTreeSet::from([Capability::Streaming]).into(),
            },
            [DisclosureCategory::Project].into_iter().collect(),
        );
        Runtime::new(
            store,
            root.join("artifacts"),
            vec![route],
            vec![ProviderRegistration {
                id: provider_id,
                name: "scripted".to_owned(),
                adapter,
            }],
        )
        .unwrap()
    }

    fn test_runtime_with_tools(
        root: &Path,
        adapter: Arc<dyn Provider>,
        tools: Vec<ToolRegistration>,
    ) -> Runtime {
        let store = Store::open(root.join("store.sqlite")).unwrap();
        let route_id = RouteId::from("scripted-route");
        let provider_id = ProviderId::from("scripted");
        let route = Route::new(
            route_id,
            provider_id.clone(),
            "https://example.invalid",
            "test-model",
            None,
            RouteCapabilities {
                required: BTreeSet::from([Capability::Streaming]).into(),
                available: BTreeSet::from([Capability::Streaming, Capability::ToolCalls]).into(),
            },
            [DisclosureCategory::Project].into_iter().collect(),
        );
        Runtime::new_with_tools(
            store,
            root.join("artifacts"),
            vec![route],
            vec![ProviderRegistration {
                id: provider_id,
                name: "scripted".to_owned(),
                adapter,
            }],
            tools,
        )
        .unwrap()
    }

    async fn create_project_and_task(
        runtime: &Runtime,
        project: ProjectId,
        seat: SeatId,
        task: TaskId,
    ) {
        runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "fixture".into(),
                root: Some(std::env::temp_dir()),
            })
            .await
            .unwrap();
        runtime
            .submit(RuntimeCommand::CreateTask {
                command_id: CommandId::new(),
                project,
                task,
                title: "generate".into(),
                queue_item: QueueItemId::new(),
                owner: seat,
            })
            .await
            .unwrap();
    }

    #[tokio::test]
    #[allow(
        clippy::too_many_lines,
        reason = "This public Runtime journey checks snapshot, human lease, lifecycle CAS, and stale/resumed owner behavior as one acceptance flow."
    )]
    async fn public_startup_snapshot_human_lease_and_idle_lifecycle_are_coherent() {
        let root = tempfile::tempdir().unwrap();
        let runtime = test_runtime(root.path());
        let project = ProjectId::new();
        let seat = SeatId::new();
        runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "lifecycle-fixture".into(),
                root: Some(std::env::temp_dir()),
            })
            .await
            .unwrap();
        let now = Timestamp::from_utc(chrono::Utc::now());
        let expiry =
            Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS));
        let holder = "f5b-idle-test".to_owned();
        let owner = runtime
            .acquire_owner(seat, holder.clone(), expiry)
            .await
            .unwrap();
        let human_expiry = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(120));
        let source_revision = SourceRevision::new(
            ProjectRelativePath::new("seat.toml").unwrap(),
            ContentHash::sha256(b"idle policy"),
        );
        runtime
            .set_human_control_lease(
                CommandId::new(),
                project,
                seat,
                0,
                Some(HumanControlLease {
                    project,
                    seat,
                    generation: owner.fence.generation,
                    control_revision: 1,
                    expires_at: human_expiry,
                }),
            )
            .await
            .unwrap();

        let last_activity = Timestamp::from_utc(now.as_utc() - chrono::Duration::minutes(1));
        let policy = IdlePolicy {
            enabled: true,
            idle_after: chrono::Duration::seconds(10),
        };
        let blocked = runtime
            .reconcile_seat_idle(
                CommandId::new(),
                project,
                seat,
                owner.fence,
                source_revision.clone(),
                now,
                Some(last_activity),
                policy,
                100,
            )
            .await
            .unwrap();
        assert_eq!(blocked, IdleDecision::Awake);
        let snapshot = runtime.startup_snapshot(project, 100).await.unwrap();
        assert_eq!(snapshot.seats[0].state, SeatLifecycleState::Awake);
        assert!(snapshot.human_control_leases.iter().any(|lease| {
            lease.seat == seat && !lease.revoked && lease.expires_at == Some(human_expiry)
        }));

        runtime
            .set_human_control_lease(CommandId::new(), project, seat, 1, None)
            .await
            .unwrap();
        let unblocked = runtime
            .reconcile_seat_idle(
                CommandId::new(),
                project,
                seat,
                owner.fence,
                source_revision,
                now,
                Some(last_activity),
                policy,
                100,
            )
            .await
            .unwrap();
        assert_eq!(unblocked, IdleDecision::Dormant);
        let snapshot = runtime.startup_snapshot(project, 100).await.unwrap();
        assert_eq!(snapshot.seats[0].state, SeatLifecycleState::Dormant);
        assert!(
            snapshot
                .human_control_leases
                .iter()
                .any(|lease| { lease.seat == seat && lease.revoked && lease.expires_at.is_none() })
        );
        runtime.release_owner(owner.fence, holder).await.unwrap();
        let after_release = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(1));
        assert!(matches!(
            runtime.validate_owner(owner.fence, after_release).await,
            Err(RuntimeError::Store(StoreError::StaleFence))
        ));
        let resumed = runtime
            .acquire_owner(
                seat,
                "f5b-idle-resumed".into(),
                Timestamp::from_utc(
                    now.as_utc() + chrono::Duration::seconds(2 * OWNER_LEASE_SECONDS),
                ),
            )
            .await
            .unwrap();
        assert_ne!(resumed.fence.generation, owner.fence.generation);
        runtime.validate_owner(resumed.fence, now).await.unwrap();
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn reconcile_idle_rejects_a_released_owner_without_mutating_lifecycle() {
        let root = tempfile::tempdir().unwrap();
        let runtime = test_runtime(root.path());
        let project = ProjectId::new();
        let seat = SeatId::new();
        runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "stale-idle-fence".into(),
                root: Some(std::env::temp_dir()),
            })
            .await
            .unwrap();
        let now = Timestamp::from_utc(chrono::Utc::now());
        let lease = runtime
            .acquire_owner(
                seat,
                "stale-idle-fence-test".into(),
                Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(60)),
            )
            .await
            .unwrap();
        runtime
            .release_owner(lease.fence, "stale-idle-fence-test".into())
            .await
            .unwrap();
        let now = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(1));

        let result = runtime
            .reconcile_seat_idle(
                CommandId::new(),
                project,
                seat,
                lease.fence,
                SourceRevision::new(
                    ProjectRelativePath::new("seat.toml").unwrap(),
                    ContentHash::sha256(b"stale idle policy"),
                ),
                now,
                Some(Timestamp::from_utc(
                    now.as_utc() - chrono::Duration::hours(1),
                )),
                IdlePolicy {
                    enabled: true,
                    idle_after: chrono::Duration::seconds(1),
                },
                100,
            )
            .await;
        assert!(
            matches!(result, Err(RuntimeError::Store(StoreError::StaleFence))),
            "released owner should fail with StaleFence, got {result:?}"
        );
        let snapshot = runtime.startup_snapshot(project, 100).await.unwrap();
        assert!(
            snapshot.seats.is_empty(),
            "stale fence must not persist idle state"
        );
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn reconcile_idle_rejects_a_released_owner_on_the_noop_path() {
        let root = tempfile::tempdir().unwrap();
        let runtime = test_runtime(root.path());
        let project = ProjectId::new();
        let seat = SeatId::new();
        runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "stale-idle-noop-fence".into(),
                root: Some(std::env::temp_dir()),
            })
            .await
            .unwrap();
        let now = Timestamp::from_utc(chrono::Utc::now());
        let lease = runtime
            .acquire_owner(
                seat,
                "stale-idle-noop-fence-test".into(),
                Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(60)),
            )
            .await
            .unwrap();
        let source_revision = SourceRevision::new(
            ProjectRelativePath::new("seat.toml").unwrap(),
            ContentHash::sha256(b"stale idle no-op policy"),
        );
        let policy = IdlePolicy {
            enabled: false,
            idle_after: chrono::Duration::minutes(1),
        };
        assert_eq!(
            runtime
                .reconcile_seat_idle(
                    CommandId::new(),
                    project,
                    seat,
                    lease.fence,
                    source_revision.clone(),
                    now,
                    Some(now),
                    policy,
                    100,
                )
                .await
                .unwrap(),
            IdleDecision::Awake
        );
        let before = runtime.startup_snapshot(project, 100).await.unwrap();
        let previous_state = before.seats[0].state;
        let previous_revision = before.seats[0].revision;
        assert_eq!(previous_state, SeatLifecycleState::Awake);
        runtime
            .release_owner(lease.fence, "stale-idle-noop-fence-test".into())
            .await
            .unwrap();

        let result = runtime
            .reconcile_seat_idle(
                CommandId::new(),
                project,
                seat,
                lease.fence,
                source_revision,
                Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(1)),
                Some(now),
                policy,
                100,
            )
            .await;
        assert!(
            matches!(result, Err(RuntimeError::Store(StoreError::StaleFence))),
            "released owner must fail even when lifecycle reconciliation is a no-op: {result:?}"
        );
        let after = runtime.startup_snapshot(project, 100).await.unwrap();
        assert_eq!(after.seats[0].state, previous_state);
        assert_eq!(after.seats[0].revision, previous_revision);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn explicit_retry_uses_new_attempt_and_replays_without_redispatch() {
        let root = tempfile::tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let runtime = test_runtime_with(
            root.path(),
            Arc::new(ScriptedProvider {
                calls: Some(calls.clone()),
            }),
        );
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        let old_attempt = AttemptId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let now = Timestamp::from_utc(chrono::Utc::now());
        let holder = format!("hull-runtime:{run}");
        let lease = runtime
            .acquire_owner(
                seat,
                holder,
                Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS)),
            )
            .await
            .unwrap();
        let route_source = SourceRevision::new(
            ProjectRelativePath::new("route.toml").unwrap(),
            ContentHash::sha256(b"fixture route"),
        );
        let context = RunContext::new(
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            lease.fence,
            vec![route_source.clone()],
        );
        let route_snapshot = AttemptRouteSnapshot {
            provider: "scripted".into(),
            route: "scripted-route".into(),
            model: "test-model".into(),
            source_revision: route_source,
            credential_ref: None,
        };
        runtime
            .store_call(move |store| {
                store.begin_run(CommandId::new(), context)?;
                store.start_attempt(
                    CommandId::new(),
                    run,
                    old_attempt,
                    route_snapshot,
                    lease.fence,
                )?;
                Ok(())
            })
            .await
            .unwrap();
        runtime.reconcile_startup(project, 100).await.unwrap();

        let command_id = CommandId::new();
        let new_attempt = AttemptId::new();
        let retry = || RuntimeCommand::RetryInterrupted {
            command_id,
            project,
            run,
            attempt: new_attempt,
            messages: Vec::new(),
            max_output_tokens: Some(16),
        };
        let first = runtime.submit(retry()).await.unwrap();
        let replay = runtime.submit(retry()).await.unwrap();
        assert_eq!(first, replay);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let snapshot = runtime.startup_snapshot(project, 100).await.unwrap();
        let recovered_run = snapshot
            .runs
            .iter()
            .find(|record| record.context.run == run)
            .unwrap();
        assert_eq!(recovered_run.context.owner, lease.fence);
        let retried_attempt = snapshot
            .attempts
            .iter()
            .find(|record| record.run == run && record.attempt == new_attempt)
            .unwrap();
        assert_ne!(retried_attempt.owner, lease.fence);
        assert!(snapshot.attempts.iter().any(|record| {
            record.run == run
                && record.attempt == new_attempt
                && record.state == AttemptState::Completed
        }));
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn generate_retry_has_own_command_receipt_and_preserves_original_uncertainty() {
        let root = tempfile::tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let saw_committed_tool_history = Arc::new(AtomicBool::new(false));
        let runtime = test_runtime_with(
            root.path(),
            Arc::new(RetryHistoryProvider {
                calls: calls.clone(),
                saw_committed_tool_history: saw_committed_tool_history.clone(),
            }),
        );
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        let original_attempt = AttemptId::new();
        let scope = Scope::new(project, None, None).unwrap();
        create_project_and_task(&runtime, project, seat, task).await;

        let original_command_id = CommandId::new();
        let original_message_id = MessageId::new();
        let route_source = SourceRevision::new(
            ProjectRelativePath::new("route.toml").unwrap(),
            ContentHash::sha256(b"route"),
        );
        let messages = vec![Message::new(
            original_message_id,
            Role::User,
            vec![ContentBlock::Text {
                text: "retry after interruption".to_owned(),
            }],
        )];
        let payload_bytes = serde_json::to_vec(&(
            run,
            original_attempt,
            task,
            &scope,
            seat,
            "scripted-route",
            &route_source,
            &messages,
            Some(16),
        ))
        .unwrap();
        let payload_hash = GeneratePayloadHashV1(ContentHash::sha256(&payload_bytes));
        let now = Timestamp::from_utc(chrono::Utc::now());
        let holder = format!("hull-runtime:{run}");
        let expiry =
            Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS));
        let route_snapshot = AttemptRouteSnapshot {
            provider: "scripted".into(),
            route: "scripted-route".into(),
            model: "test-model".into(),
            source_revision: route_source.clone(),
            credential_ref: None,
        };
        let call_id = ToolCallId::new();
        let tool_call =
            ToolCall::new(call_id, "echo", serde_json::json!({"text": "before retry"})).unwrap();
        let tool_result = ToolResult::new(
            call_id,
            EffectId::new(),
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: "committed before interruption".to_owned(),
                }],
            },
        );
        let original_assistant = Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::ToolCall(tool_call)],
        );
        let original_tool_result = Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(tool_result)],
        );
        let holder_for_admission = holder.clone();
        let fence = runtime
            .store_call(move |store| {
                let admission = store.admit_generate(
                    original_command_id,
                    &payload_hash,
                    run,
                    original_attempt,
                    task,
                    &scope,
                    vec![route_source],
                    seat,
                    &holder_for_admission,
                    expiry,
                )?;
                store.start_attempt(
                    CommandId::new(),
                    run,
                    original_attempt,
                    route_snapshot,
                    admission.context.owner,
                )?;
                Ok(admission.context.owner)
            })
            .await
            .unwrap();
        runtime
            .persist_transcript(project, run, original_attempt, 1, original_assistant, fence)
            .await
            .unwrap();
        runtime
            .persist_transcript(
                project,
                run,
                original_attempt,
                2,
                original_tool_result,
                fence,
            )
            .await
            .unwrap();
        runtime
            .store_call(move |store| {
                store.transition_attempt(
                    CommandId::new(),
                    run,
                    original_attempt,
                    AttemptState::Interrupted,
                    fence,
                )?;
                store.transition_run(CommandId::new(), run, RunState::Interrupted, fence)?;
                store.release_owner(fence, &holder)?;
                Ok(())
            })
            .await
            .unwrap();
        runtime.reconcile_startup(project, 100).await.unwrap();
        assert!(matches!(
            runtime
                .submit(generate_command(
                    original_command_id,
                    run,
                    original_attempt,
                    task,
                    Scope::new(project, None, None).unwrap(),
                    seat,
                    original_message_id,
                    "retry after interruption",
                    Some(16),
                ))
                .await,
            Err(RuntimeError::PreviousRunUncertain)
        ));

        let human_control_expiry = Timestamp::from_utc(
            chrono::Utc::now() + chrono::Duration::seconds(OWNER_LEASE_SECONDS),
        );
        let control_holder = "f5c-retry-human-control".to_owned();
        let control_owner = runtime
            .acquire_owner(seat, control_holder.clone(), human_control_expiry)
            .await
            .unwrap();
        runtime
            .set_human_control_lease(
                CommandId::new(),
                project,
                seat,
                0,
                Some(HumanControlLease {
                    project,
                    seat,
                    generation: control_owner.fence.generation,
                    control_revision: 1,
                    expires_at: human_control_expiry,
                }),
            )
            .await
            .unwrap();
        runtime
            .release_owner(control_owner.fence, control_holder)
            .await
            .unwrap();
        let blocked_retry = runtime
            .submit(generate_command(
                CommandId::new(),
                run,
                AttemptId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                original_message_id,
                "retry after interruption",
                Some(16),
            ))
            .await;
        assert!(matches!(
            blocked_retry,
            Err(RuntimeError::Store(StoreError::HumanControlActive))
        ));
        let after_blocked_retry = runtime.startup_snapshot(project, 100).await.unwrap();
        assert_eq!(
            after_blocked_retry
                .runs
                .iter()
                .find(|record| record.context.run == run)
                .unwrap()
                .state,
            RunState::Interrupted
        );
        runtime
            .set_human_control_lease(CommandId::new(), project, seat, 1, None)
            .await
            .unwrap();

        let retry_command_id = CommandId::new();
        let retry_attempt = AttemptId::new();
        let retry_command = generate_command(
            retry_command_id,
            run,
            retry_attempt,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            original_message_id,
            "retry after interruption",
            Some(16),
        );
        let retry_receipt = runtime.submit(retry_command).await.unwrap();
        assert!(saw_committed_tool_history.load(Ordering::SeqCst));
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();

        let reopened = test_runtime_with(
            root.path(),
            Arc::new(ScriptedProvider {
                calls: Some(calls.clone()),
            }),
        );
        let replayed_retry = reopened
            .submit(generate_command(
                retry_command_id,
                run,
                retry_attempt,
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                original_message_id,
                "retry after interruption",
                Some(16),
            ))
            .await
            .unwrap();
        assert_eq!(replayed_retry, retry_receipt);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(matches!(
            reopened
                .submit(generate_command(
                    original_command_id,
                    run,
                    original_attempt,
                    task,
                    Scope::new(project, None, None).unwrap(),
                    seat,
                    original_message_id,
                    "retry after interruption",
                    Some(16),
                ))
                .await,
            Err(RuntimeError::PreviousRunUncertain)
        ));
        reopened.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn architect_recovery_allows_new_generation_without_stale_recovery_lease() {
        let root = tempfile::tempdir().unwrap();
        let runtime = test_runtime(root.path());
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let queue_item = QueueItemId::new();
        let run = RunId::new();
        let attempt = AttemptId::new();
        runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "interrupted-recovery".into(),
                root: Some(std::env::temp_dir()),
            })
            .await
            .unwrap();
        runtime
            .submit(RuntimeCommand::CreateTask {
                command_id: CommandId::new(),
                project,
                task,
                title: "interrupted recovery".into(),
                queue_item,
                owner: seat,
            })
            .await
            .unwrap();

        let now = Timestamp::from_utc(chrono::Utc::now());
        let holder = format!("hull-runtime:{run}");
        let lease = runtime
            .acquire_owner(
                seat,
                holder,
                Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS)),
            )
            .await
            .unwrap();
        let route_source = SourceRevision::new(
            ProjectRelativePath::new("route.toml").unwrap(),
            ContentHash::sha256(b"fixture route"),
        );
        let context = RunContext::new(
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            lease.fence,
            vec![route_source.clone()],
        );
        let route_snapshot = AttemptRouteSnapshot {
            provider: "fixture".into(),
            route: "fixture-route".into(),
            model: "test-model".into(),
            source_revision: route_source,
            credential_ref: None,
        };
        runtime
            .store_call(move |store| {
                store.begin_run(CommandId::new(), context)?;
                store.start_attempt(CommandId::new(), run, attempt, route_snapshot, lease.fence)?;
                Ok(())
            })
            .await
            .unwrap();

        runtime.reconcile_startup(project, 100).await.unwrap();
        let snapshot = runtime.startup_snapshot(project, 100).await.unwrap();
        let recovered_run = snapshot
            .runs
            .iter()
            .find(|record| record.context.run == run)
            .unwrap();
        assert_eq!(recovered_run.state, RunState::Interrupted);
        let recovered_attempt = snapshot
            .attempts
            .iter()
            .find(|record| record.run == run && record.attempt == attempt)
            .unwrap();
        assert_eq!(recovered_attempt.state, AttemptState::Interrupted);
        let fresh = runtime
            .submit(generate_command(
                CommandId::new(),
                RunId::new(),
                AttemptId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "fresh work after recovery",
                Some(32),
            ))
            .await;
        assert!(
            fresh.is_ok(),
            "recovery must not leave a stale owner lease: {fresh:?}"
        );
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn runtime_holds_exclusive_store_coordinator_while_open() {
        let root = tempfile::tempdir().unwrap();
        let runtime = test_runtime(root.path());
        assert!(matches!(
            Store::open(root.path().join("store.sqlite")),
            Err(StoreError::CoordinatorAlreadyRunning)
        ));
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        assert!(Store::open(root.path().join("store.sqlite")).is_ok());
    }

    #[tokio::test]
    #[allow(
        clippy::too_many_lines,
        reason = "This public Runtime and real SQLite crash-window test verifies staged-file reconciliation and the no-redispatch gate together."
    )]
    async fn startup_reconciles_staged_file_before_blocking_unresolved_effect_dispatch() {
        let root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let queue_item = QueueItemId::new();
        let run = RunId::new();
        let attempt = AttemptId::new();
        let effect = EffectId::new();
        let tool_call = ToolCallId::new();
        let project_root = root.path().join("project");
        fs::create_dir_all(&project_root).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let runtime = test_runtime_with_tools(
            root.path(),
            Arc::new(ScriptedProvider {
                calls: Some(calls.clone()),
            }),
            vec![ToolRegistration::project_file_write(
                project,
                project_root.clone(),
            )],
        );
        runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "staged-startup-recovery".into(),
                root: Some(std::env::temp_dir()),
            })
            .await
            .unwrap();
        runtime
            .submit(RuntimeCommand::CreateTask {
                command_id: CommandId::new(),
                project,
                task,
                title: "staged startup recovery".into(),
                queue_item,
                owner: seat,
            })
            .await
            .unwrap();

        let now = Timestamp::from_utc(chrono::Utc::now());
        let holder = format!("f5b-startup-recovery:{run}");
        let lease = runtime
            .acquire_owner(
                seat,
                holder,
                Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS)),
            )
            .await
            .unwrap();
        let route_source = SourceRevision::new(
            ProjectRelativePath::new("route.toml").unwrap(),
            ContentHash::sha256(b"scripted route"),
        );
        let context = RunContext::new(
            run,
            task,
            Scope::new(project, None, None).unwrap(),
            lease.fence,
            vec![route_source.clone()],
        );
        let route_snapshot = AttemptRouteSnapshot {
            provider: "scripted".into(),
            route: "scripted-route".into(),
            model: "test-model".into(),
            source_revision: route_source,
            credential_ref: None,
        };
        let project_root_for_store = project_root.clone();
        runtime
            .store_call(move |store| {
                store.begin_run(CommandId::new(), context)?;
                store.start_attempt(CommandId::new(), run, attempt, route_snapshot, lease.fence)?;
                store.record_effect_intent(
                    CommandId::new(),
                    run,
                    attempt,
                    effect,
                    tool_call,
                    "project.write_file",
                    ContentHash::sha256(b"write arguments"),
                    lease.fence,
                )?;
                store.mark_effect_dispatched(CommandId::new(), effect, lease.fence)?;
                store.prepare_staged_write(
                    CommandId::new(),
                    project_root_for_store,
                    project,
                    run,
                    ProjectRelativePath::new("recovered.txt")
                        .map_err(|_| StoreError::InvalidStagedWritePath)?,
                    None,
                    b"recovered durable write",
                    lease.fence,
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let result = runtime
            .submit(generate_command(
                CommandId::new(),
                RunId::new(),
                AttemptId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "must not dispatch over unresolved startup state",
                Some(32),
            ))
            .await;
        assert!(matches!(
            result,
            Err(RuntimeError::StartupReconciliationRequired)
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            fs::read(project_root.join("recovered.txt")).unwrap(),
            b"recovered durable write"
        );
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    #[allow(
        clippy::too_many_lines,
        reason = "This public Runtime journey checks durable wake backoff, human-control gating, concurrent claim exclusion, and delivery as one acceptance flow."
    )]
    async fn public_wake_backoff_is_durable_and_human_control_gates_claim() {
        let root = tempfile::tempdir().unwrap();
        let runtime = test_runtime(root.path());
        let project = ProjectId::new();
        let task = TaskId::new();
        let source = SeatId::new();
        let target = SeatId::new();
        let source_item = QueueItemId::new();
        let successor_item = QueueItemId::new();
        runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "wake-fixture".into(),
                root: Some(std::env::temp_dir()),
            })
            .await
            .unwrap();
        runtime
            .submit(RuntimeCommand::CreateTask {
                command_id: CommandId::new(),
                project,
                task,
                title: "wake target".into(),
                queue_item: source_item,
                owner: source,
            })
            .await
            .unwrap();
        let now = Timestamp::from_utc(chrono::Utc::now());
        let source_expiry =
            Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS));
        let source_holder = "f5b-wake-source".to_owned();
        let source_lease = runtime
            .acquire_owner(source, source_holder, source_expiry)
            .await
            .unwrap();
        runtime
            .store_call(move |store| {
                store.handoff(
                    CommandId::new(),
                    task,
                    source_item,
                    successor_item,
                    source,
                    target,
                    source_lease.fence,
                )
            })
            .await
            .unwrap();

        let now = Timestamp::from_utc(chrono::Utc::now());
        let target_expiry = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(1_200));
        let target_holder = "f5b-wake-target".to_owned();
        let target_lease = runtime
            .acquire_owner(target, target_holder.clone(), target_expiry)
            .await
            .unwrap();
        let wake = runtime.pending_wakes_due(project, now, 16).await.unwrap()[0].clone();
        let backoff = WakeBackoffPolicy {
            base_delay: chrono::Duration::seconds(5),
            max_delay: chrono::Duration::seconds(30),
            max_attempts: 3,
        };
        let retry_command = CommandId::new();
        let retry_at = match runtime
            .defer_wake_failure(
                retry_command,
                wake.clone(),
                WakeFailure::Transient,
                now,
                backoff,
            )
            .await
            .unwrap()
        {
            WakeRetryDecision::RetryAt(retry_at) => retry_at,
            WakeRetryDecision::Stop => panic!("first transient failure should be retried"),
        };
        let due = runtime
            .pending_wakes_due(project, retry_at, 16)
            .await
            .unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].attempts, 1);
        assert_eq!(due[0].revision, 1);
        assert_eq!(due[0].last_failure, Some(WakeFailure::Transient));

        let control_expiry = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(600));
        runtime
            .set_human_control_lease(
                CommandId::new(),
                project,
                target,
                0,
                Some(HumanControlLease {
                    project,
                    seat: target,
                    generation: target_lease.fence.generation,
                    control_revision: 1,
                    expires_at: control_expiry,
                }),
            )
            .await
            .unwrap();
        let claim_time = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(400));
        let claim_expiry = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(700));
        let claim_command = CommandId::new();
        assert!(matches!(
            runtime
                .claim_wake(
                    claim_command,
                    project,
                    wake.id,
                    "f5b-wake-delivery".into(),
                    claim_time,
                    claim_expiry,
                )
                .await,
            Err(RuntimeError::Store(StoreError::HumanControlActive))
        ));
        runtime
            .set_human_control_lease(CommandId::new(), project, target, 1, None)
            .await
            .unwrap();
        runtime
            .release_owner(target_lease.fence, target_holder)
            .await
            .unwrap();
        let (first_claim, second_claim) = tokio::join!(
            runtime.claim_wake(
                claim_command,
                project,
                wake.id,
                "f5b-wake-delivery-a".into(),
                claim_time,
                claim_expiry,
            ),
            runtime.claim_wake(
                CommandId::new(),
                project,
                wake.id,
                "f5b-wake-delivery-b".into(),
                claim_time,
                claim_expiry,
            ),
        );
        let claims = [first_claim, second_claim];
        let successful_claims = claims.iter().filter(|result| result.is_ok()).count();
        assert_eq!(
            successful_claims, 1,
            "one wake must have one occupant; results: {claims:?}"
        );
        assert!(claims.iter().any(|result| matches!(
            result,
            Err(RuntimeError::Store(StoreError::WakeAlreadyClaimed))
        )));
        runtime.mark_wake_delivered(wake.id).await.unwrap();
        assert_eq!(
            runtime
                .pending_wakes_due(project, claim_time, 16)
                .await
                .unwrap()
                .len(),
            0
        );
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn exhausted_wake_stop_survives_runtime_reopen_and_is_excluded_from_due_work() {
        let root = tempfile::tempdir().unwrap();
        let fixture = make_wake_idle_fixture(root.path()).await;
        let stop_command = CommandId::new();
        let decision = fixture
            .runtime
            .defer_wake_failure(
                stop_command,
                fixture.wake.clone(),
                WakeFailure::Transient,
                fixture.now,
                WakeBackoffPolicy {
                    base_delay: chrono::Duration::seconds(5),
                    max_delay: chrono::Duration::seconds(30),
                    max_attempts: 1,
                },
            )
            .await
            .unwrap();
        assert_eq!(decision, WakeRetryDecision::Stop);
        let history = fixture
            .runtime
            .wake_history(fixture.project, 16)
            .await
            .unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].state, WakeState::Stopped);
        assert_eq!(
            history[0].stop_reason,
            Some(WakeStopReason::AttemptsExhausted)
        );
        assert_eq!(
            fixture
                .runtime
                .pending_wakes_due(fixture.project, fixture.now, 16)
                .await
                .unwrap()
                .len(),
            0
        );

        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        drop(fixture.runtime);

        let reopened = test_runtime(root.path());
        assert_eq!(
            reopened
                .pending_wakes_due(fixture.project, fixture.now, 16)
                .await
                .unwrap()
                .len(),
            0
        );
        let reopened_history = reopened.wake_history(fixture.project, 16).await.unwrap();
        assert_eq!(reopened_history, history);
        reopened.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    struct WakeIdleFixture {
        runtime: Runtime,
        project: ProjectId,
        target: SeatId,
        fence: OwnerFence,
        wake: WakeIntent,
        now: Timestamp,
        last_activity: Timestamp,
        source_revision: SourceRevision,
        policy: IdlePolicy,
    }

    async fn make_wake_idle_fixture(root: &Path) -> WakeIdleFixture {
        let runtime = test_runtime(root);
        let project = ProjectId::new();
        let task = TaskId::new();
        let source = SeatId::new();
        let target = SeatId::new();
        let source_item = QueueItemId::new();
        let successor_item = QueueItemId::new();
        runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "wake-idle-fixture".into(),
                root: Some(std::env::temp_dir()),
            })
            .await
            .unwrap();
        runtime
            .submit(RuntimeCommand::CreateTask {
                command_id: CommandId::new(),
                project,
                task,
                title: "wake idle target".into(),
                queue_item: source_item,
                owner: source,
            })
            .await
            .unwrap();

        let now = Timestamp::from_utc(chrono::Utc::now());
        let source_lease = runtime
            .acquire_owner(
                source,
                "wake-idle-source".into(),
                Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(1_200)),
            )
            .await
            .unwrap();
        runtime
            .store_call(move |store| {
                store.handoff(
                    CommandId::new(),
                    task,
                    source_item,
                    successor_item,
                    source,
                    target,
                    source_lease.fence,
                )
            })
            .await
            .unwrap();
        let target_lease = runtime
            .acquire_owner(
                target,
                "wake-idle-target".into(),
                Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(1_200)),
            )
            .await
            .unwrap();
        let target_fence = target_lease.fence;
        runtime
            .store_call(move |store| {
                store.close_queue_item(
                    CommandId::new(),
                    task,
                    successor_item,
                    target,
                    QueueItemCloseReason::Completed,
                    target_fence,
                )
            })
            .await
            .unwrap();

        let wake = runtime.pending_wakes_due(project, now, 16).await.unwrap()[0].clone();
        let source_revision = SourceRevision::new(
            ProjectRelativePath::new("seat.toml").unwrap(),
            ContentHash::sha256(b"wake idle policy"),
        );
        let last_activity = Timestamp::from_utc(now.as_utc() - chrono::Duration::minutes(1));
        let policy = IdlePolicy {
            enabled: true,
            idle_after: chrono::Duration::seconds(10),
        };
        WakeIdleFixture {
            runtime,
            project,
            target,
            fence: target_lease.fence,
            wake,
            now,
            last_activity,
            source_revision,
            policy,
        }
    }

    #[tokio::test]
    async fn due_wake_blocks_idle_but_future_backoff_does_not() {
        let root = tempfile::tempdir().unwrap();
        let fixture = make_wake_idle_fixture(root.path()).await;
        assert_eq!(
            fixture
                .runtime
                .reconcile_seat_idle(
                    CommandId::new(),
                    fixture.project,
                    fixture.target,
                    fixture.fence,
                    fixture.source_revision.clone(),
                    fixture.now,
                    Some(fixture.last_activity),
                    fixture.policy,
                    100,
                )
                .await
                .unwrap(),
            IdleDecision::Awake,
            "a due wake must block dormancy"
        );

        let retry_at = match fixture
            .runtime
            .defer_wake_failure(
                CommandId::new(),
                fixture.wake,
                WakeFailure::Transient,
                fixture.now,
                WakeBackoffPolicy {
                    base_delay: chrono::Duration::seconds(5),
                    max_delay: chrono::Duration::seconds(30),
                    max_attempts: 3,
                },
            )
            .await
            .unwrap()
        {
            WakeRetryDecision::RetryAt(retry_at) => retry_at,
            WakeRetryDecision::Stop => panic!("first transient failure should be retried"),
        };
        assert_eq!(
            fixture
                .runtime
                .pending_wakes_due(fixture.project, fixture.now, 16)
                .await
                .unwrap()
                .len(),
            0
        );
        assert_eq!(
            fixture
                .runtime
                .reconcile_seat_idle(
                    CommandId::new(),
                    fixture.project,
                    fixture.target,
                    fixture.fence,
                    fixture.source_revision.clone(),
                    fixture.now,
                    Some(fixture.last_activity),
                    fixture.policy,
                    100,
                )
                .await
                .unwrap(),
            IdleDecision::Dormant,
            "a future-backoff wake must not block dormancy"
        );
        assert_eq!(
            fixture
                .runtime
                .pending_wakes_due(fixture.project, retry_at, 16)
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            fixture
                .runtime
                .reconcile_seat_idle(
                    CommandId::new(),
                    fixture.project,
                    fixture.target,
                    fixture.fence,
                    fixture.source_revision,
                    retry_at,
                    Some(fixture.last_activity),
                    fixture.policy,
                    100,
                )
                .await
                .unwrap(),
            IdleDecision::Awake,
            "a retry due at its boundary must block dormancy again"
        );
        fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[allow(clippy::too_many_arguments)]
    fn generate_command(
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: Scope,
        owner: SeatId,
        message_id: MessageId,
        message: &str,
        max_output_tokens: Option<u32>,
    ) -> RuntimeCommand {
        RuntimeCommand::Generate {
            command_id,
            run,
            attempt,
            task,
            scope,
            owner,
            route: RouteId::from("scripted-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"route"),
            ),
            messages: vec![Message::new(
                message_id,
                Role::User,
                vec![ContentBlock::Text {
                    text: message.to_owned(),
                }],
            )],
            effort: None,
            max_output_tokens,
        }
    }

    fn assert_cancelled_event_order(
        events: &[hull_core::EventEnvelope],
        run: RunId,
        attempt: AttemptId,
    ) {
        let run_cancel_index = events
            .iter()
            .position(|event| {
                matches!(
                    event.event,
                    hull_core::DomainEvent::RunTransitioned {
                        run: event_run,
                        state: RunState::Cancelled,
                        ..
                    } if event_run == run
                )
            })
            .expect("atomic cancellation records a cancelled run");
        let attempt_cancel_index = events
            .iter()
            .position(|event| {
                matches!(
                    event.event,
                    hull_core::DomainEvent::AttemptTransitioned {
                        run: event_run,
                        attempt: event_attempt,
                        state: AttemptState::Cancelled,
                    } if event_run == run && event_attempt == attempt
                )
            })
            .expect("atomic cancellation records its active attempt");
        let usage_index = events
            .iter()
            .position(|event| {
                matches!(
                    event.event,
                    hull_core::DomainEvent::UsageRecorded { ref usage, .. }
                        if usage.run == run && usage.status == UsageStatus::Unknown
                )
            })
            .expect("cancelled generation records unknown usage");
        assert!(run_cancel_index < attempt_cancel_index);
        assert!(attempt_cancel_index < usage_index);
        assert!(!events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::TranscriptCommitted { run: event_run, .. } if event_run == run
        )));
    }

    #[tokio::test]
    async fn public_facade_persists_generation_usage_and_transcript_and_replays_cursor() {
        let root = tempfile::tempdir().unwrap();
        let runtime = test_runtime(root.path());
        let mut output = runtime.subscribe_provisional();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let scope = Scope::new(project, None, None).unwrap();
        let source = SourceRevision::new(
            ProjectRelativePath::new("route.toml").unwrap(),
            ContentHash::sha256(b"route"),
        );
        let first = runtime
            .submit(RuntimeCommand::Generate {
                command_id: CommandId::new(),
                run: RunId::new(),
                attempt: AttemptId::new(),
                task,
                scope,
                owner: seat,
                route: RouteId::from("scripted-route"),
                route_source: source,
                messages: vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "question".into(),
                    }],
                )],
                effort: None,
                max_output_tokens: Some(32),
            })
            .await
            .unwrap();
        assert!(first.last_cursor.is_some());
        let mut provisional = Vec::new();
        while let Ok(item) = output.try_recv() {
            provisional.push(item);
        }
        assert_eq!(
            provisional
                .iter()
                .map(|event| event.text.as_str())
                .collect::<String>(),
            "durable answer"
        );
        let snapshot = runtime.snapshot(project).await.unwrap();
        assert_eq!(snapshot.tasks.len(), 1);
        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap();
        assert!(events.events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::RunTransitioned {
                state: RunState::Completed,
                ..
            }
        )));
        assert!(
            events
                .events
                .iter()
                .any(|event| matches!(event.event, hull_core::DomainEvent::UsageRecorded { .. }))
        );
        assert_eq!(first.first_cursor, first.last_cursor);
        assert!(first.last_cursor.unwrap() < events.next_cursor);
        let after_last = runtime
            .events_after(project, events.next_cursor)
            .await
            .unwrap();
        assert_eq!(after_last.events.len(), 0);
        assert_eq!(after_last.next_cursor, events.next_cursor);
        let report = runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        assert_eq!(report.still_running, 0);
    }

    #[tokio::test]
    #[allow(
        clippy::too_many_lines,
        reason = "This public-path acceptance test asserts ordering across provider, broker, Store and transcript."
    )]
    async fn public_tool_proposal_is_committed_executed_and_returned_before_next_generation() {
        let root = tempfile::tempdir().unwrap();
        let provider_calls = Arc::new(AtomicUsize::new(0));
        let tool_calls = Arc::new(AtomicUsize::new(0));
        let saw_tool_result = Arc::new(AtomicBool::new(false));
        let schema_value = serde_json::json!({
            "type": "object",
            "properties": {"text": {"type": "string"}},
            "required": ["text"],
            "additionalProperties": false
        });
        let schema = ToolSchema {
            name: "echo".into(),
            version: 1,
            schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
            schema: schema_value,
        };
        let tool = ToolRegistration::new(Arc::new(EchoTool {
            schema,
            calls: tool_calls.clone(),
        }));
        let runtime = test_runtime_with_tools(
            root.path(),
            Arc::new(ToolLoopProvider {
                calls: provider_calls.clone(),
                saw_tool_result: saw_tool_result.clone(),
            }),
            vec![tool],
        );
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        let attempt = AttemptId::new();
        let command_id = CommandId::new();
        let message_id = MessageId::new();
        let scope = Scope::new(project, None, None).unwrap();
        create_project_and_task(&runtime, project, seat, task).await;
        let receipt = runtime
            .submit(generate_command(
                command_id,
                run,
                attempt,
                task,
                scope.clone(),
                seat,
                message_id,
                "echo hello",
                Some(64),
            ))
            .await
            .unwrap();

        assert!(receipt.last_cursor.is_some());
        assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
        assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
        assert!(saw_tool_result.load(Ordering::SeqCst));

        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap()
            .events;
        let proposal_commit = events
            .iter()
            .position(|event| {
                matches!(
                    event.event,
                    hull_core::DomainEvent::TranscriptCommitted {
                        run: event_run,
                        sequence: 1,
                        ..
                    } if event_run == run
                )
            })
            .unwrap();
        let effect_intent = events
            .iter()
            .position(|event| {
                matches!(
                    event.event,
                    hull_core::DomainEvent::EffectIntent { run: event_run, .. }
                        if event_run == run
                )
            })
            .unwrap();
        let effect_settled = events
            .iter()
            .position(|event| matches!(event.event, hull_core::DomainEvent::EffectSettled { .. }))
            .unwrap();
        let result_commit = events
            .iter()
            .position(|event| {
                matches!(
                    event.event,
                    hull_core::DomainEvent::TranscriptCommitted {
                        run: event_run,
                        sequence: 2,
                        ..
                    } if event_run == run
                )
            })
            .unwrap();
        assert!(proposal_commit < effect_intent);
        assert!(effect_intent < effect_settled);
        assert!(effect_settled < result_commit);

        let records = runtime
            .inner
            .store
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .transcripts_for_run(run)
            .unwrap();
        assert_eq!(records.len(), 4);
        let system_prompt: Message = serde_json::from_slice(
            &fs::read(
                root.path()
                    .join("artifacts")
                    .join(records[0].artifact.path.as_str()),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(system_prompt.role(), Role::System);
        let proposal: Message = serde_json::from_slice(
            &fs::read(
                root.path()
                    .join("artifacts")
                    .join(records[1].artifact.path.as_str()),
            )
            .unwrap(),
        )
        .unwrap();
        let persisted_call = proposal
            .content()
            .iter()
            .find_map(|block| match block {
                ContentBlock::ToolCall(call) => Some(call),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            persisted_call.provider_call_id().unwrap().as_str(),
            "provider-call-1"
        );
        let result: Message = serde_json::from_slice(
            &fs::read(
                root.path()
                    .join("artifacts")
                    .join(records[2].artifact.path.as_str()),
            )
            .unwrap(),
        )
        .unwrap();
        let persisted_result = result
            .content()
            .iter()
            .find_map(|block| match block {
                ContentBlock::ToolResult(result) => Some(result),
                _ => None,
            })
            .unwrap();
        assert_eq!(persisted_result.call_id(), persisted_call.id());
        assert_eq!(receipt.last_cursor, receipt.first_cursor);

        let replay = runtime
            .submit(generate_command(
                command_id,
                run,
                attempt,
                task,
                scope.clone(),
                seat,
                message_id,
                "echo hello",
                Some(64),
            ))
            .await
            .unwrap();
        assert_eq!(replay, receipt);
        assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
        assert_eq!(tool_calls.load(Ordering::SeqCst), 1);

        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        drop(runtime);
        let reopened = Runtime::new(
            Store::open(root.path().join("store.sqlite")).unwrap(),
            root.path().join("artifacts"),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        let replay_after_reopen = reopened
            .submit(generate_command(
                command_id,
                run,
                attempt,
                task,
                scope,
                seat,
                message_id,
                "echo hello",
                Some(64),
            ))
            .await
            .unwrap();
        assert_eq!(replay_after_reopen, receipt);
        assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
        assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
        reopened.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    #[allow(
        clippy::too_many_lines,
        reason = "This public-path acceptance test checks staged filesystem writes and durable event ordering end to end."
    )]
    async fn public_project_write_uses_staged_store_protocol_and_returns_before_next_turn() {
        let root = tempfile::tempdir().unwrap();
        let project_root = root.path().join("project");
        fs::create_dir_all(&project_root).unwrap();
        let provider_calls = Arc::new(AtomicUsize::new(0));
        let saw_result = Arc::new(AtomicBool::new(false));
        let project = ProjectId::new();
        let runtime = test_runtime_with_tools(
            root.path(),
            Arc::new(ConfigurableToolProvider {
                calls: provider_calls.clone(),
                saw_tool_result: saw_result.clone(),
                arguments: serde_json::json!({
                    "path": "notes/output.txt",
                    "content": "durable file",
                    "expected_hash": null
                }),
                fragment:
                    r#"{"path":"notes/output.txt","content":"durable file","expected_hash":null}"#
                        .into(),
            }),
            vec![ToolRegistration::project_file_write(
                project,
                project_root.clone(),
            )],
        );
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        runtime
            .submit(generate_command(
                CommandId::new(),
                run,
                AttemptId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "write notes/output.txt",
                Some(64),
            ))
            .await
            .unwrap();

        assert_eq!(
            fs::read_to_string(project_root.join("notes/output.txt")).unwrap(),
            "durable file"
        );
        assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
        assert!(saw_result.load(Ordering::SeqCst));
        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap()
            .events;
        let proposal = events
            .iter()
            .position(|envelope| {
                matches!(
                    envelope.event,
                    hull_core::DomainEvent::TranscriptCommitted { run: event_run, sequence: 1, .. }
                        if event_run == run
                )
            })
            .unwrap();
        let effect_intent = events
            .iter()
            .position(|envelope| {
                matches!(
                    envelope.event,
                    hull_core::DomainEvent::EffectIntent { run: event_run, .. }
                        if event_run == run
                )
            })
            .unwrap();
        let file_intent = events
            .iter()
            .position(|envelope| {
                matches!(
                    envelope.event,
                    hull_core::DomainEvent::FileWriteIntent { .. }
                )
            })
            .unwrap();
        let file_settled = events
            .iter()
            .position(|envelope| {
                matches!(
                    envelope.event,
                    hull_core::DomainEvent::FileWriteSettled {
                        status: hull_core::FileWriteStatus::Installed,
                        ..
                    }
                )
            })
            .unwrap();
        let effect_settled = events
            .iter()
            .position(|envelope| {
                matches!(envelope.event, hull_core::DomainEvent::EffectSettled { .. })
            })
            .unwrap();
        let result = events
            .iter()
            .position(|envelope| {
                matches!(
                    envelope.event,
                    hull_core::DomainEvent::TranscriptCommitted { run: event_run, sequence: 2, .. }
                        if event_run == run
                )
            })
            .unwrap();
        assert!(proposal < effect_intent);
        assert!(effect_intent < file_intent);
        assert!(file_intent < file_settled);
        assert!(file_settled < effect_settled);
        assert!(effect_settled < result);
    }

    #[tokio::test]
    async fn public_project_read_returns_bounded_project_content_to_next_turn() {
        let root = tempfile::tempdir().unwrap();
        let project_root = root.path().join("project");
        fs::create_dir_all(project_root.join("docs")).unwrap();
        fs::write(project_root.join("docs/readme.txt"), "project content").unwrap();
        let provider_calls = Arc::new(AtomicUsize::new(0));
        let saw_result = Arc::new(AtomicBool::new(false));
        let project = ProjectId::new();
        let runtime = test_runtime_with_tools(
            root.path(),
            Arc::new(ConfigurableToolProvider {
                calls: provider_calls.clone(),
                saw_tool_result: saw_result.clone(),
                arguments: serde_json::json!({"path": "docs/readme.txt"}),
                fragment: r#"{"path":"docs/readme.txt"}"#.into(),
            }),
            vec![ToolRegistration::project_file_read(project, project_root)],
        );
        let seat = SeatId::new();
        let task = TaskId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        runtime
            .submit(generate_command(
                CommandId::new(),
                RunId::new(),
                AttemptId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "read docs/readme.txt",
                Some(32),
            ))
            .await
            .unwrap();
        assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
        assert!(saw_result.load(Ordering::SeqCst));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn public_bounded_process_uses_fixed_command_and_returns_bounded_output() {
        let root = tempfile::tempdir().unwrap();
        let provider_calls = Arc::new(AtomicUsize::new(0));
        let saw_result = Arc::new(AtomicBool::new(false));
        let project = ProjectId::new();
        let registration = ToolRegistration::bounded_process(
            project,
            root.path(),
            "stdin_echo",
            "/bin/cat",
            Vec::new(),
            ProcessLimits {
                timeout: std::time::Duration::from_secs(2),
                max_input_bytes: 128,
                max_output_bytes: 256,
            },
        )
        .unwrap();
        let runtime = test_runtime_with_tools(
            root.path(),
            Arc::new(ConfigurableToolProvider {
                calls: provider_calls.clone(),
                saw_tool_result: saw_result.clone(),
                arguments: serde_json::json!({"input": "hello from stdin"}),
                fragment: r#"{"input":"hello from stdin"}"#.into(),
            }),
            vec![registration],
        );
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        runtime
            .submit(generate_command(
                CommandId::new(),
                run,
                AttemptId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "run the authorized command",
                Some(64),
            ))
            .await
            .unwrap();
        assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
        assert!(saw_result.load(Ordering::SeqCst));
        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap()
            .events;
        assert!(events.iter().any(|envelope| matches!(
            &envelope.event,
            hull_core::DomainEvent::EffectSettled {
                outcome: ToolOutcome::Success { content },
                ..
            } if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text.contains("hello from stdin")))
        )));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn project_shell_resolves_path_and_allows_commands_over_forty_seconds() {
        let data_dir = tempfile::tempdir().unwrap();
        let project_root = data_dir.path().join("workspace");
        fs::create_dir_all(&project_root).unwrap();
        let provider_calls = Arc::new(AtomicUsize::new(0));
        let saw_result = Arc::new(AtomicBool::new(false));
        let project = ProjectId::new();
        let runtime = test_runtime_with_tools(
            data_dir.path(),
            Arc::new(ConfigurableToolProvider {
                calls: provider_calls.clone(),
                saw_tool_result: saw_result.clone(),
                arguments: serde_json::json!({
                    "command": "sleep 41 && command -v sh > shell-path-proof.txt && printf 'ran in project' > shell-proof.txt && pwd"
                }),
                fragment: r#"{"command":"sleep 41 && command -v sh > shell-path-proof.txt && printf 'ran in project' > shell-proof.txt && pwd"}"#
                    .into(),
            }),
            vec![ToolRegistration::project_shell()],
        );
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "shell fixture".into(),
                root: Some(project_root.clone()),
            })
            .await
            .unwrap();
        runtime
            .submit(RuntimeCommand::CreateTask {
                command_id: CommandId::new(),
                project,
                task,
                title: "run a project command".into(),
                queue_item: QueueItemId::new(),
                owner: seat,
            })
            .await
            .unwrap();

        runtime
            .submit(generate_command(
                CommandId::new(),
                run,
                AttemptId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "Run this command in the project",
                Some(64),
            ))
            .await
            .unwrap();

        assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
        assert!(saw_result.load(Ordering::SeqCst));
        assert_eq!(
            fs::read_to_string(project_root.join("shell-proof.txt")).unwrap(),
            "ran in project"
        );
        assert_eq!(
            fs::read_to_string(project_root.join("shell-path-proof.txt"))
                .unwrap()
                .trim_end(),
            "/bin/sh"
        );
        let transcript = runtime.load_transcript_history(run).await.unwrap();
        assert!(transcript.iter().any(|message| {
            message.role() == Role::System
                && message.content().iter().any(|block| {
                    matches!(block, ContentBlock::Text { text } if text == DEFAULT_SEAT_SYSTEM_PROMPT)
                })
        }));
    }

    #[test]
    fn project_shell_environment_keeps_login_values_and_drops_secrets() {
        let environment = project_shell_environment([
            (
                OsString::from("PATH"),
                OsString::from("/custom/bin:/usr/bin"),
            ),
            (OsString::from("HOME"), OsString::from("/home/test")),
            (OsString::from("USER"), OsString::from("test")),
            (OsString::from("SHELL"), OsString::from("/bin/sh")),
            (OsString::from("LANG"), OsString::from("en_US.UTF-8")),
            (OsString::from("TERM"), OsString::from("xterm")),
            (OsString::from("TMPDIR"), OsString::from("/tmp")),
            (
                OsString::from("AWS_SECRET_ACCESS_KEY"),
                OsString::from("must-not-pass"),
            ),
            (
                OsString::from("OPENAI_API_KEY"),
                OsString::from("must-not-pass"),
            ),
            (
                OsString::from("UNRELATED_SETTING"),
                OsString::from("must-not-pass"),
            ),
        ]);
        let environment: HashMap<_, _> = environment.into_iter().collect();

        assert_eq!(environment.len(), 7);
        assert_eq!(
            environment.get(std::ffi::OsStr::new("HOME")),
            Some(&OsString::from("/home/test"))
        );
        assert_eq!(
            environment.get(std::ffi::OsStr::new("USER")),
            Some(&OsString::from("test"))
        );
        let path = environment.get(std::ffi::OsStr::new("PATH")).unwrap();
        let path_entries = std::env::split_paths(path).collect::<Vec<_>>();
        assert_eq!(path_entries[0], PathBuf::from("/custom/bin"));
        for standard in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
            assert!(path_entries.contains(&PathBuf::from(standard)));
        }
        assert!(!environment.contains_key(std::ffi::OsStr::new("AWS_SECRET_ACCESS_KEY")));
        assert!(!environment.contains_key(std::ffi::OsStr::new("OPENAI_API_KEY")));
        assert!(!environment.contains_key(std::ffi::OsStr::new("UNRELATED_SETTING")));
    }

    #[test]
    fn project_shell_timeout_defaults_to_ten_minutes_and_accepts_a_longer_call_limit() {
        assert_eq!(
            project_shell_timeout_seconds(&serde_json::json!({"command": "true"})),
            Some(10 * 60)
        );
        assert_eq!(
            project_shell_timeout_seconds(
                &serde_json::json!({"command": "true", "timeout_seconds": 1800})
            ),
            Some(1800)
        );
        assert_eq!(
            project_shell_timeout_seconds(
                &serde_json::json!({"command": "true", "timeout_seconds": 0})
            ),
            None
        );
        assert_eq!(
            project_shell_timeout_seconds(
                &serde_json::json!({"command": "true", "timeout_seconds": -1})
            ),
            None
        );
    }

    #[test]
    fn default_seat_system_prompt_contains_the_never_without_asking_list() {
        assert_eq!(
            DEFAULT_SEAT_SYSTEM_PROMPT,
            "Never do any of these without asking the user first: spend money, send anything client-facing, do irreversible harm outside the project, or send data to providers or sources the user did not configure."
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn public_bounded_process_rejects_output_over_limit() {
        let root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let registration = ToolRegistration::bounded_process(
            project,
            root.path(),
            "fixed_output",
            "/usr/bin/printf",
            vec!["%s".into(), "x".repeat(256)],
            ProcessLimits {
                timeout: std::time::Duration::from_secs(2),
                max_input_bytes: 128,
                max_output_bytes: 128,
            },
        )
        .unwrap();
        let runtime = test_runtime_with_tools(
            root.path(),
            Arc::new(ConfigurableToolProvider {
                calls: Arc::new(AtomicUsize::new(0)),
                saw_tool_result: Arc::new(AtomicBool::new(false)),
                arguments: serde_json::json!({"input": "ignored by fixed command"}),
                fragment: r#"{"input":"ignored by fixed command"}"#.into(),
            }),
            vec![registration],
        );
        let seat = SeatId::new();
        let task = TaskId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let run = RunId::new();
        runtime
            .submit(generate_command(
                CommandId::new(),
                run,
                AttemptId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "run fixed output",
                Some(64),
            ))
            .await
            .unwrap();
        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap()
            .events;
        assert!(events.iter().any(|envelope| matches!(
            &envelope.event,
            hull_core::DomainEvent::EffectSettled {
                outcome: ToolOutcome::Error { code, .. },
                ..
            } if code == "process_output_limit"
        )));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn public_bounded_process_deadline_covers_pipes_held_by_detached_descendant() {
        let root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let child_pid = root.path().join("detached-child.pid");
        let _child_cleanup = DetachedChildCleanup(child_pid.clone());
        let script = "import os,sys,time\npid=os.fork()\nif pid==0:\n os.setsid()\n open(sys.argv[1],'w').write(str(os.getpid()))\n time.sleep(30)\n os._exit(0)\nos._exit(0)\n";
        let registration = ToolRegistration::bounded_process(
            project,
            root.path(),
            "detached_pipe_holder",
            "/usr/bin/python3",
            vec![
                "-c".into(),
                script.into(),
                child_pid.to_string_lossy().into_owned(),
            ],
            ProcessLimits {
                timeout: std::time::Duration::from_millis(200),
                max_input_bytes: 128,
                max_output_bytes: 128,
            },
        )
        .unwrap();
        let runtime = test_runtime_with_tools(
            root.path(),
            Arc::new(ConfigurableToolProvider {
                calls: Arc::new(AtomicUsize::new(0)),
                saw_tool_result: Arc::new(AtomicBool::new(false)),
                arguments: serde_json::json!({"input": "detached descendant"}),
                fragment: r#"{"input":"detached descendant"}"#.into(),
            }),
            vec![registration],
        );
        let seat = SeatId::new();
        let task = TaskId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let started = tokio::time::Instant::now();
        let result = runtime
            .submit(generate_command(
                CommandId::new(),
                RunId::new(),
                AttemptId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "run process with detached descendant",
                Some(64),
            ))
            .await;
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the configured process deadline must also bound output pipe draining"
        );
        assert!(matches!(result, Err(RuntimeError::EffectOutcomeUncertain)));
        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap()
            .events;
        assert!(events.iter().any(|envelope| matches!(
            envelope.event,
            hull_core::DomainEvent::EffectSettled {
                outcome: ToolOutcome::Unknown { .. },
                ..
            }
        )));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn public_bounded_process_timeout_is_uncertain_and_returns_promptly() {
        let root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let registration = ToolRegistration::bounded_process(
            project,
            root.path(),
            "bounded_sleep",
            "/bin/sleep",
            vec!["10".into()],
            ProcessLimits {
                timeout: std::time::Duration::from_millis(100),
                max_input_bytes: 128,
                max_output_bytes: 128,
            },
        )
        .unwrap();
        let runtime = test_runtime_with_tools(
            root.path(),
            Arc::new(ConfigurableToolProvider {
                calls: Arc::new(AtomicUsize::new(0)),
                saw_tool_result: Arc::new(AtomicBool::new(false)),
                arguments: serde_json::json!({"input": "bounded input"}),
                fragment: r#"{"input":"bounded input"}"#.into(),
            }),
            vec![registration],
        );
        let seat = SeatId::new();
        let task = TaskId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let run = RunId::new();
        let started = tokio::time::Instant::now();
        let result = runtime
            .submit(generate_command(
                CommandId::new(),
                run,
                AttemptId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "run bounded sleep",
                Some(64),
            ))
            .await;
        assert!(matches!(result, Err(RuntimeError::EffectOutcomeUncertain)));
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap()
            .events;
        assert!(events.iter().any(|envelope| matches!(
            envelope.event,
            hull_core::DomainEvent::EffectSettled {
                outcome: ToolOutcome::Unknown { .. },
                ..
            }
        )));
    }

    #[test]
    fn bounded_process_registration_rejects_unbounded_limits() {
        let root = tempfile::tempdir().unwrap();
        assert!(
            ToolRegistration::bounded_process(
                ProjectId::new(),
                root.path(),
                "bounded",
                "/bin/cat",
                Vec::new(),
                ProcessLimits {
                    timeout: std::time::Duration::from_secs(31),
                    max_input_bytes: 128,
                    max_output_bytes: 256,
                },
            )
            .is_err()
        );
    }

    #[test]
    fn unsupported_schema_keywords_are_rejected_at_registration() {
        let root = tempfile::tempdir().unwrap();
        let schema_value = serde_json::json!({
            "type": "object",
            "properties": {"text": {"type": "string", "pattern": "^[a-z]+$"}},
            "required": ["text"],
            "additionalProperties": false
        });
        let registration = ToolRegistration::new(Arc::new(EchoTool {
            schema: ToolSchema {
                name: "echo".into(),
                version: 1,
                schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
                schema: schema_value,
            },
            calls: Arc::new(AtomicUsize::new(0)),
        }));
        let result = Runtime::new_with_tools(
            Store::open(root.path().join("store.sqlite")).unwrap(),
            root.path().join("artifacts"),
            Vec::new(),
            Vec::new(),
            vec![registration],
        );
        assert!(matches!(result, Err(RuntimeError::InvalidToolRegistration)));
    }

    #[tokio::test]
    async fn traversal_project_write_is_rejected_before_any_effect_or_file_change() {
        let root = tempfile::tempdir().unwrap();
        let project_root = root.path().join("project");
        fs::create_dir_all(&project_root).unwrap();
        let provider_calls = Arc::new(AtomicUsize::new(0));
        let saw_result = Arc::new(AtomicBool::new(false));
        let project = ProjectId::new();
        let runtime = test_runtime_with_tools(
            root.path(),
            Arc::new(ConfigurableToolProvider {
                calls: provider_calls.clone(),
                saw_tool_result: saw_result,
                arguments: serde_json::json!({
                    "path": "../outside.txt",
                    "content": "must not escape",
                    "expected_hash": null
                }),
                fragment:
                    r#"{"path":"../outside.txt","content":"must not escape","expected_hash":null}"#
                        .into(),
            }),
            vec![ToolRegistration::project_file_write(
                project,
                project_root.clone(),
            )],
        );
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let result = runtime
            .submit(generate_command(
                CommandId::new(),
                run,
                AttemptId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "write outside",
                Some(64),
            ))
            .await;
        assert!(matches!(result, Err(RuntimeError::InvalidToolArguments)));
        assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
        assert!(!project_root.parent().unwrap().join("outside.txt").exists());
        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap()
            .events;
        assert!(!events.iter().any(|envelope| matches!(
            envelope.event,
            hull_core::DomainEvent::EffectIntent { run: event_run, .. } if event_run == run
        )));
    }

    #[tokio::test]
    async fn malformed_tool_argument_fragments_never_create_an_effect() {
        let root = tempfile::tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let tool_calls = Arc::new(AtomicUsize::new(0));
        let saw_result = Arc::new(AtomicBool::new(false));
        let project = ProjectId::new();
        let schema_value = serde_json::json!({
            "type": "object",
            "properties": {"text": {"type": "string"}},
            "required": ["text"],
            "additionalProperties": false
        });
        let runtime = test_runtime_with_tools(
            root.path(),
            Arc::new(ConfigurableToolProvider {
                calls: calls.clone(),
                saw_tool_result: saw_result,
                arguments: serde_json::json!({"text": "hello"}),
                fragment: "{".into(),
            }),
            vec![ToolRegistration::new(Arc::new(EchoTool {
                schema: ToolSchema {
                    name: "echo".into(),
                    version: 1,
                    schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
                    schema: schema_value,
                },
                calls: tool_calls.clone(),
            }))],
        );
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let result = runtime
            .submit(generate_command(
                CommandId::new(),
                run,
                AttemptId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "malformed tool arguments",
                Some(32),
            ))
            .await;
        assert!(matches!(
            result,
            Err(RuntimeError::Provider(ProviderError::Protocol))
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(tool_calls.load(Ordering::SeqCst), 0);
        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap()
            .events;
        assert!(!events.iter().any(|envelope| matches!(
            envelope.event,
            hull_core::DomainEvent::EffectIntent { run: event_run, .. } if event_run == run
        )));
    }

    #[tokio::test]
    async fn tool_schema_min_length_is_enforced_before_effect_intent() {
        let root = tempfile::tempdir().unwrap();
        let provider_calls = Arc::new(AtomicUsize::new(0));
        let tool_calls = Arc::new(AtomicUsize::new(0));
        let project = ProjectId::new();
        let schema_value = serde_json::json!({
            "type": "object",
            "properties": {"text": {"type": "string", "minLength": 3}},
            "required": ["text"],
            "additionalProperties": false
        });
        let runtime = test_runtime_with_tools(
            root.path(),
            Arc::new(ConfigurableToolProvider {
                calls: provider_calls.clone(),
                saw_tool_result: Arc::new(AtomicBool::new(false)),
                arguments: serde_json::json!({"text": ""}),
                fragment: r#"{"text":""}"#.into(),
            }),
            vec![ToolRegistration::new(Arc::new(EchoTool {
                schema: ToolSchema {
                    name: "echo".into(),
                    version: 1,
                    schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
                    schema: schema_value,
                },
                calls: tool_calls.clone(),
            }))],
        );
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let result = runtime
            .submit(generate_command(
                CommandId::new(),
                run,
                AttemptId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "invoke with invalid schema value",
                Some(32),
            ))
            .await;
        assert!(matches!(result, Err(RuntimeError::InvalidToolArguments)));
        assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
        assert_eq!(tool_calls.load(Ordering::SeqCst), 0);
        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap()
            .events;
        assert!(!events.iter().any(|envelope| matches!(
            envelope.event,
            hull_core::DomainEvent::EffectIntent { run: event_run, .. } if event_run == run
        )));
    }

    #[tokio::test]
    async fn duplicate_provider_call_ids_reject_the_complete_proposal_set_before_dispatch() {
        let root = tempfile::tempdir().unwrap();
        let provider_calls = Arc::new(AtomicUsize::new(0));
        let tool_calls = Arc::new(AtomicUsize::new(0));
        let project = ProjectId::new();
        let schema_value = serde_json::json!({
            "type": "object",
            "properties": {"text": {"type": "string"}},
            "required": ["text"],
            "additionalProperties": false
        });
        let runtime = test_runtime_with_tools(
            root.path(),
            Arc::new(DuplicateNativeIdProvider {
                calls: provider_calls.clone(),
            }),
            vec![ToolRegistration::new(Arc::new(EchoTool {
                schema: ToolSchema {
                    name: "echo".into(),
                    version: 1,
                    schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
                    schema: schema_value,
                },
                calls: tool_calls.clone(),
            }))],
        );
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let result = runtime
            .submit(generate_command(
                CommandId::new(),
                run,
                AttemptId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "ambiguous native IDs",
                Some(32),
            ))
            .await;
        assert!(matches!(
            result,
            Err(RuntimeError::Provider(ProviderError::Protocol))
        ));
        assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
        assert_eq!(tool_calls.load(Ordering::SeqCst), 0);
        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap()
            .events;
        assert!(!events.iter().any(|envelope| matches!(
            envelope.event,
            hull_core::DomainEvent::EffectIntent { run: event_run, .. } if event_run == run
        )));
    }

    #[tokio::test]
    async fn cancelled_tool_after_dispatch_is_persisted_as_uncertain() {
        let root = tempfile::tempdir().unwrap();
        let provider_calls = Arc::new(AtomicUsize::new(0));
        let saw_result = Arc::new(AtomicBool::new(false));
        let schema_value = serde_json::json!({
            "type": "object",
            "properties": {"text": {"type": "string"}},
            "required": ["text"],
            "additionalProperties": false
        });
        let project = ProjectId::new();
        let runtime = test_runtime_with_tools(
            root.path(),
            Arc::new(ConfigurableToolProvider {
                calls: provider_calls.clone(),
                saw_tool_result: saw_result,
                arguments: serde_json::json!({"text": "hello"}),
                fragment: r#"{"text":"hello"}"#.into(),
            }),
            vec![ToolRegistration::new(Arc::new(CancelledTool {
                schema: ToolSchema {
                    name: "echo".into(),
                    version: 1,
                    schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
                    schema: schema_value,
                },
            }))],
        );
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let result = runtime
            .submit(generate_command(
                CommandId::new(),
                run,
                AttemptId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "invoke tool",
                Some(32),
            ))
            .await;
        assert!(matches!(result, Err(RuntimeError::EffectOutcomeUncertain)));
        assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap()
            .events;
        assert!(events.iter().any(|envelope| matches!(
            envelope.event,
            hull_core::DomainEvent::EffectSettled {
                outcome: ToolOutcome::Unknown { .. },
                ..
            }
        )));
        assert!(events.iter().any(|envelope| matches!(
            envelope.event,
            hull_core::DomainEvent::RunTransitioned {
                run: event_run,
                state: RunState::Uncertain,
            } if event_run == run
        )));
    }

    #[tokio::test]
    async fn failed_start_attempt_is_terminalized_releases_owner_and_keeps_seat() {
        let root = tempfile::tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let runtime = test_runtime_with(
            root.path(),
            Arc::new(ScriptedProvider {
                calls: Some(calls.clone()),
            }),
        );
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: "Builder".into(),
                role: "assistant".into(),
            })
            .await
            .unwrap();
        let scope = Scope::new(project, None, None).unwrap();
        let failed_run = RunId::new();
        let failed_attempt = AttemptId::new();
        let holder = format!("hull-runtime:{failed_run}");
        let source = SourceRevision::new(
            ProjectRelativePath::new("route.toml").unwrap(),
            ContentHash::sha256(b"route"),
        );
        let expires_at = Timestamp::from_utc(
            chrono::Utc::now() + chrono::Duration::seconds(OWNER_LEASE_SECONDS),
        );
        let admission = runtime
            .store_call(move |store| {
                store.admit_generate(
                    CommandId::new(),
                    &GeneratePayloadHashV1(ContentHash::sha256(b"admitted-generate")),
                    failed_run,
                    failed_attempt,
                    task,
                    &scope,
                    vec![source],
                    seat,
                    &holder,
                    expires_at,
                )
            })
            .await;
        let admission = admission.unwrap();
        assert!(admission.newly_admitted);

        runtime
            .cleanup_failed_attempt_admission(
                project,
                failed_run,
                failed_attempt,
                admission.context.owner,
                format!("hull-runtime:{failed_run}"),
            )
            .await
            .unwrap();

        let after_failure = runtime.seat_view_snapshot(project, 10).await.unwrap();
        assert_eq!(
            after_failure.seats.len(),
            1,
            "failed start admission keeps the project's native seat"
        );

        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap()
            .events;
        assert!(events.iter().any(|envelope| matches!(
            envelope.event,
            hull_core::DomainEvent::RunTransitioned {
                run,
                state: RunState::Failed,
            } if run == failed_run
        )));

        runtime
            .submit(generate_command(
                CommandId::new(),
                RunId::new(),
                AttemptId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "following run",
                Some(16),
            ))
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn public_generate_replay_returns_original_receipt_without_lease_leak() {
        let root = tempfile::tempdir().unwrap();
        let provider_calls = Arc::new(AtomicUsize::new(0));
        let runtime = test_runtime_with(
            root.path(),
            Arc::new(ScriptedProvider {
                calls: Some(provider_calls.clone()),
            }),
        );
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        let attempt = AttemptId::new();
        let command_id = CommandId::new();
        let message_id = MessageId::new();
        let scope = Scope::new(project, None, None).unwrap();
        create_project_and_task(&runtime, project, seat, task).await;

        let first = runtime
            .submit(generate_command(
                command_id,
                run,
                attempt,
                task,
                scope.clone(),
                seat,
                message_id,
                "same request",
                Some(32),
            ))
            .await
            .unwrap();
        let cursor_after_first = runtime.snapshot(project).await.unwrap().cursor;
        assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        drop(runtime);

        // Reopening the same SQLite database proves replay state is durable, not an in-memory cache.
        let runtime = Runtime::new(
            Store::open(root.path().join("store.sqlite")).unwrap(),
            root.path().join("artifacts"),
            vec![],
            vec![],
        )
        .unwrap();
        let replay = runtime
            .submit(generate_command(
                command_id,
                run,
                attempt,
                task,
                scope.clone(),
                seat,
                message_id,
                "same request",
                Some(32),
            ))
            .await
            .unwrap();
        assert_eq!(replay, first);
        assert_eq!(
            runtime.snapshot(project).await.unwrap().cursor,
            cursor_after_first
        );
        assert_eq!(provider_calls.load(Ordering::SeqCst), 1);

        let changed_payload = runtime
            .submit(generate_command(
                command_id,
                run,
                attempt,
                task,
                scope.clone(),
                seat,
                message_id,
                "changed request",
                Some(32),
            ))
            .await;
        assert!(matches!(
            changed_payload,
            Err(RuntimeError::Store(StoreError::CommandPayloadConflict))
        ));
        assert_eq!(
            runtime.snapshot(project).await.unwrap().cursor,
            cursor_after_first
        );
        assert_eq!(provider_calls.load(Ordering::SeqCst), 1);

        let changed_limit = runtime
            .submit(generate_command(
                command_id,
                run,
                attempt,
                task,
                scope.clone(),
                seat,
                message_id,
                "same request",
                Some(33),
            ))
            .await;
        assert!(matches!(
            changed_limit,
            Err(RuntimeError::Store(StoreError::CommandPayloadConflict))
        ));
        assert_eq!(
            runtime.snapshot(project).await.unwrap().cursor,
            cursor_after_first
        );
        assert_eq!(provider_calls.load(Ordering::SeqCst), 1);

        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        drop(runtime);
        let runtime = test_runtime_with(
            root.path(),
            Arc::new(ScriptedProvider {
                calls: Some(provider_calls.clone()),
            }),
        );
        let next = runtime
            .submit(generate_command(
                CommandId::new(),
                RunId::new(),
                AttemptId::new(),
                task,
                scope,
                seat,
                MessageId::new(),
                "next request",
                Some(32),
            ))
            .await;
        assert!(next.is_ok(), "subsequent run failed after replay: {next:?}");
        assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        drop(runtime);
    }

    #[tokio::test]
    async fn public_cancel_persists_cancelled_run_and_unknown_usage() {
        let root = tempfile::tempdir().unwrap();
        let started = Arc::new(Notify::new());
        let runtime = test_runtime_with(
            root.path(),
            Arc::new(HangingProvider {
                started: started.clone(),
            }),
        );
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        let attempt = AttemptId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let generation = {
            let runtime = runtime.clone();
            tokio::spawn(async move {
                runtime
                    .submit(RuntimeCommand::Generate {
                        command_id: CommandId::new(),
                        run,
                        attempt,
                        task,
                        scope: Scope::new(project, None, None).unwrap(),
                        owner: seat,
                        route: RouteId::from("scripted-route"),
                        route_source: SourceRevision::new(
                            ProjectRelativePath::new("route.toml").unwrap(),
                            ContentHash::sha256(b"route"),
                        ),
                        messages: Vec::new(),
                        effort: None,
                        max_output_tokens: Some(16),
                    })
                    .await
            })
        };
        started.notified().await;
        runtime
            .submit(RuntimeCommand::Cancel {
                command_id: CommandId::new(),
                run,
            })
            .await
            .unwrap();
        let generation_result = generation.await.unwrap();
        assert!(
            matches!(
                generation_result,
                Err(RuntimeError::Provider(ProviderError::Cancelled))
            ),
            "generation result: {generation_result:?}"
        );
        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap();
        assert_cancelled_event_order(&events.events, run, attempt);
        assert_eq!(
            runtime
                .shutdown(ShutdownMode::Drain)
                .await
                .unwrap()
                .still_running,
            0
        );
    }

    #[tokio::test]
    async fn provider_failure_is_persisted_without_a_transcript() {
        let root = tempfile::tempdir().unwrap();
        let runtime = test_runtime_with(root.path(), Arc::new(FailingProvider));
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let result = runtime
            .submit(RuntimeCommand::Generate {
                command_id: CommandId::new(),
                run,
                attempt: AttemptId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                owner: seat,
                route: RouteId::from("scripted-route"),
                route_source: SourceRevision::new(
                    ProjectRelativePath::new("route.toml").unwrap(),
                    ContentHash::sha256(b"route"),
                ),
                messages: Vec::new(),
                effort: None,
                max_output_tokens: Some(16),
            })
            .await;
        assert!(matches!(
            result,
            Err(RuntimeError::Provider(ProviderError::Transient))
        ));
        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap();
        assert!(events.events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::RunTransitioned {
                run: event_run,
                state: RunState::Failed,
                ..
            } if event_run == run
        )));
        assert!(events.events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::UsageRecorded { ref usage, .. }
                if usage.run == run && usage.status == UsageStatus::Unknown
        )));
        assert!(!events.events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::TranscriptCommitted { run: event_run, .. } if event_run == run
        )));
    }

    #[tokio::test]
    async fn replay_of_failed_generate_surfaces_the_persisted_failure() {
        let root = tempfile::tempdir().unwrap();
        let runtime = test_runtime_with(root.path(), Arc::new(FailingProvider));
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        let attempt = AttemptId::new();
        let command_id = CommandId::new();
        let message_id = MessageId::new();
        let scope = Scope::new(project, None, None).unwrap();
        create_project_and_task(&runtime, project, seat, task).await;

        let command = || {
            generate_command(
                command_id,
                run,
                attempt,
                task,
                scope.clone(),
                seat,
                message_id,
                "retry must not hide failure",
                Some(16),
            )
        };

        assert!(matches!(
            runtime.submit(command()).await,
            Err(RuntimeError::Provider(ProviderError::Transient))
        ));
        assert!(matches!(
            runtime.submit(command()).await,
            Err(RuntimeError::PreviousRunFailed)
        ));
    }

    #[tokio::test]
    async fn incomplete_provider_event_preserves_reported_usage_without_transcript() {
        let root = tempfile::tempdir().unwrap();
        let runtime = test_runtime_with(root.path(), Arc::new(IncompleteProvider));
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let result = runtime
            .submit(RuntimeCommand::Generate {
                command_id: CommandId::new(),
                run,
                attempt: AttemptId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                owner: seat,
                route: RouteId::from("scripted-route"),
                route_source: SourceRevision::new(
                    ProjectRelativePath::new("route.toml").unwrap(),
                    ContentHash::sha256(b"route"),
                ),
                messages: Vec::new(),
                effort: None,
                max_output_tokens: Some(16),
            })
            .await;
        assert!(matches!(
            result,
            Err(RuntimeError::Provider(ProviderError::Protocol))
        ));
        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap();
        assert!(events.events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::RunTransitioned {
                run: event_run,
                state: RunState::Failed,
                ..
            } if event_run == run
        )));
        assert!(events.events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::UsageRecorded { ref usage, .. }
                if usage.run == run
                    && usage.status == UsageStatus::ProviderReported
                    && usage.tokens.is_some_and(|tokens| {
                        tokens.input == 7 && tokens.output == 3
                    })
        )));
        assert!(!events.events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::TranscriptCommitted { run: event_run, .. } if event_run == run
        )));
    }

    #[tokio::test]
    async fn unconfigured_route_is_rejected_before_durable_run_creation() {
        let root = tempfile::tempdir().unwrap();
        let runtime = test_runtime(root.path());
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let before = runtime.snapshot(project).await.unwrap().cursor;
        let result = runtime
            .submit(RuntimeCommand::Generate {
                command_id: CommandId::new(),
                run: RunId::new(),
                attempt: AttemptId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                owner: seat,
                route: RouteId::from("not-configured"),
                route_source: SourceRevision::new(
                    ProjectRelativePath::new("route.toml").unwrap(),
                    ContentHash::sha256(b"route"),
                ),
                messages: Vec::new(),
                effort: None,
                max_output_tokens: Some(16),
            })
            .await;
        assert!(matches!(result, Err(RuntimeError::UnknownRoute)));
        let after = runtime.snapshot(project).await.unwrap().cursor;
        assert_eq!(after, before);
    }

    #[tokio::test]
    async fn drain_shutdown_waits_for_active_provider_generation() {
        let root = tempfile::tempdir().unwrap();
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let runtime = test_runtime_with(
            root.path(),
            Arc::new(GatedProvider {
                started: started.clone(),
                release: release.clone(),
            }),
        );
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let generation = {
            let runtime = runtime.clone();
            tokio::spawn(async move {
                runtime
                    .submit(RuntimeCommand::Generate {
                        command_id: CommandId::new(),
                        run: RunId::new(),
                        attempt: AttemptId::new(),
                        task,
                        scope: Scope::new(project, None, None).unwrap(),
                        owner: seat,
                        route: RouteId::from("scripted-route"),
                        route_source: SourceRevision::new(
                            ProjectRelativePath::new("route.toml").unwrap(),
                            ContentHash::sha256(b"route"),
                        ),
                        messages: Vec::new(),
                        effort: None,
                        max_output_tokens: Some(16),
                    })
                    .await
            })
        };
        started.notified().await;
        let shutdown = {
            let runtime = runtime.clone();
            tokio::spawn(async move { runtime.shutdown(ShutdownMode::Drain).await })
        };
        tokio::task::yield_now().await;
        assert!(!shutdown.is_finished());
        release.notify_one();
        assert!(generation.await.unwrap().is_ok());
        let report = shutdown.await.unwrap().unwrap();
        assert_eq!(report.still_running, 0);
    }

    #[tokio::test]
    async fn cancel_active_shutdown_waits_for_cancelled_provider_generation() {
        let root = tempfile::tempdir().unwrap();
        let started = Arc::new(Notify::new());
        let runtime = test_runtime_with(
            root.path(),
            Arc::new(HangingProvider {
                started: started.clone(),
            }),
        );
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        create_project_and_task(&runtime, project, seat, task).await;
        let generation = {
            let runtime = runtime.clone();
            tokio::spawn(async move {
                runtime
                    .submit(generate_command(
                        CommandId::new(),
                        RunId::new(),
                        AttemptId::new(),
                        task,
                        Scope::new(project, None, None).unwrap(),
                        seat,
                        MessageId::new(),
                        "cancel on shutdown",
                        Some(16),
                    ))
                    .await
            })
        };
        started.notified().await;

        let report = runtime.shutdown(ShutdownMode::CancelActive).await.unwrap();
        assert_eq!(report.cancelled, 1);
        assert_eq!(report.still_running, 0);
        assert!(matches!(
            generation.await.unwrap(),
            Err(RuntimeError::Provider(ProviderError::Cancelled))
        ));
    }

    #[tokio::test]
    async fn shutdown_waits_for_in_flight_store_worker_before_returning() {
        let root = tempfile::tempdir().unwrap();
        let runtime = test_runtime(root.path());
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let worker = {
            let runtime = runtime.clone();
            tokio::spawn(async move {
                runtime
                    .store_call(move |_store| {
                        let _ = started_tx.send(());
                        release_rx.recv().unwrap();
                        Ok(())
                    })
                    .await
            })
        };
        started_rx.await.expect("blocking Store worker started");

        let shutdown = {
            let runtime = runtime.clone();
            tokio::spawn(async move { runtime.shutdown(ShutdownMode::Drain).await })
        };
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while !runtime.inner.shutting_down.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("shutdown begins accepting no further operations");
        tokio::task::yield_now().await;
        let shutdown_returned_early = shutdown.is_finished();
        release_tx.send(()).unwrap();
        worker.await.unwrap().unwrap();
        shutdown.await.unwrap().unwrap();
        assert!(
            !shutdown_returned_early,
            "shutdown returned while a Store worker still held a Store clone"
        );
        assert!(matches!(
            runtime.snapshot(ProjectId::new()).await,
            Err(RuntimeError::ShuttingDown)
        ));

        let reopened = Store::open(root.path().join("store.sqlite")).unwrap();
        drop(runtime);
        drop(reopened);
    }

    #[tokio::test]
    #[allow(
        clippy::too_many_lines,
        reason = "This stress test repeats the complete public Runtime generate/shutdown/reopen path."
    )]
    async fn runtime_shutdown_reopens_coordinator_after_two_hundred_runs() {
        let root = tempfile::tempdir().unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let provider_calls = Arc::new(AtomicUsize::new(0));

        for iteration in 0..200 {
            let runtime = test_runtime_with(
                root.path(),
                Arc::new(ScriptedProvider {
                    calls: Some(provider_calls.clone()),
                }),
            );
            if iteration == 0 {
                create_project_and_task(&runtime, project, seat, task).await;
            }
            runtime
                .submit(generate_command(
                    CommandId::new(),
                    RunId::new(),
                    AttemptId::new(),
                    task,
                    Scope::new(project, None, None).unwrap(),
                    seat,
                    MessageId::new(),
                    "stress coordinator shutdown",
                    Some(8),
                ))
                .await
                .unwrap();
            runtime.shutdown(ShutdownMode::Drain).await.unwrap();
            drop(runtime);
            drop(Store::open(root.path().join("store.sqlite")).unwrap());
        }

        assert_eq!(provider_calls.load(Ordering::SeqCst), 200);
    }

    #[tokio::test]
    #[allow(
        clippy::too_many_lines,
        reason = "This public Runtime journey verifies scoped work routing, blocked state, durable evidence, acceptance, and replay ordering."
    )]
    async fn public_work_facade_routes_completes_and_accepts_with_replay_before_file_read() {
        use hull_core::{Actor, MissionId, SliceId};
        use hull_store::{CreateMissionInput, CreateSliceInput, CreateWorkInput};

        let root = tempfile::tempdir().unwrap();
        let runtime = test_runtime(root.path());
        let project = ProjectId::new();
        let first_seat = SeatId::new();
        let second_seat = SeatId::new();
        let task = TaskId::new();
        let mission = MissionId::new();
        let slice = SliceId::new();
        runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "workflow-facade".into(),
                root: Some(std::env::temp_dir()),
            })
            .await
            .unwrap();
        for seat in [first_seat, second_seat] {
            runtime
                .submit(RuntimeCommand::CreateSeat {
                    command_id: CommandId::new(),
                    project,
                    seat,
                    name: "workflow-owner".into(),
                    role: "worker".into(),
                })
                .await
                .unwrap();
        }
        runtime
            .submit(RuntimeCommand::CreateMission {
                input: CreateMissionInput {
                    command_id: CommandId::new(),
                    project,
                    mission,
                    name: "slice-mission".into(),
                },
            })
            .await
            .unwrap();
        runtime
            .submit(RuntimeCommand::CreateSlice {
                input: CreateSliceInput {
                    command_id: CommandId::new(),
                    parent: Scope::new(project, Some(mission), None).unwrap(),
                    slice,
                    name: "implementation".into(),
                },
            })
            .await
            .unwrap();
        let scope = Scope::new(project, Some(mission), Some(slice)).unwrap();
        let first_obligation = QueueItemId::new();
        runtime
            .submit(RuntimeCommand::CreateWork {
                input: CreateWorkInput {
                    command_id: CommandId::new(),
                    task,
                    scope: scope.clone(),
                    title: "Implement a workflow".into(),
                    outcome: "A durable, reviewable result".into(),
                    done_condition: "Evidence is attached and accepted".into(),
                    first_obligation,
                    owner: first_seat,
                    source_revision: None,
                },
            })
            .await
            .unwrap();

        let first_holder = "workflow-first-owner".to_owned();
        let first_owner = runtime
            .acquire_owner(
                first_seat,
                first_holder.clone(),
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            )
            .await
            .unwrap();
        let successor = QueueItemId::new();
        runtime
            .submit(RuntimeCommand::HandoffWork {
                command_id: CommandId::new(),
                task,
                source: first_obligation,
                successor,
                from_owner: first_seat,
                to_owner: second_seat,
                fence: first_owner.fence,
            })
            .await
            .unwrap();
        runtime
            .release_owner(first_owner.fence, first_holder)
            .await
            .unwrap();
        let second_holder = "workflow-second-owner".to_owned();
        let second_owner = runtime
            .acquire_owner(
                second_seat,
                second_holder.clone(),
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
            )
            .await
            .unwrap();
        let before_block = runtime.work_snapshot(project, task, 32).await.unwrap();
        assert_eq!(before_block.scope, scope);
        assert_eq!(before_block.obligations.len(), 2);
        let active = before_block
            .obligations
            .iter()
            .find(|obligation| obligation.id == successor)
            .unwrap();
        assert_eq!(active.owner, second_seat);
        assert_eq!(active.state, hull_store::QueueItemState::Pending);
        runtime
            .submit(RuntimeCommand::SetObligationBlocked {
                command_id: CommandId::new(),
                task,
                item: successor,
                expected_queue_version: active.queue_version,
                fence: second_owner.fence,
                reason: Some("waiting on review input".into()),
            })
            .await
            .unwrap();
        let blocked = runtime.work_snapshot(project, task, 32).await.unwrap();
        let active = blocked
            .obligations
            .iter()
            .find(|obligation| obligation.id == successor)
            .unwrap();
        assert_eq!(
            active.blocked_reason.as_deref(),
            Some("waiting on review input")
        );
        runtime
            .submit(RuntimeCommand::SetObligationBlocked {
                command_id: CommandId::new(),
                task,
                item: successor,
                expected_queue_version: active.queue_version,
                fence: second_owner.fence,
                reason: None,
            })
            .await
            .unwrap();

        let artifact_bytes = b"accepted workflow evidence";
        let artifact = ArtifactRef {
            path: ProjectRelativePath::new(format!("{project}/work/result.txt")).unwrap(),
            content_hash: ContentHash::sha256(artifact_bytes),
            media_type: Some("text/plain".into()),
        };
        let artifact_path = root.path().join("artifacts").join(artifact.path.as_str());
        fs::create_dir_all(artifact_path.parent().unwrap()).unwrap();
        fs::write(&artifact_path, artifact_bytes).unwrap();
        let complete_id = CommandId::new();
        let complete_command = || RuntimeCommand::CompleteWorkWithEvidence {
            command_id: complete_id,
            project,
            task,
            item: successor,
            expected_work_revision: 1,
            fence: second_owner.fence,
            evidence: vec![artifact.clone()],
        };
        let receipt = runtime.submit(complete_command()).await.unwrap();
        fs::remove_file(&artifact_path).unwrap();
        assert_eq!(runtime.submit(complete_command()).await.unwrap(), receipt);

        let completed = runtime.work_snapshot(project, task, 32).await.unwrap();
        assert_eq!(completed.revision, 2);
        assert_eq!(completed.evidence.len(), 1);
        assert_eq!(
            completed
                .obligations
                .iter()
                .find(|obligation| obligation.id == successor)
                .unwrap()
                .state,
            hull_store::QueueItemState::Completed
        );
        runtime
            .release_owner(second_owner.fence, second_holder)
            .await
            .unwrap();
        assert!(matches!(
            runtime
                .submit(RuntimeCommand::AcceptWork {
                    command_id: CommandId::new(),
                    task,
                    actor: Actor::Seat(second_seat),
                    expected_work_revision: completed.revision,
                    evidence: vec![artifact.clone()],
                })
                .await,
            Err(RuntimeError::Store(StoreError::WrongOwner))
        ));
        runtime
            .submit(RuntimeCommand::AcceptWork {
                command_id: CommandId::new(),
                task,
                actor: Actor::User,
                expected_work_revision: completed.revision,
                evidence: vec![artifact],
            })
            .await
            .unwrap();
        assert!(
            runtime
                .work_snapshot(project, task, 32)
                .await
                .unwrap()
                .acceptance
                .is_some()
        );
    }

    #[tokio::test]
    async fn scheduled_routine_admission_replays_the_same_work_after_advancing_its_due_projection()
    {
        use hull_core::{
            MissedRunPolicy, PinnedRoutineWork, Recurrence, RoutineDefinition, RoutineId,
            RoutineRevision,
        };

        let root = tempfile::tempdir().unwrap();
        let runtime = test_runtime(root.path());
        let project = ProjectId::new();
        let seat = SeatId::new();
        runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "scheduled-routine".into(),
                root: Some(std::env::temp_dir()),
            })
            .await
            .unwrap();
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: "routine-target".into(),
                role: "worker".into(),
            })
            .await
            .unwrap();

        let authored = runtime
            .author_routine_input(project, "Reply with hi.".into())
            .await
            .unwrap();
        let now = Timestamp::now();
        let routine = RoutineId::new();
        runtime
            .create_routine(CreateRoutineInput {
                command_id: CommandId::new(),
                scheduled_at: now,
                definition: RoutineDefinition {
                    id: routine,
                    revision: RoutineRevision::FIRST,
                    scope: Scope::new(project, None, None).unwrap(),
                    target: seat,
                    work: PinnedRoutineWork {
                        outcome: "Reply with hi".into(),
                        done_condition: "A short reply is recorded".into(),
                        payload: authored.payload,
                        source_revision: authored.source_revision,
                    },
                    recurrence: Recurrence::OneOff { at: now },
                    enabled: true,
                    missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                    paused_ranges: Vec::new(),
                    next_due: None,
                },
            })
            .await
            .unwrap();

        let admission_time = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(1));
        let frozen = runtime
            .prepare_scheduled_occurrence(project, routine, admission_time)
            .await
            .unwrap()
            .expect("the one-off routine is due");
        let first = runtime
            .admit_scheduled_occurrence(project, frozen.clone())
            .await
            .unwrap();
        let replay = runtime
            .admit_scheduled_occurrence(project, frozen)
            .await
            .unwrap();

        assert!(first.newly_created);
        assert!(!replay.newly_created);
        assert_eq!(first.command_id, replay.command_id);
        assert_eq!(first.receipt, replay.receipt);
        assert_eq!(first.occurrence.id, replay.occurrence.id);
        assert!(first.occurrence.task.is_some());
        assert!(first.occurrence.wake.is_some());
        assert_eq!(
            runtime
                .routine(project, routine)
                .await
                .unwrap()
                .unwrap()
                .definition
                .next_due,
            None
        );
    }

    #[tokio::test]
    #[allow(
        clippy::too_many_lines,
        reason = "Exercises the Runtime timer, durable scheduled admission, and wake projection together."
    )]
    async fn scheduler_admits_a_due_routine_once_and_advances_its_projection() {
        use hull_core::{
            MissedRunPolicy, PinnedRoutineWork, Recurrence, RoutineDefinition, RoutineId,
            RoutineRevision,
        };
        use std::{future::Future, pin::Pin, time::Duration};

        struct FixedClock(Timestamp);

        impl SchedulerClock for FixedClock {
            fn now(&self) -> Timestamp {
                self.0
            }

            fn sleep_until<'a>(
                &'a self,
                _: Timestamp,
            ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
                Box::pin(std::future::pending())
            }
        }

        let root = tempfile::tempdir().unwrap();
        let runtime = test_runtime(root.path());
        let project = ProjectId::new();
        let seat = SeatId::new();
        runtime
            .submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: "scheduler-integration".into(),
                root: Some(std::env::temp_dir()),
            })
            .await
            .unwrap();
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: "scheduled-worker".into(),
                role: "worker".into(),
            })
            .await
            .unwrap();
        let now = Timestamp::now();
        let holder = "routine-scheduler-test-target".to_owned();
        let owner = runtime
            .acquire_owner(
                seat,
                holder.clone(),
                Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(20)),
            )
            .await
            .unwrap();
        let dormant = runtime
            .reconcile_seat_idle(
                CommandId::new(),
                project,
                seat,
                owner.fence,
                SourceRevision::new(
                    ProjectRelativePath::new("seat.toml").unwrap(),
                    ContentHash::sha256(b"routine target idle policy"),
                ),
                now,
                Some(Timestamp::from_utc(
                    now.as_utc() - chrono::Duration::minutes(1),
                )),
                crate::lifecycle::IdlePolicy {
                    enabled: true,
                    idle_after: chrono::Duration::seconds(10),
                },
                100,
            )
            .await
            .unwrap();
        assert_eq!(dormant, crate::lifecycle::IdleDecision::Dormant);
        runtime.release_owner(owner.fence, holder).await.unwrap();
        let now = Timestamp::now();

        let authored = runtime
            .author_routine_input(project, "Reply with hi.".into())
            .await
            .unwrap();

        let due = Timestamp::from_utc(now.as_utc() - chrono::Duration::seconds(1));
        let routine = RoutineId::new();
        runtime
            .create_routine(CreateRoutineInput {
                command_id: CommandId::new(),
                scheduled_at: now,
                definition: RoutineDefinition {
                    id: routine,
                    revision: RoutineRevision::FIRST,
                    scope: Scope::new(project, None, None).unwrap(),
                    target: seat,
                    work: PinnedRoutineWork {
                        outcome: "Reply with hi".into(),
                        done_condition: "A short reply is recorded".into(),
                        payload: authored.payload,
                        source_revision: authored.source_revision,
                    },
                    recurrence: Recurrence::OneOff { at: due },
                    enabled: true,
                    missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                    paused_ranges: Vec::new(),
                    next_due: None,
                },
            })
            .await
            .unwrap();

        let clock = Arc::new(FixedClock(now));
        runtime
            .start_routine_scheduler_with_clock(clock.clone())
            .unwrap();
        assert_eq!(runtime.scheduler_now().unwrap(), now);
        let admitted = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if runtime
                    .routine(project, routine)
                    .await
                    .unwrap()
                    .unwrap()
                    .definition
                    .next_due
                    .is_none()
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .is_ok();
        let wakes = runtime.pending_wakes_due(project, now, 10).await.unwrap();
        assert_eq!(wakes.len(), 1);
        let wake = wakes[0].clone();
        let dispatch = runtime
            .dispatch_wake(WakeDispatchInput {
                project,
                wake: wake.clone(),
                claim_command_id: CommandId::new(),
                generate_command_id: CommandId::new(),
                holder: "routine-scheduler-test".into(),
                now,
                expires_at: Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(5)),
                route: RouteId::from("scripted-route"),
                route_source: SourceRevision::new(
                    ProjectRelativePath::new("routes/test.toml").unwrap(),
                    ContentHash::sha256(b"scheduled routine test route"),
                ),
                effort: None,
                max_output_tokens: Some(16),
            })
            .await
            .unwrap();
        assert!(
            matches!(dispatch, WakeDispatchOutcome::Dispatched { wake: id, .. } if id == wake.id)
        );
        let events = runtime
            .events_after(project, EventCursor::ZERO)
            .await
            .unwrap();
        assert!(
            events.events.iter().any(|event| matches!(
                event.event,
                hull_core::DomainEvent::RunTransitioned {
                    state: RunState::Running,
                    ..
                }
            )),
            "scheduled wake must start a run for its task"
        );
        assert!(
            events.events.iter().any(|event| matches!(
                event.event,
                hull_core::DomainEvent::RunTransitioned {
                    state: RunState::Completed,
                    ..
                }
            )),
            "the scripted provider should complete the admitted scheduled run"
        );
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        assert!(
            admitted,
            "scheduler durably admitted the one-off occurrence"
        );
    }
}
