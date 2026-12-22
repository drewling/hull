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
pub use command_submission::ArchiveProjectOutcome;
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
mod hull_instructions;
pub use hull_instructions::HullInstructions;
mod file_claims;
mod manual_compaction;
mod message_helpers;
mod portable_instruction_update;
mod presence;
mod project_active_work;
mod project_apply_patch;
mod project_contexts;
mod project_definition;
mod project_definition_runtime;
mod project_edit;
mod project_file_read;
mod project_file_write;
mod project_git;
mod project_home;
mod project_instructions;
pub use project_instructions::ProjectInstructions;
mod project_output_pages;
mod provider_dispatch;
mod pull_request;
pub use project_file_read::open_project_file;
mod host_mcp_api;
mod host_mcp_lifecycle;
mod host_mcp_management;
mod host_mcp_registry;
mod project_lead;
mod project_list_dir;
mod project_mcp_config;
pub use host_mcp_api::{
    HostMcpCallOutcome, HostMcpEdit, HostMcpFieldPresence, HostMcpRecordedStatus, HostMcpSummary,
    HostMcpTestFailure, HostMcpTestResult, HostMcpTransport, McpFieldChange,
};
mod project_mutation;
mod project_root;
mod project_search;
mod project_secrets;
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
mod read_admission;
mod request_images;
mod runtime_read;
pub use project_git::{GitFileChange, GitFileDiff, GitFileStatus};
pub use pull_request::{
    PullRequest, PullRequestChecks, PullRequestLookup, PullRequestReview, PullRequestState,
};
pub use read_admission::{
    MAX_ACTIVE_READS, ReadAdmission, ReadExecutionError, ReadGuard, ReadTracker,
};
pub use runtime_read::{ProjectFileSuggestions, UserConfirmedFileIdentity, UserConfirmedFilePage};
mod seat_checkout;
mod seat_messages;
pub mod seat_model;
mod seat_view;
mod seat_working_directory_tool;
mod setup_transfer;
mod shell;
mod side_reply;
pub use project_shell::ShellActivity;
pub use setup_transfer::{
    SetupChange, SetupExportSummary, SetupFolder, SetupFolderUse, SetupHook, SetupHookPreview,
    SetupImportChoices, SetupImportPlan, SetupItem, SetupMcpNeed, SetupMcpPreview, SetupSignIn,
    SetupValueKind,
};
pub use shell::LiveShellOutput;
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
pub use transcript_artifacts::{MAX_FILE_BYTES, MAX_IMAGE_BYTES};
pub mod update;
mod user_profile;
mod web_fetch;
mod web_search;
pub use web_search::{WebSearchProvider, save_web_search_key, web_search_key_saved};
mod work_evidence_pages;
mod workflows;
pub use generation_activation::is_default_seat_system_message;
pub use side_reply::is_side_reply_follow_up;
pub use generation_commands::{
    PreparedWorkDelivery, RunAdmissionFailure, WorkTurn, confirm_run_admission,
};
pub use host_config::{
    ConfiguredRouteSummary, HostMcpConfigError, HostProviderConfigError, HostProviderRouteSettings,
    HostProviderRoutes, OAuthRouteProfile, OpenHostRuntime, OpenHostRuntimeError,
    ProviderRequestDefaults, configured_oauth_profiles, host_provider_routes_path,
    host_tool_registrations, initialize_host_provider_routes, load_host_provider_routes,
    open_host_runtime, open_project_free_host_runtime,
};
pub use hull_core::{
    AwayBriefing, AwayIntervalId, AwayPolicy, AwayPolicyRevision, CommandId, DecisionHistoryPage,
    PodId, PresenceMode, ProjectCompletedWorkItem, ProjectCompletedWorkPage, SeatModelRoute,
    SeatModelSelection, SetPresenceInput, WorkEvidenceArtifactSelection, WorkOutcomeCursor,
    WorkOutcomePage,
};
pub use hull_providers::ModelListCompleteness;
#[cfg(feature = "test-support")]
pub mod testing;
pub use hooks::{
    HookDiagnostic, HookEvent, HookFile, HookHandler, HookIssue, HookSource, ProjectHooks,
};
pub use hull_providers::{
    CredentialRef, FailureKind, Provider, ProviderEffort, ProviderError, ProviderEvent,
    ProviderFuture, ProviderId, ProviderModel, ProviderModelPricing, ProviderRequest,
    ProviderStream, Route, RouteId,
};
pub use project_active_work::{
    ActiveWorkSeatFreshness, ProjectActiveWorkItem, ProjectActiveWorkSnapshot,
};
pub use project_contexts::{
    ProjectRecoveryIssue, ProjectRootRecoveryOutcome, ProjectRuntimeContexts,
};
pub use project_definition::{
    ProjectDefinitionError, ProjectFolderImport, ProjectFolderImportError,
};
pub use project_definition_runtime::ProjectFolderAdded;
pub use project_home::ProjectHomeSnapshot;
pub use project_root::{RootHealth, canonical_project_root};
pub use prompt_context::{
    PromptContextLayer, PromptContextOptions, PromptContextSnapshot, PromptLayerKind,
    TokenMeasurement,
};
pub use provider_connection::{
    PROVIDER_CHECK_FAILED_MESSAGE, ProviderConnectionError, ProviderConnectionOption,
    ProviderRecoveryStatus,
};
pub use provider_route_management::{
    ProviderRouteCredentialMode, ProviderRouteDraftHandle, ProviderRouteModelPreview,
    ProviderRoutePreviewOutcome, ProviderRouteSetupInput, ProviderRouteSetupKind,
    ProviderRouteSnapshot, ProviderRouteSummary,
};
pub use provider_usage::{ProviderUsageSnapshot, ProviderUsageWindow};
pub use runtime_error::{
    AnswerRejection, ContextSourceCause, RuntimeError, RuntimeStoreErrorKind, RuntimeStoreFailure,
};
pub use runtime_lifecycle::ShutdownMode;
pub use seat_model::{
    RouteModelDiscovery, RouteModels, SeatModelRouteStatus, SeatModelSelectionView,
    SeatModelUnavailableReason, catalog_models,
};
pub use seat_view::{
    DeliverSeatMessageInput, EnsureNativeSeatForStart, QueuedSeatMessageInfo, RunHandle,
    SeatMessageExecution, SeatTranscriptRun,
};
pub use shell_environment::{
    ShellEnvironment, ShellEnvironmentState, capture_login_shell_environment,
};
pub use team_composition::seat_route::SeatPreference;
pub use team_definition_file::ProjectTeamDefinitionIssueKind;
pub use tool_activity::{
    SkillInstallPresentation, ToolActivityPhase, ToolActivitySnapshot, ToolActivitySubscription,
};
mod tools;
#[doc(hidden)]
pub mod wake_diagnostics;
mod wake_runtime;
mod wake_scan;

pub use hull_core::{
    AnswerDecisionInput, CreateDecisionInput, DueWakePage, DueWakeProjectPage,
    MAX_DUE_WAKE_PAGE_SIZE, NewRun, PROJECT_COMPLETED_WORK_PAGE_SIZE, ReplaceSeatTodoPlanInput,
    WakeFailure, WakeIntent,
};
pub use hull_core::{DecisionInboxFilter, DecisionInboxPage};
use hull_store::{Store, StoreError};
pub use manual_compaction::{CompactContextInput, CompactionKind};
pub use tools::{
    BuiltinTool, ChatHistoryMatch, ChatHistoryPage, McpServerFailure, McpServerRegistration,
    McpTransportConfig, NativeSearchContext, ProcessLimits, RuntimeTool, ToolExecutionContext,
    ToolFailure, ToolFuture, ToolRegistration, ToolRegistrationError,
};
pub use wake_runtime::{
    WakeDispatchDelivery, WakeDispatchInput, WakeDispatchOutcome, WakeDispatchStart,
    WakeUnavailableReason,
};

use active_run::{ActiveRun, ActiveRunGuard};
#[cfg(test)]
use hull_core::Scope;
use hull_core::{
    Actor, AttemptId, ContentBlock, ContentHash, DecisionId, Message, MessageId, ProjectId, Role,
    RunContext, RunId, RunState, SeatId, TaskId, Timestamp, TokenUsage, ToolCall, ToolCallId,
    ToolOutcome, ToolResult, WakeId,
};
use hull_core::{
    CreateMissionInput, CreatePodInput, ProjectListPage, ProjectMissionSnapshot, ProjectRoster,
    ProjectSeatCursor, RenamePodInput, RenameSeatInput, SeatRecord, SetSeatPodInput,
};
use hull_core::{PendingWorkObligations, ProjectActiveWorkPage, WorkCancellationRecord};
use hull_mcp::{McpError, McpSession};
use hull_providers::calculate_usage_cost;
use hull_store::{WakeState, WakeStopReason};
use project_shell::project_shell_environment;
use runtime_builder::RuntimeInner;
use seat_messages::{QueuedSeatMessage, QueuedSeatMessages, SeatKey};
#[cfg(test)]
use std::fs;
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use tools::ToolBackend;

const PROVISIONAL_CAPACITY: usize = 128;
const DEFAULT_SEAT_SYSTEM_PROMPT: &str = "Act on the material you were given first, and after a tool returns keep going until the outcome is verified or a specific decision, permission or missing fact blocks it. Before repeating work after an interruption or cancellation, use the transcript and prior tool results to identify what remains; never redo a completed external action just because the instruction was delivered again. For a long quiet shell command, start it with wake_on_exit and end this turn: do not poll unchanged output. Ask a decision that needs the user with project.ask_user; include options only when there are real choices, otherwise ask an open question for the missing fact. One decision per call, never as text in your reply. If work remains blocked, ask a decision or state the specific failure instead of ending as complete. A result that settles a request needs no acknowledgement: use it or report it, then stop unless new work, evidence, a question or a failure needs a response. Avoid irreversible harm outside the project and think twice before anything that cannot be undone. Handle simple tasks and handoffs directly. For long work or when asked, save a plan with todo replace. Update it as you go and before reporting, marking only verified steps completed and recording blockers with blocked_reason. A plan can have queued, blocked or parallel unfinished work; do not claim work is active unless it is. When asked how Hull works, load the hull-app skill; for how messages, runs, file claims, Away triage or completion work, load hull-internals.";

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
    pub fn for_local_user(authorized_projects: Vec<ProjectId>) -> Result<Self, RuntimeError> {
        Self::for_local_user_scope(authorized_projects, false)
    }

    /// Creates a local-host scope for a request targeting a decision or seat plan.
    /// Hull is included only for a project-free request; a project request never adds
    /// its target to the allowlist.
    ///
    /// # Errors
    /// Returns an error if no authorized project or Hull scope is available.
    pub fn for_local_detail(
        authorized_projects: Vec<ProjectId>,
        project: Option<ProjectId>,
    ) -> Result<Self, RuntimeError> {
        Self::for_local_user_scope(authorized_projects, project.is_none())
    }

    /// Creates a read context for the authorized projects and, when selected, Hull.
    ///
    /// # Errors
    /// Returns an error if neither projects nor Hull are authorized.
    pub fn for_local_user_scope(
        authorized_projects: Vec<ProjectId>,
        include_host: bool,
    ) -> Result<Self, RuntimeError> {
        Self::for_local_inbox(authorized_projects, include_host)
            .ok_or(RuntimeError::InvalidDecisionReadContext)
    }

    /// Builds the authorized Inbox scope, or returns None when there is nothing to query.
    #[must_use]
    pub fn for_local_inbox(
        authorized_projects: Vec<ProjectId>,
        include_host: bool,
    ) -> Option<Self> {
        if authorized_projects.is_empty() && !include_host {
            return None;
        }
        let mut context = Self::for_local_user_including_host(authorized_projects);
        context.include_host = include_host;
        Some(context)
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

/// Latest complete usage for one seat and provider model.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextUsageSnapshot {
    pub route: RouteId,
    pub model: String,
    pub tokens: TokenUsage,
    /// The output cap actually sent on the request.
    pub request_output: Option<u32>,
    /// Exact catalog capacity for the active provider/model, when known.
    pub context_window_tokens: Option<u32>,
}

/// Current response usage, distinct from an absent update on a provisional text event.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum ContextUsageState {
    #[default]
    Unknown,
    Reported(Arc<ContextUsageSnapshot>),
}

/// Replaceable, non-durable stream data;
/// a context-only update has empty text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProvisionalOutput {
    /// First delta from a new model request, even when the attempt stays the same.
    pub starts_response: bool,
    pub run: RunId,
    pub attempt: AttemptId,
    pub sequence: u64,
    pub text: String,
    /// Readable reasoning summary, in the same replaceable form as `text`.
    pub reasoning: String,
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
    /// The tools offered to a run in this scope may have changed.
    Tools { project: Option<ProjectId> },
    /// A seat todo plan was saved. It leaves projects, decisions and questions untouched.
    Todo {
        project: Option<ProjectId>,
        seat: SeatId,
    },
    /// One seat's relative file root changed. Readers that cache files resolved against that root
    /// must discard only that seat's derived data.
    SeatWorkingDirectory { project: ProjectId, seat: SeatId },
    /// A committed transcript row affects only readers of this conversation.
    Transcript(RunChange),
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

#[derive(Clone, Default)]
pub(crate) struct RouteRegistry {
    pub(crate) catalog_identities: HashMap<RouteId, host_config::CatalogIdentity>,
    pub(crate) routes: HashMap<RouteId, Route>,
    pub(crate) providers: HashMap<ProviderId, ProviderRegistration>,
    pub(crate) host_settings: Option<HostProviderRouteSettings>,
    pub(crate) seat_preference: SeatPreference,
    pub(crate) auto_compact_percent: u8,
}

pub const DEFAULT_AUTO_COMPACT_PERCENT: u8 = 90;

#[derive(Clone)]
struct ProjectHostContext {
    root: PathBuf,
    tools: HashMap<String, ToolRegistration>,
    hooks: hooks::HookConfigPaths,
}

struct HostMcpContext {
    tools: HashMap<String, ToolRegistration>,
    sessions: Vec<Arc<McpSession>>,
    /// Local host sessions that can be stopped after inactivity. HTTP sessions stay connected.
    idle_sessions: Vec<Arc<McpSession>>,
    retired: Vec<Arc<McpSession>>,
    /// Local servers left unstarted at open; the first run that lists tools starts them.
    start_pending: bool,
    /// Servers connecting in the background.
    connecting: HashMap<hull_mcp::SessionKey, host_mcp_lifecycle::ConnectingHostMcp>,
    /// Whether each server's last attempt listed its tools.
    listed: HashMap<hull_mcp::SessionKey, bool>,
    /// When a run or call last needed the host servers; they stop after a few idle minutes.
    last_used: tokio::time::Instant,
    reaper_running: bool,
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
            move |store| operation(store).map_err(RuntimeError::from_store),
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

#[cfg(test)]
mod tests;
