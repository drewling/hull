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
mod generation_inner;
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
    PROVIDER_CHECK_FAILED_MESSAGE, ProviderConnectOutcome, ProviderConnectionError,
    ProviderConnectionOption, ProviderReconnectOutcome, ProviderRecoveryStatus,
    ProviderRouteSelectionOutcome,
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
    ProjectSeatCursor, ProjectSeatPage, QueueItemState, RemoveModelSourceInput, RenamePodInput,
    ReplaceSeatTodoPlanInput, RetireHeldDeliveryInput, RoutineLastRun, RoutineLastRunState,
    RoutineListItem, RoutineListPage, RoutineSchedulerPage, RunRoutineNowInput,
    RunRoutineNowOutcome, SeatModelSelectionReceipt, SeatRecord, SeatTurnLimit,
    SetRoutinePausedInput, SetSeatPodInput, Store, StoreError, UserModelSnapshot, WakeFailure,
    WakeIntent, WorkCancellationRecord, WorkSnapshot,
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
use hull_store::{SnapshotWithCursor, StartupSnapshot, WakeState, WakeStopReason};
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
    /// Returns [`RuntimeError::InvalidDecisionReadContext`] for an empty set.
    pub fn for_local_user(mut authorized_projects: Vec<ProjectId>) -> Result<Self, RuntimeError> {
        authorized_projects.sort_unstable();
        authorized_projects.dedup();
        if authorized_projects.is_empty() {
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
    wake_before_admission_hook: Mutex<Option<WakeBeforeAdmissionHook>>,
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
type WakeBeforeAdmissionHook =
    Box<dyn FnOnce(ProjectId, SeatId) -> futures_util::future::BoxFuture<'static, ()> + Send>;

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
