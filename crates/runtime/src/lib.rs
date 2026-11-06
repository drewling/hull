//! Headless Runtime facade for durable provider generation and brokered tools.
//!
//! The Store is synchronous. Every call is run on Tokio's blocking pool behind a bounded
//! semaphore so `SQLite` never blocks an async executor thread. Provider output is provisional
//! until its artifact and transcript reference are committed.

mod ask_user;
pub mod auth;
mod bounded_process;
pub mod cli;
mod command_submission;
pub mod commands;
mod context_compaction;
mod delegation;
pub mod diagnostics;
mod dispatch_certainty;
mod generation_activation;
mod generation_admission;
mod generation_commands;
mod generation_finalization;
mod generation_payload;
mod generation_setup;
mod hook_runtime;
mod hooks;
pub mod host_config;
mod host_conversation;
pub mod lifecycle;
mod loop_stop;
mod loop_stop_retry;
pub use loop_stop_retry::{InterruptedRunDecisionLink, RetryStoppedDecision};
mod manual_compaction;
mod mcp_session_counts;
mod portable_instruction_update;
mod presence;
mod project_active_work;
mod project_active_work_from_snapshot;
mod project_apply_patch;
mod project_definition;
mod project_edit;
mod project_events;
mod project_file_read;
mod project_lead;
mod project_list_dir;
mod project_list_events;
mod project_mcp_config;
mod project_mutation;
mod project_search;
mod project_shell;
mod project_undo;
pub mod prompt_context;
mod provider_connection;
mod provider_error_class;
mod provider_stream;
mod provider_tool_call;
mod provider_usage;
mod route_access;
mod routine_scheduler;
mod routine_scheduler_task;
mod routines;
mod runtime_builder;
mod runtime_command;
mod runtime_control;
mod runtime_error;
mod runtime_lifecycle;
mod runtime_read;
mod seat_credentials;
pub mod seat_model;
pub mod seat_usage;
mod seat_view;
mod seat_working_directory_tool;
mod shell;
mod skill_preparation;
mod skill_tool;
pub mod skills;
pub mod startup_env;
mod startup_reconciliation;
mod store_workers;
mod team_composition;
mod todo;
mod todo_nudge;
mod tool_activity;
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
pub use generation_activation::is_default_seat_system_message;
pub use hooks::session_start_context_display_copy;
pub use host_config::{
    ConfiguredRouteSummary, HostMcpConfigError, HostProviderConfigError, HostProviderRouteSettings,
    HostProviderRoutes, OAuthRouteProfile, OpenHostRuntime, OpenHostRuntimeError,
    ProviderRequestDefaults, configured_oauth_profiles, host_provider_routes_path,
    host_tool_registrations, initialize_host_provider_routes, load_host_provider_routes,
    open_host_runtime, open_project_free_host_runtime,
};
pub use host_conversation::{
    HostConversationStreamEvent, HostConversationStreamUpdate, HostConversationSubmission,
};
pub use hull_core::{
    AwayIntervalId, AwayPolicy, AwayPolicyRevision, BriefingPage, CommandId, EventCursor,
    LearningControls, ModelScope, ModelStateRevision, PodId, PresenceMode, SeatModelRoute,
    SeatModelSelection, SeatModelSelectionOutcome, SeatModelTarget, SetPresenceInput, UserModelId,
    WorkExecutionInputPin, WorkExecutionInputV1,
};
pub use hull_providers::{
    Capability, CapabilityAvailability, CapabilityRequirements, CredentialRef, Provider,
    ProviderError, ProviderEvent, ProviderFuture, ProviderId, ProviderRequest, ProviderStream,
    Route, RouteCapabilities, RouteId,
};
pub use project_active_work::{
    ActiveWorkSeatFreshness, ProjectActiveWorkItem, ProjectActiveWorkSnapshot,
};
pub use project_definition::{
    ProjectDefinitionError, ProjectFolderImport, ProjectFolderImportError,
};
pub use project_events::ProjectEventSubscription;
pub use project_list_events::ProjectListEventSubscription;
pub use project_undo::{ProjectUndoConflict, ProjectUndoResult};
pub use prompt_context::{
    PromptContextLayer, PromptContextOptions, PromptContextSnapshot, PromptLayerKind,
    TokenMeasurement,
};
pub use provider_connection::{
    ProviderConnectOutcome, ProviderConnectionError, ProviderConnectionOption,
    ProviderReconnectOutcome, ProviderRecoveryStatus, ProviderRouteSelectionOutcome,
};
pub use provider_usage::{ProviderUsageSnapshot, ProviderUsageWindow};
pub(crate) use provider_usage::{merge_usage, usage_counts_overflow};
pub use routine_scheduler_task::SchedulerClock;
pub use routines::AuthoredRoutineInput;
pub use routines::RoutineNextRunPreview;
pub use runtime_command::RuntimeCommand;
pub use runtime_error::{ContextSourceCause, RuntimeError};
pub(crate) use runtime_lifecycle::RuntimeOperationGuard;
pub use runtime_read::{ReviewLinkActivation, ReviewLinkUnavailableReason};
pub use seat_credentials::{
    SeatModelCredentialObservation, SeatModelCredentialRoute, SeatModelCredentialStatus,
    SeatModelCredentialUnknownReason,
};
pub use seat_model::{SeatModelRouteStatus, SeatModelSelectionView, SeatModelUnavailableReason};
pub use seat_view::{
    ControlLease, DeliverSeatMessageInput, EnsureNativeSeatForStart, SeatControlAcquisition,
    SeatMessageDelivery, SeatMessageExecution, SeatTranscriptRun, SubmitHeldDeliveryInput,
    TranscriptContentPage, TranscriptMessageBlock,
};
pub use tool_activity::{
    ToolActivityPhase, ToolActivitySnapshot, ToolActivitySubscription, ToolCallActivityEvent,
    ToolCallActivityOutcome, ToolCallActivityStage,
};
pub use user_model::{
    AnswerDecisionSubmission, BehaviorIngestionProgress, ManualAnswerLearningRegistration,
    ManualAnswerLearningStatus, RewriteUserModelInput, RewriteUserModelOutcome,
};
#[cfg(target_os = "macos")]
pub use voice::VoiceOperationError;
mod tools;
mod wake_runtime;

/// Maximum duration of a single voice capture.
///
/// Runtime derives the transcription frame budget from this value so capture
/// and transcription remain bounded by the same selected limit.
pub const MAX_VOICE_RECORDING_DURATION: std::time::Duration = std::time::Duration::from_secs(60);
pub use hull_store::{
    AdmitScheduledOccurrenceInput, AdmitScheduledOccurrenceOutcome, AdvanceDecisionRouteInput,
    AnswerDecisionInput, CancelDecisionInput, CommitReceipt, CorrectUserModelEvidenceInput,
    CreateDecisionInput, CreateMissionInput, CreatePodInput, CreateProjectLeadWorkInput,
    CreateRoutineInput, CreateSliceInput, CreateWorkInput, DecisionHistoryCursor,
    DecisionHistoryPage, DecisionInboxAfter, DecisionInboxCursor, DecisionInboxFilter,
    DecisionInboxPage, DecisionNotification, DecisionNotificationEligibility,
    DecisionNotificationKind, DecisionOutboxCursor, DecisionOutboxPage, DeleteRoutineInput,
    DueWakePage, EditRoutineInput, EnsureNativeSeatReceipt, EventPage, EvidenceEpisodePage,
    EvidencePageCursor, HeldDeliveryCursor, HeldDeliveryInput, HeldDeliveryPage,
    HostConversationDraft, HostConversationTurn, HostConversationTurnRecovery,
    HostConversationTurnState, MAX_DUE_WAKE_PAGE_SIZE, MAX_PROJECT_LIST_CHANGE_PAGE_SIZE,
    ModelSourcePage, ModelSourcePageCursor, PendingWorkObligations, PodRecord,
    ProjectActiveWorkCandidate, ProjectActiveWorkPage, ProjectLeadDesignation,
    ProjectLeadProvision, ProjectLeadState, ProjectListChangePage, ProjectListItem,
    ProjectListPage, ProjectListSnapshot, ProjectMissionSnapshot, ProjectRecord, ProjectRoster,
    QueueItemState, RemoveModelSourceInput, RenamePodInput, ReplaceSeatTodoPlanInput,
    RetireHeldDeliveryInput, RoutineLastRun, RoutineLastRunState, RoutineListItem, RoutineListPage,
    RoutineSchedulerPage, RunRoutineNowInput, RunRoutineNowOutcome, SeatModelSelectionReceipt,
    SeatRecord, SeatTurnLimit, SetRoutinePausedInput, SetSeatPodInput, Store, StoreError,
    UserModelSnapshot, WakeFailure, WakeIntent, WorkCancellationRecord, WorkSnapshot,
};
pub use lifecycle::{WakeBackoffPolicy, WakeRetryDecision, decide_wake_retry};
pub use manual_compaction::CompactContextInput;
pub use mcp_session_counts::{McpSessionCount, McpSessionId};
pub use tools::{
    McpRegistrationError, McpServerRegistration, McpTransportConfig, NativeSearchContext,
    ProcessLimits, RuntimeTool, ToolExecutionContext, ToolFailure, ToolFuture, ToolRegistration,
    ToolRegistrationError,
};
pub use wake_runtime::{WakeDispatchInput, WakeDispatchOutcome, WakeUnavailableReason};

#[cfg(test)]
use hull_core::QueueItemId;
#[cfg(test)]
use hull_core::Scope;
use hull_core::{
    Actor, ArtifactRef, AttemptId, AttemptRouteSnapshot, AttemptState, ContentBlock, ContentHash,
    DecisionId, EffectId, Message, MessageId, OwnerFence, ProjectId, Role, RunContext, RunId,
    RunState, SeatId, SourceRevision, TaskId, TerminalReason, Timestamp, TokenUsage, ToolCall,
    ToolCallId, ToolOutcome, ToolResult, UsageRecord, UsageRoute, UsageStatus, WakeId,
};
use hull_mcp::{McpError, McpSession, SessionKey};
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
use project_shell::{project_shell_timeout_seconds, validate_project_shell_arguments};
use skills::SkillRegistry;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
#[cfg(test)]
use std::{ffi::OsString, fs};
use tokio::{
    sync::{Mutex as AsyncMutex, Notify, broadcast, oneshot},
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
const LEGACY_SEAT_SYSTEM_PROMPT: &str = "Never do any of these without asking the user first: spend money, send anything client-facing, do irreversible harm outside the project, or send data to providers or sources the user did not configure.";
const DEFAULT_SEAT_SYSTEM_PROMPT: &str = "Avoid irreversible harm outside the project and think twice before anything that cannot be undone.";

fn is_route_fallback_error(error: &RuntimeError) -> bool {
    let RuntimeError::Provider(provider_error) = error else {
        return false;
    };
    matches!(
        provider_error.failure_kind(),
        hull_providers::FailureKind::RateLimited | hull_providers::FailureKind::Transient
    ) || matches!(provider_error, ProviderError::MaxTokens { .. })
}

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
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat: owner,
                name: "Shutdown fallback owner".into(),
                role: "implementer".into(),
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

        let mut generation = {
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
        tokio::select! {
            () = started.notified() => {}
            result = &mut generation => {
                panic!("generation ended before provider start: {result:?}");
            }
            () = tokio::time::sleep(std::time::Duration::from_secs(3)) => {
                generation.abort();
                let result = generation.await;
                panic!("provider did not start before timeout: {result:?}");
            }
        }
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

enum GenerateOutcome {
    Submitted(CommandReceipt),
    Held {
        record: Box<hull_core::HeldDeliveryRecord>,
        receipt: CommandReceipt,
    },
}

const MAX_DECISION_PROJECT_CONTEXT: usize = 10_000;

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
        if authorized_projects.is_empty()
            || authorized_projects.len() > MAX_DECISION_PROJECT_CONTEXT
        {
            return Err(RuntimeError::InvalidDecisionReadContext);
        }
        Ok(Self {
            authorized_projects,
        })
    }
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
    project: ProjectId,
    attempt: Option<AttemptId>,
    cancellation_committed: Arc<AtomicBool>,
    cancellation_receipt: Arc<Mutex<Option<CommandReceipt>>>,
    terminal_persisted: Arc<AtomicBool>,
    provider_stopped: Arc<AtomicBool>,
    provider_stopped_notify: Arc<Notify>,
    generation_finished: Arc<AtomicBool>,
    cancel_waiters: Arc<AtomicUsize>,
    finalization: Arc<AsyncMutex<()>>,
}

struct QueuedSeatMessage {
    input: DeliverSeatMessageInput,
    admission: hull_store::SeatMessageAdmissionInput,
    use_seat_model_selection: bool,
    started: oneshot::Sender<Result<QueuedSeatMessageStart, RuntimeError>>,
    completion: oneshot::Sender<Result<CommandReceipt, RuntimeError>>,
}

pub enum QueuedSeatMessageStart {
    Started(RunAdmitted),
    Held {
        record: Box<hull_core::HeldDeliveryRecord>,
        receipt: CommandReceipt,
    },
}

struct QueuedSeatMessages {
    messages: VecDeque<QueuedSeatMessage>,
    worker_running: bool,
    changed: Arc<Notify>,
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
    provider_stopped: Arc<AtomicBool>,
    provider_stopped_notify: Arc<Notify>,
    generation_finished: Arc<AtomicBool>,
    cancel_waiters: Arc<AtomicUsize>,
    finalization: Arc<AsyncMutex<()>>,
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
        self.provider_stopped.store(true, Ordering::Release);
        self.provider_stopped_notify.notify_waiters();
        self.generation_finished.store(true, Ordering::Release);
        let removed_key = if self.cancel_waiters.load(Ordering::Acquire) == 0 {
            self.inner.active.lock().ok().and_then(|mut active| {
                let same_run = active
                    .get(&self.run)
                    .is_some_and(|active| Arc::ptr_eq(&active.finalization, &self.finalization));
                same_run
                    .then(|| active.remove(&self.run))
                    .flatten()
                    .map(|active| (active.project, active.fence.seat))
            })
        } else {
            None
        };
        if let Some(key) = removed_key {
            self.inner.notify_queued_seat_messages(key);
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
    project_context_registration_gates: AsyncMutex<
        HashMap<ProjectId, std::sync::Weak<host_config::ProjectContextRegistrationGate>>,
    >,
    project_write_admission_gates: AsyncMutex<HashMap<ProjectId, std::sync::Weak<AsyncMutex<()>>>>,
    project_file_reads: Mutex<project_edit::ReadLedger>,
    mcp_sessions: Vec<Arc<McpSession>>,
    mcp_session_ids: Mutex<HashMap<SessionKey, mcp_session_counts::McpSessionId>>,
    store_workers: Arc<store_workers::StoreWorkerPool>,
    active: Mutex<HashMap<RunId, ActiveRun>>,
    queued_seat_messages: Mutex<HashMap<SeatControlKey, QueuedSeatMessages>>,
    runtime_epoch: CommandId,
    active_control: Mutex<HashMap<SeatControlKey, ActiveControlState>>,
    issued_control_leases: Mutex<HashMap<CommandId, crate::seat_view::ControlLease>>,
    seat_control_observations: Mutex<HashMap<SeatControlKey, SeatControlObservation>>,
    reservations: Mutex<HashSet<RunId>>,
    user_model_rewrites: Mutex<HashSet<(UserModelId, ProjectId)>>,
    provisional: broadcast::Sender<ProvisionalOutput>,
    admitted: broadcast::Sender<RunAdmitted>,
    host_conversation_provisional: broadcast::Sender<HostConversationStreamEvent>,
    tool_activity: Arc<tool_activity::ToolActivityRegistry>,
    shutting_down: AtomicBool,
    changed: tokio::sync::Notify,
    routine_scheduler_changed: Arc<tokio::sync::Notify>,
    routine_scheduler_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    routine_scheduler_clock: Mutex<Option<Arc<dyn SchedulerClock>>>,
    active_public_operations: AtomicUsize,
    admission_gate: Mutex<()>,
    shell_tasks: Arc<shell::ShellTasks>,
    #[cfg(target_os = "macos")]
    voice: voice::VoiceRuntime,
    #[cfg(test)]
    #[cfg(test)]
    wake_after_claim_hook: Mutex<Option<WakeAfterClaimHook>>,
    #[cfg(test)]
    cli_task_created_hook: Mutex<Option<CliTaskCreatedHook>>,
    #[cfg(test)]
    cancel_after_provider_stop_hook: Mutex<Option<RuntimeTestGate>>,
    #[cfg(test)]
    generation_after_provider_stop_hook: Mutex<Option<RuntimeTestGate>>,
}

impl RuntimeInner {
    fn notify_queued_seat_messages(&self, key: SeatControlKey) {
        if let Ok(queues) = self.queued_seat_messages.lock()
            && let Some(queue) = queues.get(&key)
        {
            queue.changed.notify_one();
        }
    }
}

#[cfg(test)]
type RuntimeTestGate = (
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
);

#[cfg(test)]
type WakeAfterClaimHook = Box<
    dyn FnOnce(ProjectId, hull_core::OwnerFence) -> futures_util::future::BoxFuture<'static, ()>
        + Send,
>;

#[cfg(test)]
type CliTaskCreatedHook = Box<dyn FnOnce(TaskId) + Send>;

#[derive(Clone, Default)]
pub(crate) struct RouteRegistry {
    pub(crate) routes: HashMap<RouteId, Route>,
    pub(crate) providers: HashMap<ProviderId, ProviderRegistration>,
    pub(crate) host_settings: Option<HostProviderRouteSettings>,
}

impl Runtime {
    /// Prepares an authoritative, redacted activity watch before a generation is submitted.
    ///
    /// The subscription begins Pending. It reports Active only while an authorized tool
    /// invocation is awaited, updates its attempt when route fallback changes attempts, and
    /// reaches Finished when the run generation exits. Dropping the subscription unregisters
    /// it. A duplicate live subscription for the same run is rejected.
    ///
    /// # Errors
    /// Returns [`RuntimeError::ToolActivityAlreadyObserved`] if this run already has an activity observer.
    pub fn prepare_tool_activity(
        &self,
        run: RunId,
        attempt: AttemptId,
    ) -> Result<ToolActivitySubscription, RuntimeError> {
        self.inner
            .tool_activity
            .prepare(run, attempt)
            .ok_or(RuntimeError::ToolActivityAlreadyObserved)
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
    operation: ProjectId,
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
            command @ (RuntimeCommand::CreateProject { .. }
            | RuntimeCommand::RenameProject { .. }
            | RuntimeCommand::ArchiveProject { .. }
            | RuntimeCommand::ReorderProject { .. }
            | RuntimeCommand::CreateSeat { .. }
            | RuntimeCommand::CreatePod(_)
            | RuntimeCommand::RenamePod(_)
            | RuntimeCommand::SetSeatPod(_)
            | RuntimeCommand::CreateTask { .. }
            | RuntimeCommand::CreateTaskWithInput { .. }
            | RuntimeCommand::SetWorkExecutionInput { .. }
            | RuntimeCommand::CreateDecision(_)
            | RuntimeCommand::AdvanceDecisionRoute(_)
            | RuntimeCommand::CancelDecision(_)) => self.submit_store_command(command).await,
            RuntimeCommand::AnswerDecision(input) => self
                .submit_answer_decision_inner(input)
                .await
                .map(|submission| submission.receipt),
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
        let project_root = roster.project.root;
        let user_root = user_root.map(Path::to_path_buf);
        tokio::task::spawn_blocking(move || {
            let skills = SkillRegistry::discover(project_root.as_deref(), user_root.as_deref());
            commands::CommandRegistry::discover(
                project_root.as_deref(),
                user_root.as_deref(),
                &skills,
            )
        })
        .await
        .map_err(RuntimeError::CommandDiscoveryWorkerFailedCause)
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
        let mut activation = match generation_activation::activate(self, input).await? {
            generation_activation::ActivationResult::Handled(outcome) => return Ok(outcome),
            generation_activation::ActivationResult::Started(activation) => *activation,
        };
        let prompt_messages =
            prompt_context::prepare_generation_instructions(self, &mut activation).await?;
        let generation_activation::GenerationActivation {
            _tool_activity,
            run,
            attempt,
            scope,
            owner,
            route_source,
            messages,
            max_output_tokens,
            effort,
            retry_interrupted,
            tool_dispatch,
            rewrite_pin,
            seat_message,
            has_tools,
            candidate_routes,
            admission_receipt,
            context,
            lease,
            mut transcript_history,
            prior_chat_history,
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
        } = activation;
        let operation_ref = scope.project();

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
                    operation_ref,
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
                operation_ref,
            )
            .await?;
            transcript_history.push(notice);
        }

        let mut prompt_veto = None;
        let mut pre_dispatch_error = None;
        if let Some(paths) = self.hook_paths_for_project(scope.project()) {
            let prompt = latest_user_prompt(&messages);
            if let Some(prompt) = prompt {
                match self
                    .run_user_prompt_submit_hooks(
                        paths,
                        &context,
                        attempt,
                        prior_transcript_sequence,
                        prompt,
                        cancellation.clone(),
                        operation_ref,
                    )
                    .await
                {
                    Ok((hook_messages, decision, next_sequence)) => {
                        prior_transcript_sequence = next_sequence;
                        transcript_history.extend(hook_messages);
                        if let Some(context_text) = decision.additional_context() {
                            let message = Message::new(
                                MessageId::new(),
                                Role::System,
                                vec![ContentBlock::Text {
                                    text: format!(
                                        "Context from UserPromptSubmit hooks:\n{context_text}"
                                    ),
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
                                operation_ref,
                            )
                            .await?;
                            transcript_history.push(message);
                        }
                        if let hooks::BeforeDispatchDecision::Veto { reason } = decision {
                            prompt_veto = Some(reason);
                        }
                    }
                    Err(error) => pre_dispatch_error = Some(error),
                }
            }
        }

        // This guard belongs to the user message, not an individual provider route. Keep it
        // outside the candidate loop so route fallback cannot reset repeated-failure counts.
        let mut tool_failure_loop = tool_failure_loop::ToolFailureLoop::default();
        let mut loop_stop_requested = false;
        let mut max_turns_stop_requested = false;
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
            let mut pre_dispatch_error = pre_dispatch_error.take();
            let project_lead_matches = if has_project_team_tools && pre_dispatch_error.is_none() {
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
            if pre_dispatch_error.is_none()
                && has_tools
                && !tool_schemas.iter().any(|schema| schema.name == "skill")
                && let Some(registration) = self.project_skill_registration(project).await
            {
                tool_schemas.push(registration.schema().clone());
            }
            tool_schemas.sort_by(|left, right| left.name.cmp(&right.name));
            let prior_history = context_compaction::covered_summary_projection(&prior_chat_history);
            let prior_hook_call_ids = hook_runtime::hook_audit_call_ids(&prior_history);
            let mut conversation = prompt_messages.clone();
            conversation.extend(
                prior_history
                    .iter()
                    .filter(|message| {
                        !hook_runtime::is_hook_audit_message(message, &prior_hook_call_ids)
                    })
                    .cloned(),
            );
            conversation.extend(messages.iter().cloned());
            let hook_call_ids = hook_runtime::hook_audit_call_ids(&transcript_history);
            let request_message_ids = messages.iter().map(Message::id).collect::<HashSet<_>>();
            let raw_projected_transcript = crate::transcript_artifacts::unique_messages_by_id(
                generation_activation::transcript_without_builtin_prompt(&transcript_history)
                    .into_iter()
                    .filter(|message| !request_message_ids.contains(&message.id()))
                    .collect(),
            );
            let projected_transcript =
                context_compaction::covered_summary_projection(&raw_projected_transcript)
                    .into_iter()
                    .filter(|message| !hook_runtime::is_hook_audit_message(message, &hook_call_ids))
                    .collect::<Vec<_>>();
            conversation.extend(projected_transcript.iter().cloned());
            let mut transcript_sequence = prior_transcript_sequence;
            let mut compaction_hooks = hook_runtime::AutomaticCompactionHooks::default();
            let configured_limit = if pre_dispatch_error.is_some() || seat_message.is_some() {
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
            let mut completed_work_landing = None;
            let mut generation_activity_started = false;
            let mut generation_tool_activity_started = false;
            let mut committed_turn = false;
            let mut stop_continuation_used = false;
            let mut awaiting_user_answer = false;
            let mut stopped_for_takeover = false;
            let mut todo_nudge_sent = false;
            let generation_result: Result<(), RuntimeError> = if let Some(error) =
                pre_dispatch_error.take()
            {
                Err(error)
            } else {
                async {
                conversation.insert(0, default_system_message.clone());
                let mut transcript_ids = projected_transcript
                    .iter()
                    .map(Message::id)
                    .collect::<Vec<_>>();
                transcript_ids.extend(prior_chat_history.iter().map(Message::id));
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
                let raw_hook_call_ids =
                    hook_runtime::hook_audit_call_ids(&raw_projected_transcript);
                let mut compaction_history = prior_chat_history.clone();
                compaction_history.extend(
                    raw_projected_transcript
                        .iter()
                        .filter(|message| {
                            message.role() != Role::System
                                || hook_runtime::is_hook_audit_message(
                                    message,
                                    &raw_hook_call_ids,
                                )
                        })
                        .cloned(),
                );
                let mut todo_nudge = None;
                if let Some(reason) = &prompt_veto {
                    final_text = format!("Prompt blocked by configured hook: {reason}");
                    return Ok(());
                }
                'generation_turns: loop {
                    let completed_landing = completed_work_landing.take();
                    let completed_work_landing_turn = completed_landing.is_some();
                    let call_kind = if completed_landing.is_some() {
                        turn_loop::CallKind::Landing
                    } else {
                        retry_call_kind
                            .take()
                            .unwrap_or_else(|| turn_loop.next_call())
                    };
                    if call_kind == turn_loop::CallKind::Stop {
                        provider_error = Some(RuntimeError::ToolRoundLimit);
                        break;
                    }
                    if call_kind == turn_loop::CallKind::ToolEnabled
                        && has_tools
                        && tool_dispatch != ToolDispatchMode::Disabled
                        && !todo_nudge_sent
                        && !cancellation.is_cancelled()
                    {
                        let nudge = self
                            .unfinished_todo_nudge(project, owner)
                            .await
                            .map_err(|error| {
                                RuntimeError::SavedPlanRefreshFailed(Box::new(error))
                            })?;
                        if !cancellation.is_cancelled()
                            && let Some(nudge) = nudge
                        {
                            conversation.push(nudge.clone());
                            todo_nudge = Some(nudge);
                            todo_nudge_sent = true;
                        }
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
                    let mut compaction_applied = false;
                    'prepare_compaction: {
                    if completed_work_landing_turn {
                        break 'prepare_compaction;
                    }
                    let compaction_limits = context_compaction::CompactionLimits::for_model(
                        &route.model,
                        call_output_tokens,
                    );
                    let effective_history =
                        context_compaction::covered_summary_projection(&compaction_history);
                    let effective_hook_call_ids =
                        hook_runtime::hook_audit_call_ids(&effective_history);
                    let prompt_history = effective_history
                        .iter()
                        .filter(|message| {
                            !hook_runtime::is_hook_audit_message(
                                message,
                                &effective_hook_call_ids,
                            )
                        })
                        .cloned()
                        .collect::<Vec<_>>();
                    let full_projection = context_compaction::complete_projection(
                        &protected_context,
                        &prompt_history,
                        &messages,
                        &raw_projected_transcript,
                        todo_nudge.as_ref(),
                    );
                    conversation.clone_from(&full_projection);
                    let has_existing_summary = prompt_history
                        .iter()
                        .any(|message| message.covered_up_to().is_some());
                    let request_count = context_compaction::count_request_input(
                        context_compaction::CountRequest {
                            adapter: provider.adapter.clone(),
                            route: route.clone(),
                            messages: conversation.clone(),
                            tools: call_tools.clone(),
                            max_output_tokens: call_output_tokens,
                            effort,
                        },
                        cancellation.clone(),
                    )
                    .await?;
                    let Some(prompt_tokens) = request_count else {
                        // No complete provider count is available for this exact request shape.
                        // Preserve history and let the ordinary request report its own outcome.
                        break 'prepare_compaction;
                    };
                    compaction_applied = has_existing_summary
                        && !compaction_limits.budget(prompt_tokens).needs_compaction;
                    if (compaction_limits.budget(prompt_tokens).needs_compaction
                        || context_window_retry_pending)
                        && !compaction_applied
                    {
                            let split = context_compaction::split_for_compaction(
                                context_compaction::SplitRequest {
                                    count: context_compaction::CountRequest {
                                        adapter: provider.adapter.clone(),
                                        route: route.clone(),
                                        messages: Vec::new(),
                                        tools: call_tools.clone(),
                                        max_output_tokens: call_output_tokens,
                                        effort,
                                    },
                                    protected_context: protected_context.clone(),
                                    history: compaction_history.clone(),
                                    prompt_history: prompt_history.clone(),
                                    recent_token_target: compaction_limits.recent_target,
                                },
                                cancellation.clone(),
                            )
                            .await?;
                            let Some((source_prefix, recent)) = split else {
                                break 'prepare_compaction;
                            };
                            if source_prefix.is_empty() {
                                provider_error = Some(RuntimeError::ContextWindowExceeded);
                                break 'generation_turns;
                            }
                            let mut summary_source = source_prefix.clone();
                            context_compaction::prune_old_tool_outputs(&mut summary_source);
                            let what_to_keep = compaction_hooks.prepare(
                                self, &context, attempt, &source_prefix,
                                &mut transcript_sequence, cancellation.clone(), operation_ref,
                            ).await?;
                            let summary_result = self
                                .summarize_history_prefix(context_compaction::SummaryRequest {
                                    run,
                                    attempt,
                                    route: route.clone(),
                                    adapter: provider.adapter.clone(),
                                    older: summary_source,
                                    limits: compaction_limits,
                                    effort,
                                    what_to_keep,
                                    cancellation: cancellation.clone(),
                                    dispatch_context: crate::dispatch_certainty::ProviderDispatchContext::Store {
                                        project,
                                        seat: owner,
                                        fence: lease.fence,
                                        certainty: crate::dispatch_certainty::DispatchCertainty::Track,
                                    },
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

                            let covered_through = source_prefix
                                .last()
                                .map(Message::id)
                                .ok_or(RuntimeError::ContextWindowExceeded)?;
                            let summary_message = summary.with_covered_up_to(covered_through);
                            let compacted_history = std::iter::once(summary_message.clone())
                                .chain(recent)
                                .collect::<Vec<_>>();
                            let compacted = context_compaction::complete_projection(
                                &protected_context,
                                &compacted_history,
                                &messages,
                                &raw_projected_transcript,
                                todo_nudge.as_ref(),
                            );
                            let compacted_count = context_compaction::count_request_input(
                                context_compaction::CountRequest {
                                    adapter: provider.adapter.clone(),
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
                                break 'prepare_compaction;
                            };
                            if compaction_limits.budget(compacted_count).needs_compaction {
                                provider_error = Some(RuntimeError::ContextWindowExceeded);
                                break 'generation_turns;
                            }
                            let persist_result = self.persist_compaction_summary(
                                project,
                                run,
                                attempt,
                                transcript_sequence.saturating_add(1),
                                summary_message.clone(),
                                lease.fence,
                            )
                            .await;
                            if let Err(error) = persist_result {
                                if matches!(
                                    &error,
                                    RuntimeError::ArtifactWrite
                                        | RuntimeError::ArtifactWriteCause(_)
                                ) {
                                    break 'prepare_compaction;
                                }
                                return Err(error);
                            }
                            transcript_sequence = transcript_sequence.saturating_add(1);
                            compaction_history.push(summary_message.clone());
                            conversation = compacted;
                            compaction_applied = true;
                    }
                    }
                    if completed_work_landing_turn {
                        context_window_retry_pending = false;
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
                    let dispatch_certainty = completed_landing.map_or(
                        crate::dispatch_certainty::DispatchCertainty::Track,
                        |(completion_command_id, outcome_revision)| {
                            crate::dispatch_certainty::DispatchCertainty::CompletedWorkLanding {
                                completion_command_id,
                                outcome_revision,
                            }
                        },
                    );
                    let request_tool_names = call_tools
                        .iter()
                        .map(|tool| tool.name.clone())
                        .collect::<Vec<_>>();
                    let turn = self
                        .run_provider(
                            run,
                            attempt,
                            route.clone(),
                            provider.adapter.clone(),
                            conversation.clone(),
                            call_tools.clone(),
                            call_output_tokens,
                            effort,
                            cancellation.clone(),
                            true,
                            crate::dispatch_certainty::ProviderDispatchContext::Store {
                                project,
                                seat: owner,
                                fence: lease.fence,
                                certainty: dispatch_certainty,
                            },
                            call_kind != turn_loop::CallKind::Landing,
                        )
                        .await;
                    let turn = match turn {
                        Ok(turn) => turn,
                        Err((error, partial)) => {
                            let partial = *partial;
                            let activity_started = partial.activity_started;
                            generation_activity_started |= activity_started;
                            generation_tool_activity_started |= partial.tool_activity_started;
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
                                && completed_landing.is_none()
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
                    generation_tool_activity_started |= turn.tool_activity_started;
                    every_provider_turn_reported_usage &= turn.tokens.is_some();
                    usage_aggregation_overflowed |=
                        usage_counts_overflow(tokens.as_ref(), turn.tokens.as_ref());
                    tokens = merge_usage(tokens, turn.tokens);
                    if call_kind == turn_loop::CallKind::Landing {
                        if !turn.tool_calls.is_empty() {
                            let notice = if completed_work_landing_turn {
                                format!(
                                    "Work was completed before this final landing turn. The response proposed {} tool call(s), but tools were unavailable and none were dispatched. Start a new turn if more work is needed.",
                                    turn.tool_calls.len()
                                )
                            } else {
                                format!(
                                    "Unattended turn limit reached. The final response requested {} tool call(s), but none were dispatched. Start a new turn if more work is needed.",
                                    turn.tool_calls.len()
                                )
                            };
                            let note = Message::new(
                                MessageId::new(),
                                Role::System,
                                vec![ContentBlock::Text {
                                    text: notice,
                                }],
                            );
                            transcript_sequence = transcript_sequence.saturating_add(1);
                            self.persist_transcript(
                                project,
                                run,
                                attempt,
                                transcript_sequence,
                                note,
                                lease.fence,
                                operation_ref,
                            )
                            .await?;
                        }
                        final_text = turn.text;
                        if !completed_work_landing_turn {
                            max_turns_stop_requested = true;
                        }
                        if !turn.tool_calls.is_empty() {
                            provider_error = Some(if completed_work_landing_turn {
                                RuntimeError::TextOnlyToolCall
                            } else {
                                RuntimeError::ToolRoundLimit
                            });
                        } else if !completed_work_landing_turn {
                            provider_error = Some(RuntimeError::ToolRoundLimit);
                        }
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
                                    operation_ref,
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
                                    operation_ref,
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
                                operation_ref,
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
                        operation_ref,
                    )
                    .await?;
                    for call in &turn.tool_calls {
                        self.inner.tool_activity.publish_call_event(
                            run,
                            attempt,
                            call.id(),
                            None,
                            ToolCallActivityStage::Proposed,
                        );
                    }
                    committed_turn = true;
                    compaction_history.push(assistant_message.clone());
                    conversation.push(assistant_message);
                    let unrequested_tool_calls = turn.unrequested_tool_calls;
                    let tool_round = turn_loop.current_tool_round();
                    for call in turn.tool_calls {
                        let completion_landing_already_pending =
                            completed_work_landing.is_some();
                        let blocked_before_dispatch = tool_failure_loop.is_blocked(&call);
                        let blocked_after_feedback = blocked_before_dispatch
                            && tool_failure_loop.was_blocked_after_provider_feedback(&call);
                        let mut dispatched = false;
                        let (effective_call, tool_result) = if let Some((
                            completion_command_id,
                            outcome_revision,
                        )) = completed_work_landing
                        {
                            self.record_completed_work_tool_call_not_dispatched(
                                &context,
                                attempt,
                                &call,
                                completion_command_id,
                                outcome_revision,
                            )
                            .await?;
                            (
                                call.clone(),
                                ToolResult::new(
                                    call.id(),
                                    None,
                                    ToolOutcome::Error {
                                        code: "run_completed".to_owned(),
                                        message: "This tool call was not dispatched because the work was already completed in this provider turn.".to_owned(),
                                    },
                                ),
                            )
                        } else if blocked_before_dispatch {
                            tool_failure_loop.record_blocked_feedback(&call);
                            loop_stop_requested |= blocked_after_feedback;
                            self.record_tool_call_not_dispatched(
                                &context,
                                attempt,
                                &call,
                                hull_core::ToolCallNoDispatchOutcome::NotDispatched,
                            )
                            .await?;
                            let message = if blocked_after_feedback {
                                "Loop protection stopped this run because the same blocked tool call was requested again after the model received the loop_detected result. No further tool calls in this provider turn were dispatched."
                            } else {
                                "Loop protection blocked this exact tool call after repeated attempts. Change the arguments or use another approach."
                            };
                            (
                                call.clone(),
                                ToolResult::new(
                                    call.id(),
                                    None,
                                    ToolOutcome::Error {
                                        code: "loop_detected".to_owned(),
                                        message: message.to_owned(),
                                    },
                                ),
                            )
                        } else if loop_stop_requested || awaiting_user_answer {
                            self.record_tool_call_not_dispatched(
                                &context,
                                attempt,
                                &call,
                                hull_core::ToolCallNoDispatchOutcome::NotDispatched,
                            )
                            .await?;
                            (
                                call.clone(),
                                ToolResult::new(
                                    call.id(),
                                    None,
                                    ToolOutcome::Error {
                                        code: if awaiting_user_answer { "awaiting_user" } else { "run_stopped" }.to_owned(),
                                        message: if awaiting_user_answer {
                                            "This tool call was not dispatched because the run is waiting for the user's answer.".to_owned()
                                        } else {
                                            "This tool call was not dispatched because loop protection stopped the run.".to_owned()
                                        },
                                    },
                                ),
                            )
                        } else if unrequested_tool_calls.contains(&call.id()) {
                            self.record_tool_call_not_dispatched(
                                &context,
                                attempt,
                                &call,
                                hull_core::ToolCallNoDispatchOutcome::Error,
                            )
                            .await?;
                            let message = if request_tool_names.is_empty() {
                                "This tool name is unavailable for the current request. No tools were available."
                                    .to_owned()
                            } else {
                                format!(
                                    "This tool name is unavailable for the current request. Available tools: {}.",
                                    request_tool_names.join(", ")
                                )
                            };
                            (
                                call.clone(),
                                ToolResult::new(
                                    call.id(),
                                    None,
                                    ToolOutcome::Error {
                                        code: "tool_unavailable".to_owned(),
                                        message,
                                    },
                                ),
                            )
                        } else {
                            let native_search = if call.name() == "web_search" {
                                NativeSearchContext::new(provider.adapter.clone(), route.clone())
                            } else {
                                None
                            };
                            match self
                                .dispatch_tool(
                                    &context,
                                    attempt,
                                    call.clone(),
                                    tool_round,
                                    &mut transcript_sequence,
                                    cancellation.clone(),
                                    operation_ref,
                                    native_search,
                                )
                                .await
                            {
                                Ok(result) => {
                                    dispatched = true;
                                    result
                                }
                                Err(error) => {
                                    self.inner.tool_activity.publish_reconcile_required(
                                        run,
                                        attempt,
                                        call.id(),
                                    );
                                    provider_error = Some(error);
                                    break;
                                }
                            }
                        };
                        let outcome = tool_result.outcome().clone();
                        let completed_work_tool_succeeded =
                            effective_call.name() == "project.complete_work"
                                && matches!(&outcome, ToolOutcome::Success { .. });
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
                        if let Err(error) = self
                            .persist_transcript(
                                project,
                                run,
                                attempt,
                                transcript_sequence,
                                result_message.clone(),
                                lease.fence,
                                operation_ref,
                            )
                            .await
                        {
                            self.inner.tool_activity.publish_reconcile_required(
                                run,
                                attempt,
                                call.id(),
                            );
                            return Err(error);
                        }
                        let result = result_message.content().iter().find_map(|block| match block {
                            ContentBlock::ToolResult(result) => Some(result),
                            _ => None,
                        });
                        if let Some(result) = result {
                            self.inner.tool_activity.publish_call_event(
                                run,
                                attempt,
                                result.call_id(),
                                result.effect_id(),
                                ToolCallActivityStage::Settled(tool_call_activity_outcome(
                                    result.outcome(),
                                )),
                            );
                        }
                        committed_turn = true;
                        compaction_history.push(result_message.clone());
                        conversation.push(result_message);
                        let repeated_call_blocked = dispatched
                            && tool_failure_loop.observe_dispatched_call(&effective_call);
                        if blocked_before_dispatch {
                            continue;
                        }
                        if loop_stop_requested {
                            continue;
                        }
                        if completion_landing_already_pending {
                            continue;
                        }
                        if uncertain {
                            provider_error = Some(RuntimeError::EffectOutcomeUncertain);
                            break;
                        }
                        if completed_work_tool_succeeded {
                            let task = context.task;
                            let Some(outcome_revision) =
                                crate::dispatch_certainty::completed_work_outcome_revision(
                                    self, project, task, run, attempt, owner,
                                )
                                .await?
                            else {
                                provider_error = Some(RuntimeError::Store(
                                    hull_store::StoreError::WrongOwner,
                                ));
                                break;
                            };
                            completed_work_landing = Some((
                                CommandId::from_uuid(effective_call.id().as_uuid()),
                                outcome_revision,
                            ));
                        }
                        let feedback = self
                            .run_post_tool_use_hooks(
                                &context,
                                attempt,
                                &effective_call,
                                &outcome,
                                &mut transcript_sequence,
                                cancellation.clone(),
                                operation_ref,
                            )
                            .await?;
                        protected_context.extend(feedback.iter().cloned());
                        conversation.extend(feedback);
                        let failure_action = tool_failure_loop.observe(&effective_call, &outcome);
                        if repeated_call_blocked {
                            let notice = Message::new(
                                MessageId::new(),
                                Role::System,
                                vec![ContentBlock::Text {
                                    text: "LOOP_PROTECTION_BLOCK: this exact tool name and arguments were dispatched twice consecutively and are blocked for the rest of this user request. Use different arguments or another approach.".to_owned(),
                                }],
                            );
                            protected_context.push(notice.clone());
                            conversation.push(notice);
                        }
                        match failure_action {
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
                        if effective_call.name() == "project.ask_user"
                            && matches!(outcome, ToolOutcome::Success { .. })
                        {
                            awaiting_user_answer = true;
                            final_text.clear();
                            final_text.push_str("Waiting for your answer before continuing this work.");
                        }
                    }
                    tool_failure_loop.finish_tool_round();
                    if provider_error.is_some() || loop_stop_requested || awaiting_user_answer {
                        break;
                    }
                    turn_loop.record_tool_round();
                }
                Ok(())
                }
                .await
            };
            if let Err(error) = generation_result {
                provider_error = Some(error);
            }
            let provider_cancelled = matches!(
                provider_error.as_ref(),
                Some(RuntimeError::Provider(ProviderError::Cancelled))
            );
            if cancellation.is_cancelled() || provider_cancelled {
                active_run.provider_stopped.store(true, Ordering::Release);
                active_run.provider_stopped_notify.notify_waiters();
                #[cfg(test)]
                self.hold_test_gate(&self.inner.generation_after_provider_stop_hook)
                    .await;
            }
            let finalization_guard = finalization.lock().await;

            let cancelled = cancellation.is_cancelled();
            let cancellation_committed = active_run.cancellation_committed.load(Ordering::Acquire);
            let effect_uncertain =
                matches!(provider_error, Some(RuntimeError::EffectOutcomeUncertain));
            let predispatch_failure = provider_error
                .as_ref()
                .is_some_and(crate::dispatch_certainty::is_pre_dispatch_failure);
            let takeover_finished = stopped_for_takeover && !cancelled && !provider_cancelled;
            let was_cancelled = cancelled || provider_cancelled || stopped_for_takeover;
            let mut completed =
                provider_error.is_none() && (!loop_stop_requested || awaiting_user_answer);
            let mut finalization_error = None;
            let mut final_assistant_artifact = None;
            let mut source_work_item = None;
            let max_tokens_text_fallback = !generation_tool_activity_started
                && matches!(
                    provider_error.as_ref(),
                    Some(RuntimeError::Provider(ProviderError::MaxTokens { .. }))
                );
            let may_fallback = route_index + 1 < candidate_routes.len()
                && !was_cancelled
                && !cancellation_committed
                && !effect_uncertain
                && !committed_turn
                && (!generation_activity_started || max_tokens_text_fallback)
                && provider_error.as_ref().is_some_and(is_route_fallback_error);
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
                    let failure_detail =
                        generation_finalization::provider_failure_detail(provider_error.as_ref());
                    if let Err(error) = self
                        .store_call(move |store| {
                            if let Some(detail) = failure_detail {
                                store.fail_attempt_with_detail(
                                    CommandId::new(),
                                    run,
                                    failed_attempt,
                                    detail,
                                    lease.fence,
                                )
                            } else {
                                store.transition_attempt(
                                    CommandId::new(),
                                    run,
                                    failed_attempt,
                                    AttemptState::Failed,
                                    lease.fence,
                                )
                            }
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
                            store.start_attempt_with_dispatch_tracking(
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
                            self.inner.tool_activity.set_attempt(run, next_attempt_id);
                            let next_active = ActiveRun {
                                cancellation: cancellation.clone(),
                                fence: lease.fence,
                                project: active_run.project,
                                attempt: Some(next_attempt_id),
                                cancellation_committed: active_run.cancellation_committed.clone(),
                                cancellation_receipt: active_run.cancellation_receipt.clone(),
                                terminal_persisted: active_run.terminal_persisted.clone(),
                                provider_stopped: active_run.provider_stopped.clone(),
                                provider_stopped_notify: active_run.provider_stopped_notify.clone(),
                                generation_finished: active_run.generation_finished.clone(),
                                cancel_waiters: active_run.cancel_waiters.clone(),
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
                match self
                    .persist_transcript(
                        project,
                        run,
                        attempt,
                        transcript_sequence,
                        message,
                        lease.fence,
                        operation_ref,
                    )
                    .await
                {
                    Ok(artifact) => final_assistant_artifact = Some(artifact),
                    Err(error) => {
                        completed = false;
                        finalization_error = Some(error);
                    }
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
                        operation_ref,
                    )
                    .await
            {
                completed = false;
                finalization_error = Some(error);
            }

            let terminal_reason = if was_cancelled {
                TerminalReason::Cancelled
            } else if effect_uncertain
                || (loop_stop_requested && !awaiting_user_answer)
                || predispatch_failure
            {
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

            if completed
                && finalization_error.is_none()
                && final_assistant_artifact.is_some()
                && !was_cancelled
                && !cancellation_committed
                && !effect_uncertain
                && !loop_stop_requested
                && !max_turns_stop_requested
                && !predispatch_failure
                && !awaiting_user_answer
                && !cancellation.is_cancelled()
                && let Some(evidence) = final_assistant_artifact
            {
                match generation_finalization::source_work_to_complete(
                    self,
                    project,
                    context.task,
                    run,
                    attempt,
                    lease.fence,
                )
                .await
                {
                    Ok(item) => source_work_item = item.map(|item| (item, evidence)),
                    Err(error) => {
                        completed = false;
                        finalization_error.get_or_insert(error);
                    }
                }
            }

            if loop_stop_requested
                && !awaiting_user_answer
                && !was_cancelled
                && !cancellation_committed
                && !effect_uncertain
            {
                let stop =
                    loop_stop::repeated_tool_failure(scope, run, attempt, owner, lease.fence);
                match self
                    .store_call(move |store| store.stop_run_with_decision(stop))
                    .await
                {
                    Ok(_) => active_run.terminal_persisted.store(true, Ordering::Release),
                    Err(error) => {
                        finalization_error.get_or_insert(error);
                    }
                }
            } else if max_turns_stop_requested
                && !awaiting_user_answer
                && !was_cancelled
                && !cancellation_committed
                && !effect_uncertain
            {
                let stop = loop_stop::max_turns(scope, run, attempt, owner, lease.fence);
                match self
                    .store_call(move |store| store.stop_run_with_decision(stop))
                    .await
                {
                    Ok(_) => active_run.terminal_persisted.store(true, Ordering::Release),
                    Err(error) => {
                        finalization_error.get_or_insert(error);
                    }
                }
            } else if let Some(error) = generation_finalization::persist_terminal_state(
                self,
                generation_finalization::TerminalStateInput {
                    run,
                    attempt,
                    fence: lease.fence,
                    transition: if cancellation_committed {
                        generation_finalization::TerminalTransition::CancellationAlreadyCommitted
                    } else if attempt_settled_for_fallback {
                        generation_finalization::TerminalTransition::FallbackSettled(
                            if was_cancelled {
                                RunState::Cancelled
                            } else if effect_uncertain {
                                RunState::Uncertain
                            } else {
                                RunState::Failed
                            },
                        )
                    } else {
                        let attempt = if was_cancelled {
                            AttemptState::Cancelled
                        } else if effect_uncertain || predispatch_failure {
                            AttemptState::Interrupted
                        } else if completed {
                            AttemptState::Completed
                        } else {
                            AttemptState::Failed
                        };
                        let failure_detail = if attempt == AttemptState::Failed {
                            generation_finalization::provider_failure_detail(
                                provider_error.as_ref(),
                            )
                        } else {
                            None
                        };
                        generation_finalization::TerminalTransition::AttemptAndRun {
                            attempt,
                            run: if was_cancelled {
                                RunState::Cancelled
                            } else if effect_uncertain {
                                RunState::Uncertain
                            } else if predispatch_failure {
                                RunState::Interrupted
                            } else if completed && finalization_error.is_none() {
                                RunState::Completed
                            } else {
                                RunState::Failed
                            },
                            failure_detail,
                        }
                    },
                },
                &active_run,
            )
            .await
            {
                finalization_error.get_or_insert(error);
            }
            if active_run.terminal_persisted.load(Ordering::Acquire)
                && completed
                && finalization_error.is_none()
                && !was_cancelled
                && !cancellation_committed
                && !effect_uncertain
                && !loop_stop_requested
                && !max_turns_stop_requested
                && !predispatch_failure
                && !awaiting_user_answer
                && !cancellation.is_cancelled()
                && let Some((item, evidence)) = source_work_item
            {
                match generation_finalization::complete_source_work(
                    self,
                    project,
                    context.task,
                    item,
                    lease.fence,
                    evidence,
                )
                .await
                {
                    Ok(()) => {
                        if let Some((_, route, _)) = candidate_routes.first()
                            && let Err(error) =
                                generation_finalization::queue_worker_reply_for_lead(
                                    self,
                                    project,
                                    owner,
                                    route.id.clone(),
                                    route_source.clone(),
                                    final_text.clone(),
                                )
                                .await
                        {
                            tracing::warn!(%project, %owner, %error, "could not prepare completed helper reply for Lead");
                        }
                    }
                    Err(error) => {
                        finalization_error.get_or_insert(error);
                    }
                }
            }
            heartbeat.stop().await;
            let release_holder = holder_for_lease;
            let release_project = project;
            if let Err(error) = self
                .store_call(move |store| {
                    store.release_owner(release_project, lease.fence, &release_holder)
                })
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

    async fn cleanup_failed_attempt_admission(
        &self,
        project: ProjectId,
        run: RunId,
        attempt: AttemptId,
        fence: OwnerFence,
        holder: String,
    ) -> Result<(), RuntimeError> {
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
                if attempt_record.state == AttemptState::Running {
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
            .store_call(move |store| store.release_owner(project, fence, &holder))
            .await;
        cleanup_result?;
        release_result?;
        if !attempt_was_persisted {
            self.store_call(move |store| {
                store.validate_rejected_run_admission(project, run, attempt)
            })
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
            .store_workers
            .call(self.inner.store.clone(), operation)
            .await
    }

    /// Runs blocking non-Store work under the same shutdown accounting as Store workers.
    /// The guard lives inside the blocking closure, so cancelling this async caller cannot make
    /// shutdown believe the worker has drained while filesystem work is still running.
    async fn blocking_call<T, F>(&self, operation: F) -> Result<T, RuntimeError>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T, RuntimeError> + Send + 'static,
    {
        self.inner.store_workers.track(operation).await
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
        project: ProjectId,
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
                        store.renew_owner(project, fence, &holder, expires_at)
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

pub(crate) use transcript_artifacts::write_artifact;
#[cfg(test)]
pub(crate) use transcript_artifacts::{
    CheckpointArtifactReadError, read_checkpoint_artifact_beneath, write_private_artifact_beneath,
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

const fn tool_call_activity_outcome(outcome: &ToolOutcome) -> ToolCallActivityOutcome {
    match outcome {
        ToolOutcome::Success { .. } => ToolCallActivityOutcome::Success,
        ToolOutcome::Error { .. } => ToolCallActivityOutcome::Error,
        ToolOutcome::Denied { .. } => ToolCallActivityOutcome::Denied,
        ToolOutcome::Unknown { .. } => ToolCallActivityOutcome::Unknown,
        ToolOutcome::Cancelled => ToolCallActivityOutcome::Cancelled,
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
