//! Headless Runtime facade for durable provider generation and brokered tools.
//!
//! The Store is synchronous. Every call is run on Tokio's blocking pool behind a bounded
//! semaphore so `SQLite` never blocks an async executor thread. Provider output is provisional
//! until its artifact and transcript reference are committed.

mod active_run;
mod ask_user;
pub mod auth;
mod bounded_process;
mod command_submission;
pub mod commands;
mod context_compaction;
mod filesystem_scan;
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
mod loop_stop;
mod manual_compaction;
mod message_helpers;
mod portable_instruction_update;
mod presence;
mod project_active_work;
mod project_active_work_from_snapshot;
mod project_apply_patch;
mod project_definition;
mod project_definition_runtime;
mod project_edit;
mod project_file_read;
mod project_file_write;
mod project_output_pages;
mod provider_dispatch;
mod wake_backoff;
pub use project_file_read::open_project_file;
mod project_lead;
mod project_list_dir;
mod project_mcp_config;
mod project_mutation;
mod project_root;
mod project_search;
mod project_shell;
pub mod prompt_context;
mod provider_connection;
mod provider_error_class;
mod provider_route_management;
mod provider_stream;
mod provider_usage;
mod route_access;
mod routine_scheduler;
mod routine_scheduler_task;
mod routines;
mod runtime_builder;
mod runtime_error;
mod runtime_lifecycle;
mod team_definition_file;
use message_helpers::{
    close_mcp_sessions, hook_diagnostic_message, latest_user_prompt, tool_outcome_class,
};
mod runtime_read;
mod seat_messages;
pub mod seat_model;
mod seat_view;
mod seat_working_directory_tool;
mod shell;
mod shell_environment;
mod skill_management;
mod skill_preparation;
mod skill_tool;
pub mod skills;
pub use skill_management::{
    SkillDefinitionStatus, SkillDefinitionView, SkillManagementSnapshot, SkillSourceAvailability,
    SkillSourceKind, SkillSourceScope, SkillSourceView,
};
mod store_workers;
mod team_composition;
mod todo;
mod todo_nudge;
mod tool_activity;
mod tool_dispatch;
mod tool_schema;
mod transcript_artifacts;
mod turn_loop;
mod user_profile;
mod web_fetch;
mod web_search;
mod work_evidence_pages;
mod workflows;
pub use generation_activation::is_default_seat_system_message;
pub use generation_commands::PreparedWorkDelivery;
pub use host_config::{
    ConfiguredRouteSummary, HostMcpConfigError, HostProviderConfigError, HostProviderRouteSettings,
    HostProviderRoutes, OAuthRouteProfile, OpenHostRuntime, OpenHostRuntimeError,
    ProviderRequestDefaults, configured_oauth_profiles, host_provider_routes_path,
    host_tool_registrations, initialize_host_provider_routes, load_host_provider_routes,
    open_host_runtime, open_project_free_host_runtime,
};
pub use hull_core::{
    ArtifactIntegrityCommitment, AwayBriefing, AwayIntervalId, AwayPolicy, AwayPolicyRevision,
    CommandId, DecisionHistoryPage, PodId, PresenceMode, ProjectCompletedWorkItem,
    ProjectTaskTitleCursor, ProjectTaskTitlePage, SeatModelRoute, SeatModelSelection,
    SetPresenceInput, WorkEvidenceArtifactCursor, WorkEvidenceArtifactPage,
    WorkEvidenceArtifactRead, WorkEvidenceArtifactSelection, WorkEvidenceArtifactUnavailableReason,
    WorkExecutionInputPin, WorkExecutionInputV1, WorkOutcomeCursor, WorkOutcomePage,
};
pub use hull_providers::ModelListCompleteness;
#[cfg(feature = "test-support")]
pub use hull_providers::testing;
pub use hull_providers::{
    CredentialRef, FailureKind, Provider, ProviderEffort, ProviderError, ProviderEvent,
    ProviderFuture, ProviderId, ProviderRequest, ProviderStream, Route, RouteId,
};
pub use project_active_work::{
    ActiveWorkSeatFreshness, ProjectActiveWorkItem, ProjectActiveWorkSnapshot,
};
pub use project_definition::{
    ProjectDefinitionError, ProjectFolderImport, ProjectFolderImportError,
};
pub use prompt_context::{
    PromptContextLayer, PromptContextOptions, PromptContextSnapshot, PromptLayerKind,
    TokenMeasurement,
};
pub use provider_connection::{
    PROVIDER_CHECK_FAILED_MESSAGE, ProviderConnectionError, ProviderConnectionOption,
    ProviderReconnectOutcome, ProviderRecoveryStatus,
};
pub use provider_route_management::{
    ProviderRouteAddOutcome, ProviderRouteCredentialMode, ProviderRouteDraftHandle,
    ProviderRouteModelPreview, ProviderRoutePreviewOutcome, ProviderRouteSetupInput,
    ProviderRouteSetupKind, ProviderRouteSnapshot, ProviderRouteSummary,
};
pub use provider_usage::{ProviderUsageSnapshot, ProviderUsageWindow};
pub use runtime_error::{AnswerRejection, ContextSourceCause, RuntimeError, RuntimeStoreErrorKind};
pub use seat_model::{
    CatalogModelRequest, RouteModelDiscovery, SeatModelRouteStatus, SeatModelSelectionView,
    SeatModelUnavailableReason, catalog_models,
};
pub use seat_view::{
    DeliverSeatMessageInput, EnsureNativeSeatForStart, RunHandle, SeatMessageExecution,
    SeatTranscriptRun, TranscriptContentPage, TranscriptMessageBlock,
};
pub use shell_environment::{ShellEnvironment, capture_login_shell_environment};
pub use team_definition_file::ProjectTeamDefinitionIssueKind;
pub use tool_activity::{ToolActivityPhase, ToolActivitySnapshot, ToolActivitySubscription};
mod tools;
mod wake_runtime;

pub use hull_core::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, CreateDecisionInput, DueWakePage,
    MAX_DUE_WAKE_PAGE_SIZE, NewRun, PROJECT_COMPLETED_WORK_PAGE_SIZE, ReplaceSeatTodoPlanInput,
    WakeFailure, WakeIntent,
};
pub use hull_core::{DecisionInboxFilter, DecisionInboxPage};
pub use hull_store::{Store, StoreError, validate_project_root};
pub use manual_compaction::CompactContextInput;
pub use tools::{
    McpServerFailure, McpServerRegistration, McpTransportConfig, NativeSearchContext,
    ProcessLimits, ProjectMcpStartupOutcome, ProjectMcpStartupServer, ProjectMcpStartupSnapshot,
    ProjectMcpTransportKind, RuntimeTool, ToolExecutionContext, ToolFailure, ToolFuture,
    ToolRegistration, ToolRegistrationError,
};
pub use wake_backoff::WakeRetryDecision;
pub use wake_runtime::{
    WakeDispatchDelivery, WakeDispatchInput, WakeDispatchOutcome, WakeDispatchStart,
    WakeUnavailableReason,
};

use active_run::{ActiveRun, ActiveRunGuard};
#[cfg(test)]
use hull_core::Scope;
use hull_core::{
    Actor, ArtifactRef, AttemptId, ContentBlock, ContentHash, DecisionId, Message, MessageId,
    ProjectId, Role, RunContext, RunId, RunState, SeatId, SeatTurnLimit, TaskId, Timestamp,
    TokenUsage, ToolCall, ToolCallId, ToolOutcome, ToolResult, WakeId,
};
use hull_core::{
    CreateMissionInput, CreatePodInput, CreateSliceInput, ProjectListPage, ProjectMissionSnapshot,
    ProjectRoster, ProjectSeatCursor, RenamePodInput, RenameSeatInput, SeatRecord, SetSeatPodInput,
};
use hull_core::{
    CreateWorkInput, PendingWorkObligations, ProjectActiveWorkPage, WorkCancellationRecord,
};
use hull_mcp::{McpError, McpSession};
use hull_providers::{ProviderRateLimitWindow, calculate_usage_cost};
use hull_store::{WakeState, WakeStopReason};
use project_shell::project_shell_environment;
use seat_messages::{QueuedSeatMessage, QueuedSeatMessages, SeatKey};
#[cfg(test)]
use std::fs;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, RwLock},
};
#[cfg(test)]
use tokio::sync::Notify;
use tokio::sync::{Mutex as AsyncMutex, broadcast};
use tokio_util::sync::CancellationToken;
use tools::ToolBackend;

const PROVISIONAL_CAPACITY: usize = 128;
const DEFAULT_SEAT_SYSTEM_PROMPT: &str = "Avoid irreversible harm outside the project and think twice before anything that cannot be undone.";

const MAX_PROJECT_FILE_BYTES: usize = 1_048_576;

/// Host-constructed read scope for local-user decision pages.
///
/// The application must derive this project allowlist from its current local-owner/project
/// authorization before constructing the context. This is a trusted local-host boundary, not an
/// authentication token and not a value to deserialize from provider or tool input.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecisionReadContext {
    authorized_projects: Vec<ProjectId>,
    include_host: bool,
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
            include_host: false,
        })
    }

    /// Creates a local-user context that also authorizes project-free Hull decisions.
    #[must_use]
    pub fn for_local_user_including_host(mut authorized_projects: Vec<ProjectId>) -> Self {
        authorized_projects.sort_unstable();
        authorized_projects.dedup();
        Self {
            authorized_projects,
            include_host: true,
        }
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

/// Latest completed provider-response usage shown by the Hull chat context ring.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContextUsageSnapshot {
    /// Uncached prompt tokens reported by the provider.
    pub tokens: TokenUsage,
    /// Exact catalog capacity for the active provider/model, when known.
    pub context_window_tokens: Option<u32>,
}

/// Current response usage, distinct from an absent update on a provisional text event.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ContextUsageState {
    #[default]
    Unknown,
    Reported(ContextUsageSnapshot),
}

/// Replaceable, non-durable stream data;
/// a context-only update has empty text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProvisionalOutput {
    pub run: RunId,
    pub attempt: AttemptId,
    pub sequence: u64,
    pub text: String,
    /// `Some(Unknown)` resets a response-boundary or stale value; `None` leaves it unchanged.
    pub context_usage: Option<ContextUsageState>,
}

/// A Generate command whose running state and owner seat are durably admitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RunAdmitted {
    pub project: Option<ProjectId>,
    pub task: Option<TaskId>,
    pub run: RunId,
    pub attempt: AttemptId,
    pub owner: SeatId,
}

/// A run or transcript invalidation. Re-read durable state after receiving it.
/// A terminal state is sent only after generation and shell cleanup have finished.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RunChange {
    pub project: Option<ProjectId>,
    pub owner: SeatId,
    pub run: RunId,
    /// None requests a reread without implying a commit or finalization barrier.
    /// Some is a committed run state; terminal states follow cleanup.
    pub state: Option<RunState>,
}

/// An invalidation hint. Subscribe before reading authority and re-read on lag.
/// A closed stream means observation is unavailable, not that work completed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeChange {
    /// A successful mutation may have changed data. A missing project invalidates all scopes, including the
    /// project list and host; a missing decision requires an inbox and questions reread.
    Data {
        project: Option<ProjectId>,
        decision: Option<DecisionId>,
    },
    /// A run hint. Only a terminal state is a finalization barrier.
    Run(RunChange),
}

/// An adapter registration binds a provider identity to a concrete implementation.
#[derive(Clone)]
pub struct ProviderRegistration {
    pub id: ProviderId,
    pub name: String,
    pub adapter: Arc<dyn Provider>,
}

struct RuntimeInner {
    hull_seat: SeatId,
    store: Arc<Mutex<Option<Store>>>,
    artifact_root: PathBuf,
    shell_environment: Option<ShellEnvironment>,
    hook_config_paths: Option<hooks::HookConfigPaths>,
    host_project: Mutex<Option<ProjectId>>,
    route_registry: RwLock<RouteRegistry>,
    provider_config_writes: Mutex<()>,
    skill_config_lock: Arc<Mutex<()>>,
    provider_rate_limits: Mutex<HashMap<RouteId, Vec<ProviderRateLimitWindow>>>,
    tools: HashMap<(Option<ProjectId>, String), ToolRegistration>,
    project_host_contexts: RwLock<HashMap<ProjectId, ProjectHostContext>>,
    mcp_failures: RwLock<HashMap<ProjectId, Vec<McpServerFailure>>>,
    project_context_registration_gates: AsyncMutex<
        HashMap<ProjectId, std::sync::Weak<host_config::ProjectContextRegistrationGate>>,
    >,
    project_mutation_lock: Arc<Mutex<()>>,
    project_roots: Mutex<HashMap<ProjectId, Option<Arc<project_root::BoundProjectRoot>>>>,
    project_team_definition_issues: Mutex<HashMap<ProjectId, ProjectTeamDefinitionIssueKind>>,
    project_file_reads: Mutex<project_edit::ReadLedger>,
    mcp_sessions: Vec<Arc<McpSession>>,
    store_workers: tokio_util::task::TaskTracker,
    active: Mutex<HashMap<RunId, Arc<ActiveRun>>>,
    queued_seat_messages: Mutex<HashMap<SeatKey, QueuedSeatMessages>>,
    provisional: broadcast::Sender<ProvisionalOutput>,
    admitted: broadcast::Sender<RunAdmitted>,
    changes: broadcast::Sender<RuntimeChange>,
    tool_activity: Arc<tool_activity::ToolActivityRegistry>,
    /// Wakes `shutdown` when a run registers, so a cancelling shutdown can cancel it too.
    run_registered: tokio::sync::Notify,
    routine_scheduler_changed: Arc<tokio::sync::Notify>,
    routine_scheduler_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Cancelled once by shutdown; the scheduler and its profile rewrite stop on it.
    routine_scheduler_stop: CancellationToken,
    /// Admission closes under this lock; the tracker holds every admitted operation and turn.
    shutting_down: Mutex<bool>,
    operations: tokio_util::task::TaskTracker,
    shell_tasks: Arc<shell::ShellTasks>,
}

#[derive(Clone, Default)]
pub(crate) struct RouteRegistry {
    pub(crate) routes: HashMap<RouteId, Route>,
    pub(crate) providers: HashMap<ProviderId, ProviderRegistration>,
    pub(crate) host_settings: Option<HostProviderRouteSettings>,
}

impl Runtime {
    /// Returns the in-progress response for an active run, if one has started.
    #[must_use]
    pub fn live_response(&self, run: RunId) -> Option<ProvisionalOutput> {
        let active = self.inner.active.lock().ok()?.get(&run).cloned()?;
        active.live_response.lock().ok()?.clone()
    }

    /// Subscribes one observer to changes in an active run's live response.
    /// Read `live_response` after subscribing and on each wake; wakes can be coalesced.
    ///
    /// # Errors
    /// Returns an error if the run is no longer active or already has a response observer.
    pub fn observe_live_response(
        &self,
        run: RunId,
    ) -> Result<tokio::sync::mpsc::Receiver<()>, RuntimeError> {
        let active = self
            .inner
            .active
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .get(&run)
            .cloned()
            .ok_or(RuntimeError::RunNotActive)?;
        let mut observer = active
            .response_wakeup
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        if observer.as_ref().is_some_and(|sender| !sender.is_closed()) {
            return Err(RuntimeError::RunOutputAlreadyObserved);
        }
        let (sender, receiver) = tokio::sync::mpsc::channel(1);
        *observer = Some(sender);
        Ok(receiver)
    }

    /// Takes the coalesced durable-response notification for the active run.
    pub fn take_response_commit(&self, run: RunId) -> bool {
        self.inner
            .active
            .lock()
            .ok()
            .and_then(|active| active.get(&run).cloned())
            .is_some_and(|active| {
                active
                    .response_committed
                    .swap(false, std::sync::atomic::Ordering::AcqRel)
            })
    }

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
    ) -> Result<ToolActivitySubscription, RuntimeError> {
        self.inner
            .tool_activity
            .prepare(run)
            .ok_or(RuntimeError::ToolActivityAlreadyObserved)
    }
}

#[derive(Clone)]
struct ProjectHostContext {
    root: PathBuf,
    tools: HashMap<String, ToolRegistration>,
    hooks: hooks::HookConfigPaths,
    mcp_sessions: Vec<Arc<McpSession>>,
    mcp_startup_snapshot: ProjectMcpStartupSnapshot,
}

struct PreToolUseSpec<'a> {
    paths: &'a hooks::HookConfigPaths,
    context: &'a RunContext,
    attempt: AttemptId,
    schema: &'a serde_json::Value,
    call: ToolCall,
    cancellation: CancellationToken,
}

/// The only owner of the initial headless run loop.
#[derive(Clone)]
pub struct Runtime {
    inner: Arc<RuntimeInner>,
}

impl Runtime {
    /// The project-free Hull seat selected when the Store was opened.
    #[must_use]
    pub fn hull_seat_id(&self) -> SeatId {
        self.inner.hull_seat
    }

    /// Receives bounded provisional text and response-scoped context usage. Context-only events
    /// have empty text. Durable lifecycle and usage are read through seat and run snapshots;
    /// lagged provisional events may be omitted by design.
    #[must_use]
    pub fn subscribe_provisional(&self) -> broadcast::Receiver<ProvisionalOutput> {
        self.inner.provisional.subscribe()
    }

    /// Receives notifications after Generate admission and durable run start succeed.
    #[must_use]
    pub fn subscribe_run_admitted(&self) -> broadcast::Receiver<RunAdmitted> {
        self.inner.admitted.subscribe()
    }

    /// Subscribes to change hints. Subscribe before reading and re-read authority on lag.
    /// A closed receiver means observation is unavailable, not that work completed.
    #[must_use]
    pub fn subscribe_changes(&self) -> broadcast::Receiver<RuntimeChange> {
        self.inner.changes.subscribe()
    }

    async fn store_call<T, F>(&self, operation: F) -> Result<T, RuntimeError>
    where
        T: Send + 'static,
        F: FnOnce(Store) -> Result<T, StoreError> + Send + 'static,
    {
        store_workers::call(
            &self.inner.store_workers,
            self.inner.store.clone(),
            move |store| operation(store).map_err(RuntimeError::Store),
        )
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
        self.inner
            .store_workers
            .spawn_blocking(operation)
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }
}

pub(crate) use transcript_artifacts::write_artifact;

#[cfg(test)]
mod tests;
