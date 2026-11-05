pub use hull_core::DecisionSnapshot;
pub use hull_core::SeatLifecycleState;
pub use hull_core::SeatModelTarget;
pub use hull_core::SeatWorkingDirectory;
pub use hull_core::TranscriptRecord;
use hull_core::{
    Actor, AggregateId, ArtifactRef, AttemptId, AttemptRouteSnapshot, AttemptState,
    CheckpointInvalidationReason, CommandId, ContentHash, ControlHolderId, DomainEvent, EffectId,
    EventCursor, EventEnvelope, FileWriteBatchOutcome, FileWriteConflictReason, FileWriteStatus,
    Generation, MissionId, OwnerFence, ProjectId, ProjectRelativePath, QueueItemCloseReason,
    QueueItemId, RunContext, RunId, RunState, Scope, SeatId, SeatModelRoute, SeatModelSelection,
    SeatModelSelectionOutcome, SliceId, SourceRevision, TaskId, Timestamp, ToolCallId, ToolOutcome,
    UsageRecord, UsageStatus, WakeId,
};
pub use hull_core::{
    DeliveryPolicy, HeldDeliveryDisposition, HeldDeliveryId, HeldDeliveryReason,
    HeldDeliveryRecord, HeldDeliveryRetirementReason, HeldDeliverySource,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use thiserror::Error;

mod away;
mod briefing;
mod completed_outcome_landing;
mod context_compaction;
mod decision;
mod dispatch_certainty;
mod effect_outbox;
mod events;
mod execution;
mod generate_replay;
mod generation_admission;
mod host_conversation;
mod human_control;
mod lifecycle;
mod manual_context_compaction;
mod mission_usage;
mod persistence;
mod project_active_work;
mod project_definition;
mod project_lead;
mod project_lead_work;
mod project_list_events;
mod project_mutation;
mod project_reads;
mod project_tree;
mod project_work;
mod receipts;
mod routine;
mod run_state;
mod seat_model;
mod seat_turn;
mod seat_view;
mod seat_working_directory;
mod staged_write;
pub use staged_write::portable_source_write::PrepareLeadSeatInstructionWrite;
mod staged_write_batch;
pub use staged_write_batch::{
    StagedWriteBatchIntent, StagedWriteBatchMember, StagedWriteBatchMemberIntent,
    StagedWriteBatchMemberResult, StagedWriteBatchOutcome, StagedWriteBatchResult,
};
mod startup_snapshot;
pub use startup_snapshot::SeatIdleSnapshot;
mod team_composition;
mod todo;
mod tool_activity;
mod transcript;
pub use transcript::CommitManualCompactionSummaryInput;
mod usage;
mod usage_read;
pub use usage_read::{SeatUsageCursor, SeatUsagePage};
mod user_model;
mod wake_claim;
mod wake_commands;
mod wake_queries;
mod work_creation;
mod work_lifecycle;
mod work_outcome;
mod work_snapshot;
mod work_validation;
pub use completed_outcome_landing::{
    CompletedOutcomeLandingAdmission, CompletedOutcomeLandingInput,
};
pub use context_compaction::{
    ContextCheckpointAdmission, ContextCheckpointInvalidationReceipt, ContextTranscriptSnapshot,
    InvalidateContextCheckpointInput,
};
pub use decision::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, CancelDecisionInput, CreateDecisionForRunInput,
    CreateDecisionInput, DecisionHistoryCursor, DecisionHistoryPage, DecisionInboxAfter,
    DecisionInboxCursor, DecisionInboxFilter, DecisionInboxPage, DecisionNotification,
    DecisionNotificationEligibility, DecisionNotificationKind, DecisionOutboxCursor,
    DecisionOutboxPage, DecisionRecord, InterruptedRunDecisionLink, StopRunWithDecisionInput,
};
pub(crate) use events::{
    append_event, append_event_with_scope, current_cursor, validate_fence, validate_fence_at,
};
pub use generation_admission::{
    GenerateAdmission, GeneratePayloadHashV1, GenerateSeatModelControl, SeatMessageAdmission,
    WakeGenerateAdmission,
};
pub use host_conversation::{
    HostConversationDraft, HostConversationTurn, HostConversationTurnRecovery,
    HostConversationTurnState, MAX_HOST_CONVERSATION_TEXT_BYTES,
};
pub(crate) use human_control::{current_human_control_revision, ensure_no_project_human_control};
pub use lifecycle::OwnerLease;
pub(crate) use lifecycle::parse_seat_lifecycle_state;
pub use manual_context_compaction::{
    AdmitManualContextCheckpointInput, ChatHistorySource, ManualContextCheckpointAdmission,
    ManualContextCheckpointIntent, ManualContextCheckpointReceipt, ManualContextCheckpointRequest,
    ManualContextCheckpointRequestInput, ManualContextCheckpointSourceSnapshot,
    ManualContextCheckpointTranscriptSummary,
};
/// Bounded project-scoped Active-work candidates and their durable read cursor.
pub use project_active_work::{
    MAX_PROJECT_ACTIVE_WORK_ITEMS, PendingWorkObligations, ProjectActiveWorkCandidate,
    ProjectActiveWorkPage,
};
pub use project_definition::{
    ImportProjectDefinition, ImportProjectDefinitionMission, ImportProjectDefinitionPod,
    ImportProjectDefinitionSeat, ImportProjectDefinitionSlice, PortableDefinitionEntity,
    PortableProjectDefinitionSources, PortableSourceReference, ProjectDefinitionImportOutcome,
};
pub use project_lead::{ProjectLeadDesignation, ProjectLeadProvision, ProjectLeadState};
pub use project_lead_work::{
    CreateHostDelegatedProjectLeadWorkInput, CreateProjectLeadWorkInput, literal_project_name_match,
};
pub use project_list_events::{MAX_PROJECT_LIST_CHANGE_PAGE_SIZE, ProjectListChangePage};
pub use project_mutation::{
    ProjectMutationAfterImage, ProjectMutationCapture, ProjectMutationRound,
    ProjectMutationSnapshot, ProjectMutationSnapshotState,
};
pub(crate) use receipts::{
    attach_work_evidence_payload_hash, complete_work_with_evidence_payload_hash, payload_hash,
    replay_receipt, save_receipt,
};
pub(crate) use run_state::{
    attempt_state_text, is_queue_less_execution_task, load_run_context, load_unsettled_effects,
    parse_attempt_state, parse_effect_state, parse_run_state, run_state_text,
    validate_completed_outcome_attempt_fence, validate_run_attempt_fence, validate_run_owner,
    validate_run_owner_fence, validate_run_owner_fence_for_attempt_start,
    validate_run_recovery_fence, validate_run_terminal_fence,
};
pub(crate) use work_validation::{
    increment_work_revision, insert_work_evidence, load_work_artifacts, parse_queue_item_state,
    task_event_scope, validate_evidence_obligation, validate_handoff_target_membership,
    validate_scope_parents, validate_seat_membership, validate_unblocked_pending_obligation,
    validate_work_not_cancelled, validate_work_revision, work_scope,
};
// Stable read DTOs for the project mission and slice tree.
pub use project_tree::{ProjectMission, ProjectMissionSnapshot, ProjectSlice};
use project_work::MAX_PROJECT_ROSTER_LIMIT;
pub use project_work::{
    CreateMissionInput, CreateSliceInput, CreateWorkInput, PodRecord, ProjectListItem,
    ProjectListPage, ProjectListSnapshot, ProjectRecord, ProjectRoster, QueueItemState, SeatRecord,
    WorkAcceptanceRecord, WorkCancellationRecord, WorkEvidenceRecord, WorkHandoffRecord,
    WorkObligationRecord, WorkOutcomeRecord, WorkSnapshot,
};
pub use routine::{
    AdmitScheduledOccurrenceInput, AdmitScheduledOccurrenceOutcome, CreateRoutineInput,
    DeleteOwnRoutineInput, DeleteRoutineInput, EditRoutineInput, RoutineLastRun,
    RoutineLastRunState, RoutineListItem, RoutineListPage, RoutineSchedulerPage,
    RunRoutineNowInput, RunRoutineNowOutcome, ScheduledOccurrenceHistory, SetRoutinePausedInput,
};
pub use seat_model::{SeatModelAdmission, SeatModelSelectionReceipt};
pub use seat_turn::SeatTurnLimit;
pub use seat_view::{
    AcquireSeatControlInput, AcquireSeatControlResult, EnsureNativeSeatInput,
    EnsureNativeSeatReceipt, HeldDeliveryCursor, HeldDeliveryInput, HeldDeliveryPage,
    HeldGenerateAdmission, ReleaseSeatControlInput, RequestSeatControlInput,
    RetireHeldDeliveryInput, SeatControlStatus, SeatMessageAdmissionInput, SeatTranscriptRunSource,
};
use seat_view::{
    current_control_revision, seat_message_hold_reason, timestamp_text,
    validate_expected_generation, validate_project_seat,
};
pub use seat_working_directory::{SeatWorkingDirectoryReceipt, SetSeatWorkingDirectoryForRunInput};
pub use team_composition::{CreatePodInput, RenamePodInput, SetSeatPodInput};
pub use todo::{ReplaceSeatTodoPlanInput, SeatTodoPlanCommit};
pub use tool_activity::RecordToolCallNotDispatchedInput;
pub use user_model::{
    AdvanceUserBehaviorCursorInput, CorrectUserModelEvidenceInput, EvidenceEpisodePage,
    EvidencePageCursor, ModelSourcePage, ModelSourcePageCursor, RecordEvidenceInput,
    RegisterModelSourceInput, RemoveModelSourceInput, ReplaceUserModelInput,
    SetLearningControlsInput, UserBehaviorCursor, UserModelSnapshot,
};
pub use wake_commands::{WakeClaim, WakeFailure, WakeStopReason};
pub(crate) use wake_commands::{
    WakeClaimCommandReceipt, parse_wake_failure, parse_wake_stop_reason,
};
pub use wake_queries::{DueWakePage, MAX_DUE_WAKE_PAGE_SIZE};
pub use work_creation::CreateTaskWithInput;
pub use work_outcome::{
    MAX_WORK_OUTCOME_BYTES, MAX_WORK_OUTCOME_EVIDENCE_REFS, WorkCancellationReplayInput,
    WorkOutcomeReplayInput,
};

const SQLITE_MIN_VERSION: i32 = 3_051_003;
const MAX_PROJECT_LIST_LIMIT: usize = 500;
/// Current SQLite schema version used by the Store.
pub const CURRENT_SCHEMA_VERSION: i64 = 57;
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const COORDINATOR_LOCK_WAIT: Duration = Duration::from_millis(500);
const COORDINATOR_LOCK_RETRY_INTERVAL: Duration = Duration::from_millis(10);

type HandoffQueueRow = (String, String, String, Option<String>, Option<String>);

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("invalid usage page limit or cursor scope")]
    InvalidUsageCursor,
    #[error("project changed since the usage page was read; restart without --after")]
    StaleUsageCursor,
    #[error(
        "This Hull data folder is already in use. Close the other Hull window or choose another data folder."
    )]
    CoordinatorAlreadyRunning,
    #[error(
        "This data folder was created by a different Hull version. Use a matching version or choose another data folder."
    )]
    SchemaVersionMismatch,
    #[error("Hull needs a newer local database library. Update Hull, then try again.")]
    SqliteTooOld { found: String },
    #[error(
        "Hull could not access its local data. Check that the data folder is available, then try again."
    )]
    Sqlite(#[from] rusqlite::Error),
    #[error("Hull could not access a local file. Check that it is available, then try again.")]
    Io(#[from] std::io::Error),
    #[error(
        "Hull could not read or save local data. Check that the data folder is available, then try again."
    )]
    Serialization(#[from] serde_json::Error),
    #[error(
        "Hull could not access its local data. Check that the data folder is available, then try again."
    )]
    Poisoned,
    #[error("command ID was previously used with a different payload")]
    CommandPayloadConflict,
    #[error("host conversation turn is invalid or has an incompatible state")]
    InvalidHostConversation,
    #[error("project does not exist")]
    ProjectNotFound,
    #[error(
        "project name must be non-empty, contain no control characters, and be at most 128 characters"
    )]
    InvalidProjectName,
    #[error("project root must be an absolute UTF-8 path")]
    InvalidProjectRoot,
    #[error("handoff context is invalid or exceeds its limits")]
    InvalidHandoffContext,
    #[error("selected handoff evidence is not attached to the source obligation")]
    InvalidHandoffEvidence,
    #[error("portable project definition conflicts with the local project or existing IDs")]
    ProjectDefinitionConflict,
    #[error("portable source reference changed since it was read")]
    SourceRevisionChanged,
    #[error("portable project definition contains invalid or duplicate graph data")]
    InvalidProjectDefinition,
    #[error("project is archived")]
    ProjectArchived,
    #[error("reorder target must be a different active project")]
    InvalidProjectOrderTarget,
    #[error("seat already exists")]
    SeatAlreadyExists,
    #[error("seat role must be a non-empty descriptive value of at most 128 characters")]
    InvalidSeatRole,
    #[error("seat does not belong to the requested project")]
    SeatNotFound,
    #[error("project lead designation is malformed or points outside its project")]
    InvalidProjectLeadDesignation,
    #[error("project has no active lead designation")]
    ProjectLeadUnavailable,
    #[error("project lead designation changed before the command was applied")]
    ProjectLeadChanged,
    #[error("project lead can only be restored after revocation")]
    ProjectLeadNotRevoked,
    #[error("pod does not belong to the requested project")]
    PodNotFound,
    #[error("pod ID already exists")]
    PodAlreadyExists,
    #[error("pod name already exists in the project")]
    PodNameAlreadyExists,
    #[error(
        "pod name must be non-empty, contain no control characters, and be at most 128 characters"
    )]
    InvalidPodName,
    #[error("seat turn limit must be greater than zero")]
    InvalidSeatTurnLimit,
    #[error("seat model route identifier is invalid")]
    InvalidSeatModelRoute,
    #[error("mission does not belong to the requested project")]
    MissionNotFound,
    #[error("slice does not belong to the requested mission and project")]
    SliceNotFound,
    #[error("task does not have a W2a work intent")]
    WorkNotFound,
    #[error("task has no executable work input")]
    WorkExecutionInputNotFound,
    #[error("work execution input is not authorized for this actor")]
    WorkExecutionInputNotAuthorized,
    #[error("work execution input is invalid for the requested project")]
    InvalidWorkExecutionInput,
    #[error("work outcome needs bounded nonblank text and valid evidence")]
    InvalidWorkOutcomeInput,
    #[error("work already has a cancellation declaration")]
    WorkAlreadyCancelled,
    #[error("work execution input pin changed before admission")]
    WorkExecutionInputChanged,
    #[error("work obligation does not belong to the task")]
    WorkObligationNotFound,
    #[error("work obligation is blocked")]
    WorkBlocked,
    #[error("work evidence does not match an attached artifact")]
    WorkEvidenceMismatch,
    #[error("work has already been accepted or its intent is immutable")]
    WorkAlreadyAccepted,
    #[error("work obligation chain is not complete")]
    WorkIncomplete,
    #[error("held delivery ID is already assigned to another command")]
    HeldDeliveryConflict,
    #[error("held delivery does not exist")]
    HeldDeliveryNotFound,
    #[error("held-delivery cursor is not valid for this project and seat")]
    InvalidHeldDeliveryCursor,
    #[error("transcript cursor is not valid for this project and run")]
    InvalidTranscriptCursor,
    #[error("transcript sequence contains a gap within the requested snapshot")]
    TranscriptGap,
    #[error("task does not exist")]
    TaskNotFound,
    #[error("queue item does not exist")]
    QueueItemNotFound,
    #[error("queue item is not active")]
    QueueItemNotActive,
    #[error("queue item owner does not match the command")]
    WrongOwner,
    #[error("owner fence is stale or expired")]
    StaleFence,
    #[error("handoff source and successor must differ")]
    SelfHandoff,
    #[error("handoff must transfer to a different seat")]
    SameOwnerHandoff,
    #[error("close reason and successor do not agree")]
    InvalidCloseSuccessor,
    #[error("snapshot or event query exceeded the configured limit")]
    LimitExceeded,
    #[error("due-wake cursor does not belong to the requested project")]
    WakeCursorInvalid,
    #[error(
        "Hull could not read some saved project data. Check that the data folder is available, then try again."
    )]
    MalformedRecord,
    #[error("{context}")]
    Caused {
        context: Box<StoreError>,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync + 'static>,
    },
    #[error("run does not exist")]
    RunNotFound,
    #[error("attempt does not exist")]
    AttemptNotFound,
    #[error("effect does not exist")]
    EffectNotFound,
    #[error("run or attempt is not in a state that permits this operation")]
    InvalidTransition,
    #[error("effect has not been admitted for dispatch")]
    EffectNotDispatched,
    #[error("effect already has a different terminal outcome")]
    EffectOutcomeConflict,
    #[error("tool-call activity already has a conflicting outcome")]
    ToolActivityConflict,
    #[error("route configuration revision is not pinned by the run")]
    UnpinnedRouteRevision,
    #[error("usage report key already contains a conflicting revision")]
    UsageConflict,
    #[error("staged-write command does not exist")]
    StagedWriteNotFound,
    #[error("staged-write path or root is invalid")]
    InvalidStagedWritePath,
    #[error("staging file conflicts with an existing file")]
    StageFileConflict,
    #[error("project mutation snapshot context is invalid")]
    InvalidProjectMutation,
    #[error("project file is larger than the 8 MiB undo snapshot limit")]
    ProjectMutationFileTooLarge,
    #[error("wake intent does not exist or is not eligible")]
    WakeNotEligible,
    #[error("wake is already claimed by another live owner")]
    WakeAlreadyClaimed,
    #[error("stored revision does not match the caller's expected revision")]
    RevisionConflict,
    #[error("a human control lease is active")]
    HumanControlActive,
    #[error("automatic admission is blocked by seat control")]
    ControlBlocked,
    #[error("seat has active work, a pending obligation, reconciliation, or live control claim")]
    LifecycleBlocked,
    #[error("decision request is invalid for initial persistence")]
    InvalidDecisionState,
    #[error("decision does not exist in the authorized project scope")]
    DecisionNotFound,
    #[error("decision ID already exists")]
    DecisionAlreadyExists,
    #[error("decision route or answer actor is not authorized")]
    DecisionNotAuthorized,
    #[error("decision blocker pin is stale")]
    DecisionBlockerChanged,
    #[error("decision inbox/history/outbox cursor is invalid for this query context")]
    InvalidDecisionCursor,
    #[error("project-list event cursor is invalid or no longer present in the shared journal")]
    InvalidProjectListCursor,
    #[error("decision payload is invalid")]
    InvalidDecision,
    #[error("routine definition or occurrence is invalid")]
    InvalidRoutine,
    #[error("routine ID already exists")]
    RoutineAlreadyExists,
    #[error("routine does not exist in the requested project")]
    RoutineNotFound,
    #[error("a caller-supplied routine run identifier is already in use")]
    RoutineRunIdentifierConflict,
    #[error("away policy transition conflicts with the current state")]
    AwayPolicyConflict,
    #[error("presence changes require the user actor")]
    PresenceNotAuthorized,
    #[error("automatic decision answers require the user to be away")]
    AutonomyNotEnabled,
    #[error("away interval does not exist")]
    AwayIntervalNotFound,
    #[error("briefings require the user actor")]
    BriefingNotAuthorized,
    #[error("user-model mutation is not authorized for this actor or fence")]
    UserModelNotAuthorized,
    #[error("user-behavior cursor is missing; source registration must be retried")]
    UserBehaviorCursorMissing,
    #[error("user model does not exist")]
    UserModelNotFound,
    #[error("user-model identity is already bound to a different scope")]
    UserModelScopeConflict,
    #[error("user-model page cursor is invalid for this model, scope, or pinned boundary")]
    InvalidUserModelCursor,
    #[error("todo plan is invalid")]
    InvalidTodoPlan,
    #[error("todo plan exceeds the saved-plan byte limit")]
    TodoPlanTooLarge,
    #[error("todo plan access is not authorized for this actor")]
    TodoNotAuthorized,
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct PoisonedStoreMutex(String);

impl StoreError {
    /// Attaches the original typed failure while preserving the existing context text.
    pub fn caused<E>(context: Self, source: E) -> Self
    where
        E: std::error::Error + Send + Sync + 'static,
    {
        Self::Caused {
            context: Box::new(context),
            source: Box::new(source),
        }
    }

    /// Reports whether this error, including a source-wrapped error, has the requested category.
    #[must_use]
    pub fn is_kind(&self, expected: &Self) -> bool {
        fn base(error: &StoreError) -> &StoreError {
            match error {
                StoreError::Caused { context, .. } => base(context),
                error => error,
            }
        }

        std::mem::discriminant(base(self)) == std::mem::discriminant(base(expected))
    }
}

#[derive(Clone)]
pub struct Store {
    inner: Arc<StoreInner>,
}

struct StoreInner {
    connection: Mutex<Connection>,
    _coordinator_lock: File,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CommitReceipt {
    pub command_id: CommandId,
    pub first_cursor: Option<EventCursor>,
    pub last_cursor: Option<EventCursor>,
    pub task: Option<TaskId>,
    pub queue_item: Option<QueueItemId>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct QueueItemSnapshot {
    pub id: QueueItemId,
    pub task: TaskId,
    pub owner: SeatId,
    pub state: String,
    pub predecessor: Option<QueueItemId>,
    pub successor: Option<QueueItemId>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TaskSnapshot {
    pub id: TaskId,
    pub title: String,
    pub queue_items: Vec<QueueItemSnapshot>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SnapshotWithCursor {
    pub project: ProjectId,
    pub cursor: EventCursor,
    pub tasks: Vec<TaskSnapshot>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EventPage {
    pub events: Vec<EventEnvelope>,
    pub next_cursor: EventCursor,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WakeIntent {
    pub id: WakeId,
    pub project: ProjectId,
    pub task: TaskId,
    pub target: SeatId,
    pub state: WakeState,
    pub attempts: u32,
    pub revision: u64,
    pub next_attempt_at: Option<Timestamp>,
    pub last_failure: Option<WakeFailure>,
    #[serde(default)]
    pub stop_reason: Option<WakeStopReason>,
    #[serde(default)]
    pub continuation_context: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LifecyclePreconditions {
    pub expected_snapshot_cursor: EventCursor,
    pub expected_control_revision: u64,
    pub now: Timestamp,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatLifecycleRecord {
    pub project: ProjectId,
    pub seat: SeatId,
    pub state: SeatLifecycleState,
    pub last_activity_utc: Timestamp,
    pub source_revision: SourceRevision,
    pub revision: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PendingStagedWrite {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub root_identity: String,
    pub run: RunId,
    pub path: ProjectRelativePath,
    pub expected_hash: Option<ContentHash>,
    pub new_hash: ContentHash,
    pub owner_fence: OwnerFence,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HumanControlLease {
    pub project: ProjectId,
    pub seat: SeatId,
    pub generation: Generation,
    pub control_revision: u64,
    pub expires_at: Timestamp,
}

/// Durable human-control revision, including revoked or expired lease tombstones.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HumanControlLeaseRecord {
    pub project: ProjectId,
    pub seat: SeatId,
    pub generation: Option<Generation>,
    pub control_revision: u64,
    pub expires_at: Option<Timestamp>,
    pub revoked: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FileWriteReceipt {
    pub command_id: CommandId,
    pub path: ProjectRelativePath,
    pub new_hash: ContentHash,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StagedWriteRecord {
    pub command_id: CommandId,
    pub path: ProjectRelativePath,
    pub status: FileWriteStatus,
    pub new_hash: ContentHash,
    pub observed_hash: Option<ContentHash>,
    pub conflict_reason: Option<FileWriteConflictReason>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    pub context: RunContext,
    pub state: RunState,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AttemptRecord {
    pub run: RunId,
    pub attempt: AttemptId,
    pub state: AttemptState,
    pub route: AttemptRouteSnapshot,
    pub owner: OwnerFence,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EffectRecord {
    pub run: RunId,
    pub attempt: AttemptId,
    pub effect: EffectId,
    pub call: ToolCallId,
    pub tool_name: String,
    pub arguments_hash: ContentHash,
    pub state: EffectState,
    pub outcome: Option<ToolOutcome>,
    pub dispatch_fence: Option<OwnerFence>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectState {
    Intent,
    Dispatched,
    Settled,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecoverySnapshot {
    pub project: ProjectId,
    pub cursor: EventCursor,
    pub runs: Vec<RunRecord>,
    pub attempts: Vec<AttemptRecord>,
    pub effects: Vec<EffectRecord>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StartupSnapshot {
    pub project: ProjectId,
    pub cursor: EventCursor,
    pub runs: Vec<RunRecord>,
    pub attempts: Vec<AttemptRecord>,
    pub unsettled_effects: Vec<EffectRecord>,
    pub obligations: Vec<QueueItemSnapshot>,
    pub wakes: Vec<WakeIntent>,
    pub owners: Vec<OwnerLease>,
    pub seats: Vec<SeatLifecycleRecord>,
    pub human_control_leases: Vec<HumanControlLeaseRecord>,
    #[serde(default)]
    pub staged_writes: Vec<PendingStagedWrite>,
}

/// Retry-only state needed to distinguish a new generation from a replay or interrupted run.
///
/// Unlike [`StartupSnapshot`], this reads only the requested run, the requested attempt if it
/// exists, and that run's latest attempt. It is not a project-wide startup or recovery snapshot.
#[derive(Clone, Debug, PartialEq)]
pub struct GenerationRetrySnapshot {
    pub run: Option<RunRecord>,
    pub requested_attempt: Option<AttemptRecord>,
    pub latest_attempt: Option<AttemptRecord>,
}

/// Complete startup-recovery inputs collected from one SQLite read transaction.
///
/// Runs and attempts contain only active recovery candidates. Every run and attempt row is still
/// parsed while scanning, so malformed persisted state fails the complete read rather than being
/// hidden by filtering. Unsettled intents, dispatches, and unknown effect states are represented by
/// their run IDs so recovery does not interrupt those runs. A terminal `ToolOutcome::Unknown` is
/// stored as a settled outcome and remains in effect history for same-run replay protection, but
/// does not block recovery or new project work. Pending mutation snapshots are summarized
/// separately so Runtime can fail closed before changing run state.
#[derive(Clone, Debug)]
pub struct StartupRecoverySnapshot {
    pub runs: Vec<RunRecord>,
    pub attempts: Vec<AttemptRecord>,
    pub unsettled_effect_runs: std::collections::HashSet<RunId>,
    pub owners: Vec<StartupRecoveryOwner>,
    pub staged_writes: Vec<PendingStagedWrite>,
    pub pending_project_mutation_snapshots: bool,
}

/// Owner lease identity needed to decide whether a running process still owns recovery work.
#[derive(Clone, Debug)]
pub struct StartupRecoveryOwner {
    pub fence: OwnerFence,
    pub holder: String,
    pub expires_at: Timestamp,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeState {
    Pending,
    Delivered,
    Stopped,
}

fn start_attempt_in_transaction(
    transaction: &rusqlite::Transaction<'_>,
    command_id: CommandId,
    run: RunId,
    attempt: AttemptId,
    route: &AttemptRouteSnapshot,
    admission: AttemptAdmission,
    receipt_hash: &ContentHash,
) -> Result<(CommitReceipt, RunContext), StoreError> {
    let AttemptAdmission {
        fence,
        initial_dispatch_certainty,
    } = admission;
    let (project, retrying_interrupted_run) =
        validate_run_owner_fence_for_attempt_start(transaction, run, fence)?;
    seat_view::ensure_automatic_admission(transaction, project, fence.seat, Timestamp::now())?;
    let context = load_run_context(transaction, run)?;
    let task = context.task;
    if !is_queue_less_execution_task(transaction, task)? {
        validate_unblocked_pending_obligation(transaction, task, fence.seat)?;
    }
    if !context.sources.contains(&route.source_revision) {
        return Err(StoreError::UnpinnedRouteRevision);
    }
    let existing: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND attempt_id=?2)",
        params![run.to_string(), attempt.to_string()],
        |row| row.get(0),
    )?;
    if existing {
        return Err(StoreError::InvalidTransition);
    }
    let has_unsettled_effect: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM effects WHERE run_id=?1 AND state IN ('intent','dispatched','unknown'))",
        [run.to_string()],
        |row| row.get(0),
    )?;
    if has_unsettled_effect {
        return Err(StoreError::InvalidTransition);
    }
    let has_running_attempt: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND state='running')",
        [run.to_string()],
        |row| row.get(0),
    )?;
    if has_running_attempt {
        return Err(StoreError::InvalidTransition);
    }
    let mut first_cursor = None;
    if retrying_interrupted_run {
        first_cursor = Some(restart_interrupted_run(
            transaction,
            command_id,
            run,
            &context,
            project,
            fence.seat,
        )?);
    }
    insert_running_attempt(
        transaction,
        run,
        attempt,
        route,
        fence,
        initial_dispatch_certainty,
    )?;
    let pinned = transaction.execute(
        "UPDATE runs SET current_attempt_id=?2 WHERE id=?1 AND state='running'",
        params![run.to_string(), attempt.to_string()],
    )?;
    if pinned != 1 {
        return Err(StoreError::InvalidTransition);
    }
    let cursor = append_event(
        transaction,
        &context.scope,
        AggregateId::Attempt(attempt),
        1,
        command_id,
        Actor::Seat(fence.seat),
        DomainEvent::AttemptTransitioned {
            run,
            attempt,
            state: AttemptState::Running,
            failure_detail: None,
        },
    )?;
    let receipt = CommitReceipt {
        command_id,
        first_cursor: Some(first_cursor.unwrap_or(cursor)),
        last_cursor: Some(cursor),
        task: Some(context.task),
        queue_item: None,
    };
    save_receipt(transaction, receipt_hash, &receipt)?;
    Ok((receipt, context))
}

#[derive(Clone, Copy)]
struct AttemptAdmission {
    fence: OwnerFence,
    initial_dispatch_certainty: Option<&'static str>,
}

fn restart_interrupted_run(
    transaction: &rusqlite::Transaction<'_>,
    command_id: CommandId,
    run: RunId,
    context: &RunContext,
    project: ProjectId,
    seat: SeatId,
) -> Result<EventCursor, StoreError> {
    let has_interrupted_attempt: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND state='interrupted')",
        [run.to_string()],
        |row| row.get(0),
    )?;
    if !has_interrupted_attempt {
        return Err(StoreError::InvalidTransition);
    }
    let changed = transaction.execute(
        "UPDATE runs SET state='running' WHERE id=?1 AND state='interrupted'",
        [run.to_string()],
    )?;
    if changed != 1 {
        return Err(StoreError::InvalidTransition);
    }
    let task = context.task;
    routine::occurrence_started(transaction, project, task, run, Timestamp::now())?;
    append_event(
        transaction,
        &context.scope,
        AggregateId::Run(run),
        next_aggregate_version(transaction, "run", &run.to_string())?,
        command_id,
        Actor::Seat(seat),
        DomainEvent::RunTransitioned {
            run,
            state: RunState::Running,
        },
    )
}

fn insert_running_attempt(
    transaction: &rusqlite::Transaction<'_>,
    run: RunId,
    attempt: AttemptId,
    route: &AttemptRouteSnapshot,
    fence: OwnerFence,
    dispatch_certainty: Option<&'static str>,
) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT INTO attempts(run_id,attempt_id,state,route_json,owner_seat,owner_generation,provider_dispatch_certainty) VALUES(?1,?2,'running',?3,?4,?5,?6)",
        params![
            run.to_string(),
            attempt.to_string(),
            serde_json::to_string(route)?,
            fence.seat.to_string(),
            i64::try_from(fence.generation.get()).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            dispatch_certainty,
        ],
    )?;
    Ok(())
}

impl Store {
    /// Checks that an exact owner generation remains current and unexpired at `now`.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::StaleFence`] if the generation is no longer current or has expired,
    /// or a database/record error.
    pub fn validate_owner(&self, fence: OwnerFence, now: Timestamp) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let row: Option<(i64, String)> = connection
                .query_row(
                    "SELECT generation,expires_at FROM owner_leases WHERE seat_id=?1",
                    [fence.seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((generation, expires_at)) = row else {
                return Err(StoreError::StaleFence);
            };
            let expires_at = parse_timestamp(&expires_at)?;
            if u64::try_from(generation)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?
                != fence.generation.get()
                || expires_at.as_utc() <= now.as_utc()
            {
                return Err(StoreError::StaleFence);
            }
            Ok(())
        })
    }

    #[track_caller]
    fn with_connection<T>(
        &self,
        operation: impl FnOnce(&mut MutexGuard<'_, Connection>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let mut connection = self.inner.connection.lock().map_err(|source| {
            StoreError::caused(StoreError::Poisoned, PoisonedStoreMutex(source.to_string()))
        })?;
        let hold_started = Instant::now();
        let result = operation(&mut connection);
        let held_for = hold_started.elapsed();
        if held_for >= Duration::from_secs(1) {
            let caller = std::panic::Location::caller();
            tracing::warn!(
                held_for = ?held_for,
                caller_file = caller.file(),
                caller_line = caller.line(),
                "Store connection mutex held for at least one second"
            );
        }
        result
    }
}

fn validate_project_exists(
    transaction: &Transaction<'_>,
    project: ProjectId,
) -> Result<(), StoreError> {
    let exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
        [project.to_string()],
        |row| row.get(0),
    )?;
    if exists {
        Ok(())
    } else {
        Err(StoreError::ProjectNotFound)
    }
}

fn normalize_project_name(name: &str) -> Result<String, StoreError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 128 || name.chars().any(char::is_control) {
        return Err(StoreError::InvalidProjectName);
    }
    Ok(name.to_owned())
}

fn project_receipt(command_id: CommandId, cursor: Option<EventCursor>) -> CommitReceipt {
    CommitReceipt {
        command_id,
        first_cursor: cursor,
        last_cursor: cursor,
        task: None,
        queue_item: None,
    }
}

fn to_sql_conversion_error(error: StoreError) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error))
}

fn next_aggregate_version(
    transaction: &Transaction<'_>,
    kind: &str,
    id: &str,
) -> Result<u64, StoreError> {
    let version: Option<i64> = transaction.query_row(
        "SELECT MAX(json_extract(payload,'$.aggregate_version')) FROM events WHERE json_extract(payload,'$.aggregate.kind')=?1 AND json_extract(payload,'$.aggregate.id')=?2",
        params![kind, id],
        |row| row.get(0),
    )?;
    u64::try_from(
        version
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(StoreError::MalformedRecord)?,
    )
    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

fn set_owner_lease(
    transaction: &Transaction<'_>,
    seat: SeatId,
    holder: &str,
    expires_at: Timestamp,
    generation: i64,
) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT INTO owner_leases(seat_id,generation,holder,expires_at) VALUES(?1,?2,?3,?4) ON CONFLICT(seat_id) DO UPDATE SET generation=excluded.generation,holder=excluded.holder,expires_at=excluded.expires_at",
        params![seat.to_string(), generation, holder, expires_at.as_utc().to_rfc3339()],
    )?;
    Ok(())
}

fn is_unexpired(expiry: &str, now: chrono::DateTime<chrono::Utc>) -> bool {
    chrono::DateTime::parse_from_rfc3339(expiry)
        .is_ok_and(|expiry| expiry.with_timezone(&chrono::Utc) > now)
}

fn parse_wake_state(value: &str) -> Result<WakeState, StoreError> {
    match value {
        "pending" => Ok(WakeState::Pending),
        "delivered" => Ok(WakeState::Delivered),
        _ => Err(StoreError::MalformedRecord),
    }
}

fn parse_timestamp(value: &str) -> Result<Timestamp, StoreError> {
    let parsed = chrono::DateTime::parse_from_rfc3339(value)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    Ok(Timestamp::from_utc(parsed.with_timezone(&chrono::Utc)))
}

fn parse_id<T: for<'de> Deserialize<'de>>(value: &str) -> Result<T, StoreError> {
    Ok(serde_json::from_value(serde_json::Value::String(
        value.to_owned(),
    ))?)
}

#[cfg(test)]
mod journal_scope_store_tests {
    use super::*;
    use hull_core::{AwayIntervalId, AwayPolicyEvent, AwayPolicyRevision, JournalScope};

    #[test]
    fn owner_global_event_round_trips_in_shared_log_and_is_hidden_from_project_reads() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("journal.sqlite3");
        let project = ProjectId::new();
        let store = Store::open(&path).unwrap();
        let project_receipt = store
            .create_project(CommandId::new(), project, "Journal scope test")
            .unwrap();

        let revision = AwayPolicyRevision::new(2).unwrap();
        let interval = AwayIntervalId::new();
        let global_cursor = store
            .with_connection(|connection| {
                let transaction = connection.transaction()?;
                let cursor = append_event_with_scope(
                    &transaction,
                    JournalScope::OwnerGlobal,
                    AggregateId::AwayPolicy,
                    revision.get(),
                    CommandId::new(),
                    Actor::System,
                    DomainEvent::AwayPolicyChanged {
                        change: AwayPolicyEvent::AwayStarted {
                            interval,
                            policy_revision: revision,
                        },
                    },
                )?;
                transaction.commit()?;
                Ok(cursor)
            })
            .unwrap();
        assert!(global_cursor > project_receipt.last_cursor.unwrap());
        drop(store);

        let reopened = Store::open(&path).unwrap();
        let page = reopened
            .events_after(project, EventCursor::ZERO, 100)
            .unwrap();
        assert_eq!(page.events.len(), 1);
        assert_eq!(page.events[0].cursor, project_receipt.last_cursor.unwrap());
        assert_eq!(page.next_cursor, project_receipt.last_cursor.unwrap());
        assert!(matches!(&page.events[0].scope, JournalScope::Project(_)));

        reopened
            .with_connection(|connection| {
                let (project_id, payload): (Option<String>, String) = connection.query_row(
                    "SELECT project_id,payload FROM events WHERE cursor=?1",
                    [i64::try_from(global_cursor.get()).unwrap()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
                assert_eq!(project_id, None);
                let envelope: EventEnvelope = serde_json::from_str(&payload)?;
                assert_eq!(envelope.cursor, global_cursor);
                assert_eq!(envelope.scope, JournalScope::OwnerGlobal);
                assert_eq!(envelope.actor, Actor::System);
                assert_eq!(envelope.aggregate, AggregateId::AwayPolicy);
                assert_eq!(envelope.aggregate_version, revision.get());
                assert_eq!(
                    envelope.event,
                    DomainEvent::AwayPolicyChanged {
                        change: AwayPolicyEvent::AwayStarted {
                            interval,
                            policy_revision: revision,
                        },
                    }
                );
                Ok(())
            })
            .unwrap();
    }
}

#[cfg(test)]
mod store_error_display_tests {
    use super::StoreError;
    use std::error::Error as _;

    #[test]
    fn storage_errors_hide_sql_json_and_filesystem_details_but_keep_sources() {
        let sqlite = StoreError::Sqlite(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
            Some("SELECT private_value FROM private_table".to_owned()),
        ));
        let json_input = "{\"private_value\": }";
        let serialization = StoreError::Serialization(
            serde_json::from_str::<serde_json::Value>(json_input)
                .expect_err("fixture is invalid JSON"),
        );
        let filesystem = StoreError::Io(std::io::Error::other("/private/user/path"));

        for (error, private_detail) in [
            (&sqlite, "private_table"),
            (&serialization, "private_value"),
            (&filesystem, "/private/user/path"),
        ] {
            let message = error.to_string();
            assert!(message.starts_with("Hull could not"), "{message}");
            assert!(!message.contains(private_detail), "{message}");
            assert!(error.source().is_some());
        }
    }
}
