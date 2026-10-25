use fs4::{FileExt, TryLockError};
pub use hull_core::DecisionSnapshot;
pub use hull_core::SeatLifecycleState;
pub use hull_core::TranscriptRecord;
use hull_core::{
    Actor, AggregateId, ArtifactRef, AttemptId, AttemptRouteSnapshot, AttemptState, CommandId,
    ContentHash, ControlHolderId, DomainEvent, EffectId, EventCursor, EventEnvelope, EventId,
    FileWriteConflictReason, FileWriteStatus, Generation, JournalScope, MissionId, OwnerFence,
    ProjectId, ProjectRelativePath, QueueItemCloseReason, QueueItemId, RunContext, RunId, RunState,
    Scope, SeatId, SliceId, SourceRevision, TaskId, Timestamp, ToolCallId, ToolOutcome,
    UsageRecord, UsageStatus, WakeId,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use thiserror::Error;

mod away;
mod briefing;
mod decision;
mod routine;
mod seat_view;
mod user_model;
pub use decision::{
    AdvanceDecisionRouteInput, AnswerDecisionInput, CancelDecisionInput, CreateDecisionInput,
    DecisionHistoryCursor, DecisionHistoryPage, DecisionInboxAfter, DecisionInboxCursor,
    DecisionInboxFilter, DecisionInboxPage, DecisionModelProposalReceipt, DecisionNotification,
    DecisionNotificationEligibility, DecisionNotificationKind, DecisionOutboxCursor,
    DecisionOutboxPage, DecisionRecord, ProposalTerminalTransition,
    RecordDecisionModelProposalInput, TransitionDecisionModelProposalInput,
};
pub use routine::{
    AdmitScheduledOccurrenceInput, AdmitScheduledOccurrenceOutcome, CreateRoutineInput,
    DeleteRoutineInput, EditRoutineInput, RoutineLastRun, RoutineLastRunState, RoutineListItem,
    RoutineListPage, RoutineSchedulerPage, RunRoutineNowInput, RunRoutineNowOutcome,
    ScheduledOccurrenceHistory, SetRoutinePausedInput,
};
pub use seat_view::{
    AcquireSeatControlInput, AcquireSeatControlResult, EnsureNativeSeatInput,
    EnsureNativeSeatReceipt, HeldDeliveryCursor, HeldDeliveryInput, HeldDeliveryPage,
    HeldGenerateAdmission, ReleaseSeatControlInput, RequestSeatControlInput,
    RetireHeldDeliveryInput, SeatControlStatus, SeatMessageAdmissionInput,
    UpdateSeatControlOutcomeInput,
};
use seat_view::{
    current_control_revision, seat_message_hold_reason, timestamp_text,
    validate_expected_generation, validate_project_seat,
};
pub use user_model::{
    AdoptImportedEvidenceInput, CorrectUserModelEvidenceInput, EvidenceEpisodePage,
    EvidencePageCursor, ImportedEvidenceSource, ModelSourcePage, ModelSourcePageCursor,
    RecordEvidenceInput, RemoveModelSourceInput, ReplaceUserModelInput, SetLearningControlsInput,
    UserModelSnapshot,
};

const SQLITE_MIN_VERSION: i32 = 3_051_003;
const MAX_PROJECT_LIST_LIMIT: usize = 500;
/// Current SQLite schema version used by the Store.
pub const CURRENT_SCHEMA_VERSION: i64 = 22;
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const COORDINATOR_LOCK_WAIT: Duration = Duration::from_millis(500);
const COORDINATOR_LOCK_RETRY_INTERVAL: Duration = Duration::from_millis(10);

type WorkSnapshotHeaderRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
    String,
    i64,
);
type HandoffQueueRow = (String, String, String, Option<String>, Option<String>);

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("database coordinator is already running")]
    CoordinatorAlreadyRunning,
    #[error("linked SQLite {found} is below required version 3.51.3")]
    SqliteTooOld { found: String },
    #[error("database operation failed: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("filesystem operation failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization failed: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("database mutex was poisoned")]
    Poisoned,
    #[error("command ID was previously used with a different payload")]
    CommandPayloadConflict,
    #[error("project does not exist")]
    ProjectNotFound,
    #[error(
        "project name must be non-empty, contain no control characters, and be at most 128 characters"
    )]
    InvalidProjectName,
    #[error("project root must be an absolute UTF-8 path")]
    InvalidProjectRoot,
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
    #[error("database result was malformed")]
    MalformedRecord,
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
    #[error("away interval does not exist")]
    AwayIntervalNotFound,
    #[error("briefing cursor is invalid for this interval and authorization")]
    InvalidBriefingCursor,
    #[error("briefings require the user actor")]
    BriefingNotAuthorized,
    #[error("user-model mutation is not authorized for this actor or fence")]
    UserModelNotAuthorized,
    #[error("user model does not exist")]
    UserModelNotFound,
    #[error("user-model identity is already bound to a different scope")]
    UserModelScopeConflict,
    #[error("user-model page cursor is invalid for this model, scope, or pinned boundary")]
    InvalidUserModelCursor,
}

#[derive(Clone)]
pub struct Store {
    inner: Arc<StoreInner>,
}

struct StoreInner {
    connection: Mutex<Connection>,
    _coordinator_lock: File,
    path: PathBuf,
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
pub struct ProjectRecord {
    pub id: ProjectId,
    pub name: String,
    /// Canonical root for new projects. `None` is retained for legacy project rows.
    pub root: Option<PathBuf>,
    /// `None` only represents a project that predates the roster migration.
    pub created_at: Option<Timestamp>,
}

/// One persisted project in the user-visible project list.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectListItem {
    pub id: ProjectId,
    pub name: String,
    /// Canonical workspace root, absent only for projects created before roots were persisted.
    pub root: Option<PathBuf>,
    pub created_at: Option<Timestamp>,
    pub order: u64,
    /// Archived projects remain visible at the end of the list and can be restored.
    pub archived_at: Option<Timestamp>,
}

/// Bounded project list snapshot. `has_more` is explicit instead of silently hiding rows.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectListPage {
    pub projects: Vec<ProjectListItem>,
    pub next_offset: Option<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatRecord {
    pub id: SeatId,
    pub project: ProjectId,
    pub name: String,
    pub role: String,
    pub created_at: Timestamp,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectRoster {
    pub project: ProjectRecord,
    pub seats: Vec<SeatRecord>,
    pub cursor: EventCursor,
    pub has_more: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateMissionInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub mission: MissionId,
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateSliceInput {
    pub command_id: CommandId,
    pub parent: Scope,
    pub slice: SliceId,
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateWorkInput {
    pub command_id: CommandId,
    pub task: TaskId,
    pub scope: Scope,
    pub title: String,
    pub outcome: String,
    pub done_condition: String,
    pub first_obligation: QueueItemId,
    pub owner: SeatId,
    pub source_revision: Option<SourceRevision>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueItemState {
    Pending,
    Completed,
    Cancelled,
    HandedOff,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkObligationRecord {
    pub id: QueueItemId,
    pub owner: SeatId,
    pub state: QueueItemState,
    pub queue_version: u64,
    pub predecessor: Option<QueueItemId>,
    pub successor: Option<QueueItemId>,
    pub blocked_reason: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkEvidenceRecord {
    pub task: TaskId,
    pub item: QueueItemId,
    pub artifact: ArtifactRef,
    pub actor: Actor,
    pub attached_at: Timestamp,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkAcceptanceRecord {
    pub revision: u64,
    pub actor: Actor,
    pub accepted_at: Timestamp,
    pub evidence: Vec<ArtifactRef>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkSnapshot {
    pub task: TaskId,
    pub scope: Scope,
    pub title: String,
    pub outcome: String,
    pub done_condition: String,
    pub revision: u64,
    pub execution_input: Option<hull_core::WorkExecutionInputPin>,
    pub obligations: Vec<WorkObligationRecord>,
    pub evidence: Vec<WorkEvidenceRecord>,
    pub acceptance: Option<WorkAcceptanceRecord>,
    pub cursor: EventCursor,
}

const MAX_PROJECT_ROSTER_LIMIT: usize = 500;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OwnerLease {
    pub fence: OwnerFence,
    pub expires_at: Timestamp,
}

/// SHA-256 digest of the canonical version 1 Generate payload.
///
/// The Runtime computes the digest over the complete external payload. Store adds the operation
/// domain separator when persisting the command receipt.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GeneratePayloadHashV1(pub ContentHash);

/// Durable result of a Generate admission. Exact command replays return the original run context
/// and receipt with `newly_admitted` false, without changing owner generation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GenerateAdmission {
    pub receipt: CommitReceipt,
    pub context: RunContext,
    pub attempt: AttemptId,
    pub newly_admitted: bool,
}

/// Receipt-backed result of atomically admitting a new seat message or retaining it as held.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SeatMessageAdmission {
    Held {
        record: hull_core::HeldDeliveryRecord,
        receipt: CommitReceipt,
    },
    Admitted(GenerateAdmission),
}

fn expect_generate_admission(
    admission: SeatMessageAdmission,
) -> Result<GenerateAdmission, StoreError> {
    match admission {
        SeatMessageAdmission::Admitted(admission) => Ok(admission),
        SeatMessageAdmission::Held { .. } => Err(StoreError::InvalidTransition),
    }
}

/// Existing wake claim and pinned input required to admit its linked work without a new lease.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WakeGenerateAdmission {
    pub wake: WakeId,
    pub wake_revision: u64,
    pub input_revision: u64,
    pub input: ArtifactRef,
    pub fence: OwnerFence,
    pub holder: String,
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

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeFailure {
    Transient,
    TargetUnavailable,
    StaleOwner,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeStopReason {
    AttemptsExhausted,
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

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WakeClaim {
    pub lease: OwnerLease,
    pub wake: WakeId,
    pub newly_claimed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct WakeClaimCommandReceipt {
    command_id: CommandId,
    claim: WakeClaim,
    commit: CommitReceipt,
}

struct StagedWriteIntent {
    command_id: CommandId,
    project: ProjectId,
    root_identity: String,
    run: RunId,
    path: ProjectRelativePath,
    expected_hash: Option<ContentHash>,
    new_hash: ContentHash,
    scope: Scope,
    owner_fence: OwnerFence,
    settled: Option<StagedWriteRecord>,
}

enum StagedWriteInstallOutcome {
    Existing(StagedWriteRecord),
    Settle {
        status: FileWriteStatus,
        observed_hash: Option<ContentHash>,
        conflict_reason: Option<FileWriteConflictReason>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeState {
    Pending,
    Delivered,
    Stopped,
}

#[derive(Serialize)]
struct CommandPayload<T> {
    kind: &'static str,
    data: T,
}

type EffectSettlementRow = (String, Option<String>, Option<i64>, Option<String>, String);
type StagedWriteIntentRow = (
    String,
    String,
    String,
    String,
    Option<String>,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);

fn start_attempt_in_transaction(
    transaction: &rusqlite::Transaction<'_>,
    command_id: CommandId,
    run: RunId,
    attempt: AttemptId,
    route: &AttemptRouteSnapshot,
    fence: OwnerFence,
    receipt_hash: &ContentHash,
) -> Result<(CommitReceipt, RunContext), StoreError> {
    let (project, retrying_interrupted_run) =
        validate_run_owner_fence_for_attempt_start(transaction, run, fence)?;
    seat_view::ensure_automatic_admission(transaction, project, fence.seat, Timestamp::now())?;
    let context = load_run_context(transaction, run)?;
    validate_unblocked_pending_obligation(transaction, context.task, fence.seat)?;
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
    let mut first_cursor = None;
    if retrying_interrupted_run {
        let has_running_attempt: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND state='running')",
            [run.to_string()],
            |row| row.get(0),
        )?;
        let has_interrupted_attempt: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND state='interrupted')",
            [run.to_string()],
            |row| row.get(0),
        )?;
        if has_running_attempt || !has_interrupted_attempt {
            return Err(StoreError::InvalidTransition);
        }
        let changed = transaction.execute(
            "UPDATE runs SET state='running' WHERE id=?1 AND state='interrupted'",
            [run.to_string()],
        )?;
        if changed != 1 {
            return Err(StoreError::InvalidTransition);
        }
        routine::occurrence_started(transaction, project, context.task, run, Timestamp::now())?;
        first_cursor = Some(append_event(
            transaction,
            &context.scope,
            AggregateId::Run(run),
            next_aggregate_version(transaction, "run", &run.to_string())?,
            command_id,
            Actor::Seat(fence.seat),
            DomainEvent::RunTransitioned {
                run,
                state: RunState::Running,
            },
        )?);
    }
    transaction.execute(
        "INSERT INTO attempts(run_id,attempt_id,state,route_json,owner_seat,owner_generation) VALUES(?1,?2,'running',?3,?4,?5)",
        params![
            run.to_string(),
            attempt.to_string(),
            serde_json::to_string(route)?,
            fence.seat.to_string(),
            i64::try_from(fence.generation.get()).map_err(|_| StoreError::MalformedRecord)?,
        ],
    )?;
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

impl Store {
    /// Opens a local `SQLite` database and holds an exclusive coordinator lock until drop.
    ///
    /// # Errors
    ///
    /// Returns an error if the coordinator lock remains held for 500 ms, the linked `SQLite`
    /// version or durability settings are unsupported, or opening and migrating the database
    /// fails.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        Self::open_with_lock_wait(path, COORDINATOR_LOCK_WAIT)
    }

    /// Opens a local `SQLite` database, waiting up to `lock_wait` for its exclusive coordinator
    /// lock and holding that lock until drop.
    ///
    /// A zero duration makes the lock attempt immediate. Other lock errors are returned without
    /// retrying.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::CoordinatorAlreadyRunning`] if the lock remains held for `lock_wait`,
    /// the linked `SQLite` version or durability settings are unsupported, or opening and
    /// migrating the database fails.
    pub fn open_with_lock_wait(
        path: impl AsRef<Path>,
        lock_wait: Duration,
    ) -> Result<Self, StoreError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)?;
        }
        let lock_path = coordinator_lock_path(&path);
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(lock_path)?;
        acquire_coordinator_lock(&lock, lock_wait)?;

        let mut connection = Connection::open(&path)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        if rusqlite::version_number() < SQLITE_MIN_VERSION {
            return Err(StoreError::SqliteTooOld {
                found: rusqlite::version().to_owned(),
            });
        }
        connection.pragma_update(None, "foreign_keys", "ON")?;
        let foreign_keys: i64 =
            connection.pragma_query_value(None, "foreign_keys", |row| row.get(0))?;
        if foreign_keys != 1 {
            return Err(StoreError::Sqlite(rusqlite::Error::InvalidQuery));
        }
        let journal_mode: String =
            connection.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
        if !journal_mode.eq_ignore_ascii_case("wal") {
            return Err(StoreError::Sqlite(rusqlite::Error::InvalidQuery));
        }
        connection.pragma_update(None, "synchronous", "FULL")?;
        let synchronous: i64 =
            connection.pragma_query_value(None, "synchronous", |row| row.get(0))?;
        if synchronous != 2 {
            return Err(StoreError::Sqlite(rusqlite::Error::InvalidQuery));
        }
        migrate(&mut connection)?;
        Ok(Self {
            inner: Arc::new(StoreInner {
                connection: Mutex::new(connection),
                _coordinator_lock: lock,
                path,
            }),
        })
    }

    #[must_use]
    pub fn database_path(&self) -> &Path {
        &self.inner.path
    }

    #[must_use]
    pub fn linked_sqlite_version() -> &'static str {
        rusqlite::version()
    }

    /// Rechecks the durability settings on the live writer connection.
    ///
    /// # Errors
    ///
    /// Returns an error if the connection is poisoned or any required pragma is no longer set.
    pub fn verify_durability(&self) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let foreign_keys: i64 =
                connection.pragma_query_value(None, "foreign_keys", |row| row.get(0))?;
            let journal_mode: String =
                connection.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
            let synchronous: i64 =
                connection.pragma_query_value(None, "synchronous", |row| row.get(0))?;
            if foreign_keys != 1 || !journal_mode.eq_ignore_ascii_case("wal") || synchronous != 2 {
                return Err(StoreError::Sqlite(rusqlite::Error::InvalidQuery));
            }
            Ok(())
        })
    }

    /// Creates a mission in a project and records its event and receipt atomically.
    ///
    /// # Errors
    ///
    /// Returns an error if the replay payload conflicts, the project is missing, or persistence
    /// fails.
    pub fn create_mission(&self, input: CreateMissionInput) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash(
            "create_mission",
            &(input.project, input.mission, &input.name),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_project_exists(&transaction, input.project)?;
            transaction.execute(
                "INSERT INTO missions(id,project_id,name) VALUES(?1,?2,?3)",
                params![
                    input.mission.to_string(),
                    input.project.to_string(),
                    input.name
                ],
            )?;
            let scope =
                Scope::new(input.project, None, None).map_err(|_| StoreError::MalformedRecord)?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Mission(input.mission),
                1,
                input.command_id,
                Actor::User,
                DomainEvent::MissionCreated {
                    mission: input.mission,
                    name: input.name,
                },
            )?;
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: None,
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Creates a slice under an existing project mission.
    ///
    /// # Errors
    ///
    /// Returns an error if the replay payload conflicts, the parent mission is invalid, or
    /// persistence fails.
    pub fn create_slice(&self, input: CreateSliceInput) -> Result<CommitReceipt, StoreError> {
        let payload_hash =
            payload_hash("create_slice", &(&input.parent, input.slice, &input.name))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &payload_hash)? {
                return Ok(receipt);
            }
            if input.parent.mission().is_none() || input.parent.slice().is_some() {
                return Err(StoreError::MissionNotFound);
            }
            validate_scope_parents(&transaction, &input.parent)?;
            let mission = input.parent.mission().ok_or(StoreError::MissionNotFound)?;
            transaction.execute(
                "INSERT INTO slices(id,project_id,mission_id,name) VALUES(?1,?2,?3,?4)",
                params![
                    input.slice.to_string(),
                    input.parent.project().to_string(),
                    mission.to_string(),
                    input.name
                ],
            )?;
            let cursor = append_event(
                &transaction,
                &input.parent,
                AggregateId::Slice(input.slice),
                1,
                input.command_id,
                Actor::User,
                DomainEvent::SliceCreated {
                    mission,
                    slice: input.slice,
                    name: input.name,
                },
            )?;
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: None,
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Creates a task with immutable W2a intent and its first queue obligation atomically.
    ///
    /// # Errors
    ///
    /// Returns an error if the replay payload conflicts, scope ancestry or seat membership is
    /// invalid, or any database or serialization operation fails.
    pub fn create_work(&self, input: CreateWorkInput) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash(
            "create_work",
            &(
                input.task,
                &input.scope,
                &input.title,
                &input.outcome,
                &input.done_condition,
                input.first_obligation,
                input.owner,
                &input.source_revision,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_scope_parents(&transaction, &input.scope)?;
            validate_seat_membership(&transaction, input.scope.project(), input.owner)?;
            transaction.execute(
                "INSERT INTO tasks(id,project_id,title) VALUES(?1,?2,?3)",
                params![input.task.to_string(), input.scope.project().to_string(), input.title],
            )?;
            transaction.execute(
                "INSERT INTO queue_items(id,task_id,owner,state) VALUES(?1,?2,?3,'pending')",
                params![
                    input.first_obligation.to_string(),
                    input.task.to_string(),
                    input.owner.to_string()
                ],
            )?;
            transaction.execute(
                "INSERT INTO work_intents(task_id,project_id,mission_id,slice_id,outcome,done_condition,source_revision_json,revision) VALUES(?1,?2,?3,?4,?5,?6,?7,1)",
                params![
                    input.task.to_string(),
                    input.scope.project().to_string(),
                    input.scope.mission().map(|id| id.to_string()),
                    input.scope.slice().map(|id| id.to_string()),
                    input.outcome,
                    input.done_condition,
                    serde_json::to_string(&input.source_revision)?
                ],
            )?;
            let first = append_event(
                &transaction,
                &input.scope,
                AggregateId::Task(input.task),
                1,
                input.command_id,
                Actor::User,
                DomainEvent::TaskCreated {
                    task: input.task,
                    title: input.title,
                },
            )?;
            append_event(
                &transaction,
                &input.scope,
                AggregateId::QueueItem(input.first_obligation),
                1,
                input.command_id,
                Actor::User,
                DomainEvent::QueueItemCreated {
                    task: input.task,
                    item: input.first_obligation,
                    owner: input.owner,
                    predecessor: None,
                },
            )?;
            let last = append_event(
                &transaction,
                &input.scope,
                AggregateId::Task(input.task),
                2,
                input.command_id,
                Actor::User,
                DomainEvent::WorkIntentRecorded {
                    task: input.task,
                    outcome: input.outcome,
                    done_condition: input.done_condition,
                    source_revision: input.source_revision,
                },
            )?;
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(first),
                last_cursor: Some(last),
                task: Some(input.task),
                queue_item: Some(input.first_obligation),
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Creates a project-scoped task and its initial queue obligation atomically.
    ///
    /// # Errors
    ///
    /// Returns an error if the command conflicts with an earlier receipt, the project is missing,
    /// or any database or serialization operation fails.
    pub fn create_task(
        &self,
        command_id: CommandId,
        project: ProjectId,
        task: TaskId,
        title: &str,
        queue_item: QueueItemId,
        owner: SeatId,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("create_task", &(project, task, title, queue_item, owner))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
                [project.to_string()],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(StoreError::ProjectNotFound);
            }
            transaction.execute(
                "INSERT INTO tasks(id, project_id, title) VALUES (?1, ?2, ?3)",
                params![task.to_string(), project.to_string(), title],
            )?;
            transaction.execute(
                "INSERT INTO queue_items(id, task_id, owner, state) VALUES (?1, ?2, ?3, 'pending')",
                params![queue_item.to_string(), task.to_string(), owner.to_string()],
            )?;
            let scope = Scope::new(project, None, None).map_err(|_| StoreError::MalformedRecord)?;
            let start = append_event(
                &transaction,
                &scope,
                AggregateId::Task(task),
                1,
                command_id,
                Actor::User,
                DomainEvent::TaskCreated {
                    task,
                    title: title.to_owned(),
                },
            )?;
            let last = append_event(
                &transaction,
                &scope,
                AggregateId::QueueItem(queue_item),
                1,
                command_id,
                Actor::User,
                DomainEvent::QueueItemCreated {
                    task,
                    item: queue_item,
                    owner,
                    predecessor: None,
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(start),
                last_cursor: Some(last),
                task: Some(task),
                queue_item: Some(queue_item),
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Changes the blocker on one active work obligation with queue-version compare-and-swap.
    ///
    /// # Errors
    ///
    /// Returns an error for a stale receipt payload, fence, owner, obligation, or queue version.
    #[allow(clippy::needless_pass_by_value)]
    pub fn set_obligation_blocked(
        &self,
        command_id: CommandId,
        task: TaskId,
        item: QueueItemId,
        expected_queue_version: u64,
        fence: OwnerFence,
        reason: Option<String>,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash(
            "set_obligation_blocked",
            &(task, item, expected_queue_version, fence, &reason),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_fence(&transaction, fence)?;
            let row: Option<(String, String, String, String, i64, Option<String>)> = transaction
                .query_row(
                    "SELECT t.project_id,q.task_id,q.owner,q.state,q.version,q.blocked_reason FROM queue_items q JOIN tasks t ON t.id=q.task_id WHERE q.id=?1",
                    [item.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?)),
                )
                .optional()?;
            let Some((project_text, task_text, owner_text, state, version, old_reason)) = row else {
                return Err(StoreError::WorkObligationNotFound);
            };
            if parse_id::<TaskId>(&task_text)? != task {
                return Err(StoreError::WorkObligationNotFound);
            }
            if parse_id::<SeatId>(&owner_text)? != fence.seat {
                return Err(StoreError::WrongOwner);
            }
            if state != "pending" {
                return Err(StoreError::QueueItemNotActive);
            }
            let current_version = u64::try_from(version).map_err(|_| StoreError::MalformedRecord)?;
            if current_version != expected_queue_version {
                return Err(StoreError::RevisionConflict);
            }
            let project = parse_id::<ProjectId>(&project_text)?;
            let scope = work_scope(&transaction, task)?;
            if scope.project() != project {
                return Err(StoreError::ProjectNotFound);
            }
            let mut first_cursor = None;
            let mut last_cursor = None;
            if old_reason != reason {
                transaction.execute(
                    "UPDATE queue_items SET blocked_reason=?2,version=version+1 WHERE id=?1 AND version=?3",
                    params![item.to_string(), reason, version],
                )?;
                let aggregate_version = next_aggregate_version(
                    &transaction,
                    "queue_item",
                    &item.to_string(),
                )?;
                let event = match reason {
                    Some(ref reason) => DomainEvent::ObligationBlocked {
                        task,
                        item,
                        reason: reason.clone(),
                    },
                    None => DomainEvent::ObligationUnblocked { task, item },
                };
                let cursor = append_event(
                    &transaction,
                    &scope,
                    AggregateId::QueueItem(item),
                    aggregate_version,
                    command_id,
                    Actor::Seat(fence.seat),
                    event,
                )?;
                first_cursor = Some(cursor);
                last_cursor = Some(cursor);
            }
            let receipt = CommitReceipt {
                command_id,
                first_cursor,
                last_cursor,
                task: Some(task),
                queue_item: Some(item),
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Looks up an existing exact attach-evidence receipt without checking current work state.
    ///
    /// This is a read-only replay preflight, not authorization to attach evidence. The writer's
    /// transaction remains authoritative and repeats the receipt check before mutation.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::CommandPayloadConflict`] if the command ID is bound to another
    /// operation or payload, or a database/serialization error occurs.
    pub fn attach_work_evidence_receipt(
        &self,
        command_id: CommandId,
        task: TaskId,
        item: QueueItemId,
        expected_work_revision: u64,
        fence: OwnerFence,
        artifact: &ArtifactRef,
    ) -> Result<Option<CommitReceipt>, StoreError> {
        let payload_hash =
            attach_work_evidence_payload_hash(task, item, expected_work_revision, fence, artifact)?;
        self.with_connection(|connection| {
            let connection: &Connection = connection;
            replay_receipt(connection, command_id, &payload_hash)
        })
    }

    /// Attaches a verified immutable artifact reference before its obligation is closed.
    ///
    /// # Errors
    ///
    /// Returns an error if work or obligation ownership, revision, or state is invalid.
    #[allow(clippy::needless_pass_by_value)]
    pub fn attach_work_evidence(
        &self,
        command_id: CommandId,
        task: TaskId,
        item: QueueItemId,
        expected_work_revision: u64,
        fence: OwnerFence,
        artifact: ArtifactRef,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = attach_work_evidence_payload_hash(
            task,
            item,
            expected_work_revision,
            fence,
            &artifact,
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_fence(&transaction, fence)?;
            validate_work_revision(&transaction, task, expected_work_revision)?;
            validate_evidence_obligation(&transaction, task, item, fence)?;
            let scope = work_scope(&transaction, task)?;
            let cursor = insert_work_evidence(
                &transaction,
                &scope,
                command_id,
                task,
                item,
                &artifact,
                Actor::Seat(fence.seat),
            )?;
            increment_work_revision(&transaction, task, expected_work_revision)?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: Some(task),
                queue_item: Some(item),
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Looks up an existing exact work-completion receipt without checking current work state.
    ///
    /// This is a read-only replay preflight, not authorization to complete work. The writer's
    /// transaction remains authoritative and repeats the receipt check before mutation.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::CommandPayloadConflict`] if the command ID is bound to another
    /// operation or payload, or a database/serialization error occurs.
    pub fn work_completion_receipt(
        &self,
        command_id: CommandId,
        task: TaskId,
        item: QueueItemId,
        expected_work_revision: u64,
        fence: OwnerFence,
        evidence: &[ArtifactRef],
    ) -> Result<Option<CommitReceipt>, StoreError> {
        let payload_hash = complete_work_with_evidence_payload_hash(
            task,
            item,
            expected_work_revision,
            fence,
            evidence,
        )?;
        self.with_connection(|connection| {
            let connection: &Connection = connection;
            replay_receipt(connection, command_id, &payload_hash)
        })
    }

    /// Attaches final evidence and completes its active obligation in one transaction.
    ///
    /// # Errors
    ///
    /// Returns an error if the work revision, owner fence, obligation, or evidence is invalid.
    #[allow(clippy::needless_pass_by_value)]
    pub fn complete_work_with_evidence(
        &self,
        command_id: CommandId,
        task: TaskId,
        item: QueueItemId,
        expected_work_revision: u64,
        fence: OwnerFence,
        evidence: Vec<ArtifactRef>,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = complete_work_with_evidence_payload_hash(
            task,
            item,
            expected_work_revision,
            fence,
            &evidence,
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_fence(&transaction, fence)?;
            if evidence.is_empty() {
                return Err(StoreError::WorkEvidenceMismatch);
            }
            validate_work_revision(&transaction, task, expected_work_revision)?;
            validate_evidence_obligation(&transaction, task, item, fence)?;
            let scope = work_scope(&transaction, task)?;
            let mut first_cursor = None;
            for artifact in &evidence {
                let cursor = insert_work_evidence(
                    &transaction,
                    &scope,
                    command_id,
                    task,
                    item,
                    artifact,
                    Actor::Seat(fence.seat),
                )?;
                first_cursor.get_or_insert(cursor);
            }
            increment_work_revision(&transaction, task, expected_work_revision)?;
            let changed = transaction.execute(
                "UPDATE queue_items SET state='completed',version=version+1 WHERE id=?1 AND task_id=?2 AND owner=?3 AND state='pending' AND blocked_reason IS NULL",
                params![item.to_string(), task.to_string(), fence.seat.to_string()],
            )?;
            if changed != 1 {
                return Err(StoreError::QueueItemNotActive);
            }
            let queue_event_version = next_aggregate_version(
                &transaction,
                "queue_item",
                &item.to_string(),
            )?;
            let close_cursor = append_event(
                &transaction,
                &scope,
                AggregateId::QueueItem(item),
                queue_event_version,
                command_id,
                Actor::Seat(fence.seat),
                DomainEvent::QueueItemClosed {
                    task,
                    item,
                    reason: QueueItemCloseReason::Completed,
                    successor: None,
                },
            )?;
            first_cursor.get_or_insert(close_cursor);
            let receipt = CommitReceipt {
                command_id,
                first_cursor,
                last_cursor: Some(close_cursor),
                task: Some(task),
                queue_item: Some(item),
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Records the initiating User's acceptance of completed work at the expected revision.
    ///
    /// # Errors
    ///
    /// Returns an error if the actor is not User, evidence differs, work is incomplete, or the
    /// revision is stale.
    pub fn accept_work(
        &self,
        command_id: CommandId,
        task: TaskId,
        actor: Actor,
        expected_work_revision: u64,
        evidence: Vec<ArtifactRef>,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash(
            "accept_work",
            &(task, actor, expected_work_revision, &evidence),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            if actor != Actor::User {
                return Err(StoreError::WrongOwner);
            }
            if evidence.is_empty() {
                return Err(StoreError::WorkEvidenceMismatch);
            }
            validate_work_revision(&transaction, task, expected_work_revision)?;
            let scope = work_scope(&transaction, task)?;
            let last_state: String = transaction
                .query_row(
                    "SELECT state FROM queue_items WHERE task_id=?1 ORDER BY rowid DESC LIMIT 1",
                    [task.to_string()],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or(StoreError::WorkObligationNotFound)?;
            let has_pending_obligation: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM queue_items WHERE task_id=?1 AND state='pending')",
                [task.to_string()],
                |row| row.get(0),
            )?;
            if last_state != "completed" || has_pending_obligation {
                return Err(StoreError::WorkIncomplete);
            }
            let attached = load_work_artifacts(&transaction, task)?;
            if attached != evidence {
                return Err(StoreError::WorkEvidenceMismatch);
            }
            let revision = expected_work_revision
                .checked_add(1)
                .ok_or(StoreError::MalformedRecord)?;
            let accepted_at = Timestamp::now();
            transaction.execute(
                "INSERT INTO work_acceptances(task_id,revision,actor_json,accepted_at,evidence_json) VALUES(?1,?2,?3,?4,?5)",
                params![
                    task.to_string(),
                    i64::try_from(revision).map_err(|_| StoreError::MalformedRecord)?,
                    serde_json::to_string(&actor)?,
                    timestamp_text(accepted_at),
                    serde_json::to_string(&evidence)?
                ],
            )?;
            transaction.execute(
                "UPDATE work_intents SET revision=?2 WHERE task_id=?1 AND revision=?3",
                params![
                    task.to_string(),
                    i64::try_from(revision).map_err(|_| StoreError::MalformedRecord)?,
                    i64::try_from(expected_work_revision).map_err(|_| StoreError::MalformedRecord)?
                ],
            )?;
            let aggregate_version = next_aggregate_version(&transaction, "task", &task.to_string())?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Task(task),
                aggregate_version,
                command_id,
                actor,
                DomainEvent::WorkAccepted {
                    task,
                    revision,
                    evidence,
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: Some(task),
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Reads one coherent, bounded W2a work snapshot and event cursor.
    ///
    /// # Errors
    ///
    /// Returns `LimitExceeded` instead of a partial snapshot, or a typed missing-work error.
    #[allow(clippy::too_many_lines)]
    pub fn work_snapshot(
        &self,
        project: ProjectId,
        task: TaskId,
        limit: usize,
    ) -> Result<WorkSnapshot, StoreError> {
        if limit == 0 || limit > MAX_PROJECT_ROSTER_LIMIT {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let row: Option<WorkSnapshotHeaderRow> = transaction
                .query_row(
                    "SELECT t.project_id,t.title,w.mission_id,w.slice_id,w.source_revision_json,w.outcome,w.done_condition,w.revision FROM work_intents w JOIN tasks t ON t.id=w.task_id WHERE w.task_id=?1",
                    [task.to_string()],
                    |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?,row.get(6)?,row.get(7)?)),
                )
                .optional()?;
            let Some((project_text, title, mission_text, slice_text, _source_revision, outcome, done_condition, revision)) = row else {
                return Err(StoreError::WorkNotFound);
            };
            if parse_id::<ProjectId>(&project_text)? != project {
                return Err(StoreError::ProjectNotFound);
            }
            let mission = mission_text.map(|value| parse_id::<MissionId>(&value)).transpose()?;
            let slice = slice_text.map(|value| parse_id::<SliceId>(&value)).transpose()?;
            let scope = Scope::new(project, mission, slice).map_err(|_| StoreError::MalformedRecord)?;
            let mut statement = transaction.prepare(
                "SELECT id,owner,state,version,predecessor,successor,blocked_reason FROM queue_items WHERE task_id=?1 ORDER BY rowid LIMIT ?2",
            )?;
            let obligations = statement
                .query_map(params![task.to_string(), i64::try_from(limit + 1).map_err(|_| StoreError::LimitExceeded)?], |row| {
                    let state: String = row.get(2)?;
                    let version: i64 = row.get(3)?;
                    Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,state,version,row.get::<_,Option<String>>(4)?,row.get::<_,Option<String>>(5)?,row.get::<_,Option<String>>(6)?))
                })?
                .map(|row| {
                    let (id, owner, state, version, predecessor, successor, blocked_reason) = row?;
                    Ok(WorkObligationRecord {
                        id: parse_id(&id).map_err(to_sql_conversion_error)?,
                        owner: parse_id(&owner).map_err(to_sql_conversion_error)?,
                        state: parse_queue_item_state(&state).map_err(to_sql_conversion_error)?,
                        queue_version: u64::try_from(version).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(3, version))?,
                        predecessor: predecessor.map(|value| parse_id(&value).map_err(to_sql_conversion_error)).transpose()?,
                        successor: successor.map(|value| parse_id(&value).map_err(to_sql_conversion_error)).transpose()?,
                        blocked_reason,
                    })
                })
                .collect::<Result<Vec<_>, rusqlite::Error>>()?;
            if obligations.len() > limit {
                return Err(StoreError::LimitExceeded);
            }
            drop(statement);
            let mut evidence_statement = transaction.prepare(
                "SELECT item_id,artifact_json,actor_json,attached_at FROM work_evidence WHERE task_id=?1 ORDER BY rowid LIMIT ?2",
            )?;
            let evidence = evidence_statement
                .query_map(params![task.to_string(), i64::try_from(limit + 1).map_err(|_| StoreError::LimitExceeded)?], |row| {
                    Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,String>(3)?))
                })?
                .map(|row| {
                    let (item, artifact, actor, attached_at) = row?;
                    Ok(WorkEvidenceRecord {
                        task,
                        item: parse_id(&item).map_err(to_sql_conversion_error)?,
                        artifact: serde_json::from_str(&artifact).map_err(|error| rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, Box::new(error)))?,
                        actor: serde_json::from_str(&actor).map_err(|error| rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(error)))?,
                        attached_at: parse_timestamp(&attached_at).map_err(to_sql_conversion_error)?,
                    })
                })
                .collect::<Result<Vec<_>, rusqlite::Error>>()?;
            drop(evidence_statement);
            if obligations.len() + evidence.len() > limit {
                return Err(StoreError::LimitExceeded);
            }
            let acceptance: Option<(i64, String, String, String)> = transaction
                .query_row(
                    "SELECT revision,actor_json,accepted_at,evidence_json FROM work_acceptances WHERE task_id=?1",
                    [task.to_string()],
                    |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?)),
                )
                .optional()?;
            let acceptance = acceptance
                .map(|(revision, actor, accepted_at, evidence)| -> Result<_, StoreError> {
                    Ok(WorkAcceptanceRecord {
                        revision: u64::try_from(revision).map_err(|_| StoreError::MalformedRecord)?,
                        actor: serde_json::from_str(&actor)?,
                        accepted_at: parse_timestamp(&accepted_at)?,
                        evidence: serde_json::from_str(&evidence)?,
                    })
                })
                .transpose()?;
            let execution_input: Option<(i64, String)> = transaction
                .query_row(
                    "SELECT revision,artifact_json FROM work_execution_inputs WHERE task_id=?1 AND project_id=?2",
                    params![task.to_string(), project.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let execution_input = execution_input
                .map(|(revision, artifact)| -> Result<_, StoreError> {
                    Ok(hull_core::WorkExecutionInputPin {
                        revision: u64::try_from(revision).map_err(|_| StoreError::MalformedRecord)?,
                        artifact: serde_json::from_str(&artifact)?,
                    })
                })
                .transpose()?;
            let cursor = current_cursor(&transaction)?;
            transaction.commit()?;
            Ok(WorkSnapshot {
                task,
                scope,
                title,
                outcome,
                done_condition,
                revision: u64::try_from(revision).map_err(|_| StoreError::MalformedRecord)?,
                execution_input,
                obligations,
                evidence,
                acceptance,
                cursor,
            })
        })
    }

    /// Pins an explicitly authored, hash-addressed execution input to a task.
    ///
    /// Runtime verifies the artifact bytes and schema before calling this transaction. The pin
    /// itself is immutable for this revision and is replaced only by an expected-revision update.
    ///
    /// # Errors
    /// Returns an error if the actor is not the user, the task/project or work intent is missing,
    /// the expected revision is stale, the command ID conflicts, or persistence fails.
    pub fn set_work_execution_input(
        &self,
        command_id: CommandId,
        project: ProjectId,
        task: TaskId,
        actor: Actor,
        expected_revision: u64,
        artifact: ArtifactRef,
    ) -> Result<CommitReceipt, StoreError> {
        if actor != Actor::User {
            return Err(StoreError::WorkExecutionInputNotAuthorized);
        }
        let payload_hash = payload_hash(
            "set_work_execution_input_v1",
            &(project, task, actor, expected_revision, &artifact),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt::<CommitReceipt>(
                &transaction,
                command_id,
                &payload_hash,
            )? {
                return Ok(receipt);
            }
            let task_project: Option<(String, bool)> = transaction
                .query_row(
                    "SELECT t.project_id,EXISTS(SELECT 1 FROM work_intents w WHERE w.task_id=t.id) FROM tasks t WHERE t.id=?1",
                    [task.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((task_project, has_work_intent)) = task_project else {
                return Err(StoreError::TaskNotFound);
            };
            if parse_id::<ProjectId>(&task_project)? != project {
                return Err(StoreError::ProjectNotFound);
            }
            if !has_work_intent {
                return Err(StoreError::WorkNotFound);
            }
            let current: Option<i64> = transaction
                .query_row(
                    "SELECT revision FROM work_execution_inputs WHERE task_id=?1 AND project_id=?2",
                    params![task.to_string(), project.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let current_revision = current
                .map(|revision| u64::try_from(revision).map_err(|_| StoreError::MalformedRecord))
                .transpose()?
                .unwrap_or(0);
            if current_revision != expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            let revision = current_revision.checked_add(1).ok_or(StoreError::MalformedRecord)?;
            let artifact_json = serde_json::to_string(&artifact)?;
            transaction.execute(
                "INSERT INTO work_execution_inputs(task_id,project_id,revision,artifact_json)
                 VALUES(?1,?2,?3,?4)
                 ON CONFLICT(task_id) DO UPDATE SET project_id=excluded.project_id,
                    revision=excluded.revision,artifact_json=excluded.artifact_json",
                params![
                    task.to_string(),
                    project.to_string(),
                    i64::try_from(revision).map_err(|_| StoreError::MalformedRecord)?,
                    artifact_json,
                ],
            )?;
            let scope = Scope::new(project, None, None).map_err(|_| StoreError::MalformedRecord)?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Task(task),
                next_aggregate_version(&transaction, "task", &task.to_string())?,
                command_id,
                actor,
                DomainEvent::WorkExecutionInputPinned {
                    task,
                    revision,
                    artifact,
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: Some(task),
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Closes a pending queue item, creates its successor, emits ordered events and records a wake.
    ///
    /// # Errors
    ///
    /// Returns an error if the command conflicts with an earlier receipt, the fence or owner is
    /// invalid, the source is not active, or any database or serialization operation fails.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn handoff(
        &self,
        command_id: CommandId,
        task: TaskId,
        source: QueueItemId,
        successor: QueueItemId,
        from_owner: SeatId,
        to_owner: SeatId,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        if source == successor {
            return Err(StoreError::SelfHandoff);
        }
        if from_owner == to_owner {
            return Err(StoreError::SameOwnerHandoff);
        }
        if fence.seat != from_owner {
            return Err(StoreError::WrongOwner);
        }
        let wake = WakeId::new();
        let payload_hash = payload_hash(
            "handoff",
            &(task, source, successor, from_owner, to_owner, fence),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            // Receipt identity is checked before source state so retries remain valid after commit.
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_fence(&transaction, fence)?;
            let row: Option<HandoffQueueRow> = transaction
                .query_row(
                    "SELECT t.project_id, q.task_id, q.owner, q.successor, q.blocked_reason FROM queue_items q JOIN tasks t ON t.id = q.task_id WHERE q.id = ?1 AND q.state = 'pending'",
                    [source.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
                )
                .optional()?;
            let Some((project_text, task_text, owner_text, old_successor, blocked_reason)) = row else {
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM queue_items WHERE id = ?1)",
                    [source.to_string()],
                    |row| row.get(0),
                )?;
                return Err(if exists { StoreError::QueueItemNotActive } else { StoreError::QueueItemNotFound });
            };
            let project = parse_id::<ProjectId>(&project_text)?;
            if parse_id::<TaskId>(&task_text)? != task {
                return Err(StoreError::TaskNotFound);
            }
            if parse_id::<SeatId>(&owner_text)? != from_owner {
                return Err(StoreError::WrongOwner);
            }
            if old_successor.is_some() {
                return Err(StoreError::QueueItemNotActive);
            }
            if blocked_reason.is_some() {
                return Err(StoreError::WorkBlocked);
            }
            validate_handoff_target_membership(&transaction, project, task, to_owner)?;
            let target_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects p JOIN tasks t ON t.project_id=p.id WHERE p.id=?1 AND t.id=?2)",
                params![project.to_string(), task.to_string()],
                |row| row.get(0),
            )?;
            if !target_exists {
                return Err(StoreError::TaskNotFound);
            }
            transaction.execute(
                "UPDATE queue_items SET state='handed_off', successor=?2, version=version+1 WHERE id=?1 AND state='pending'",
                params![source.to_string(), successor.to_string()],
            )?;
            transaction.execute(
                "INSERT INTO queue_items(id, task_id, owner, state, predecessor) VALUES (?1, ?2, ?3, 'pending', ?4)",
                params![successor.to_string(), task.to_string(), to_owner.to_string(), source.to_string()],
            )?;
            let scope = task_event_scope(&transaction, task, project)?;
            let first_version = next_aggregate_version(
                &transaction,
                "queue_item",
                &source.to_string(),
            )?;
            let first = append_event(
                &transaction,
                &scope,
                AggregateId::QueueItem(source),
                first_version,
                command_id,
                Actor::Seat(from_owner),
                DomainEvent::QueueItemClosed { task, item: source, reason: QueueItemCloseReason::HandedOff, successor: Some(successor) },
            )?;
            let second_version = next_aggregate_version(
                &transaction,
                "queue_item",
                &source.to_string(),
            )?;
            append_event(
                &transaction,
                &scope,
                AggregateId::QueueItem(source),
                second_version,
                command_id,
                Actor::Seat(from_owner),
                DomainEvent::QueueItemHandedOff { task, source, successor, from_owner, to_owner },
            )?;
            let last = append_event(
                &transaction,
                &scope,
                AggregateId::QueueItem(successor),
                1,
                command_id,
                Actor::Seat(from_owner),
                DomainEvent::QueueItemCreated { task, item: successor, owner: to_owner, predecessor: Some(source) },
            )?;
            transaction.execute(
                "INSERT INTO wake_intents(id, project_id, task_id, target_seat, state) VALUES (?1, ?2, ?3, ?4, 'pending')",
                params![wake.to_string(), project.to_string(), task.to_string(), to_owner.to_string()],
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(first),
                last_cursor: Some(last),
                task: Some(task),
                queue_item: Some(successor),
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Closes an active queue item as completed or cancelled without creating a successor.
    ///
    /// `HandedOff` is rejected here because only [`Store::handoff`] may create a successor.
    ///
    /// # Errors
    ///
    /// Returns an error if the reason is `HandedOff`, the command conflicts with an earlier
    /// receipt, the owner fence is invalid, the queue item is not active, or persistence fails.
    pub fn close_queue_item(
        &self,
        command_id: CommandId,
        task: TaskId,
        item: QueueItemId,
        owner: SeatId,
        reason: QueueItemCloseReason,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        let state = match reason {
            QueueItemCloseReason::Completed => "completed",
            QueueItemCloseReason::Cancelled => "cancelled",
            QueueItemCloseReason::HandedOff => return Err(StoreError::InvalidCloseSuccessor),
        };
        if fence.seat != owner {
            return Err(StoreError::WrongOwner);
        }
        let payload_hash = payload_hash("close_queue_item", &(task, item, owner, reason, fence))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_fence(&transaction, fence)?;
            let row: Option<(String, String, String, Option<String>)> = transaction
                .query_row(
                    "SELECT t.project_id,q.task_id,q.owner,q.blocked_reason FROM queue_items q JOIN tasks t ON t.id=q.task_id WHERE q.id=?1 AND q.state='pending' AND q.successor IS NULL",
                    [item.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((project_text, task_text, owner_text, blocked_reason)) = row else {
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM queue_items WHERE id=?1)",
                    [item.to_string()],
                    |row| row.get(0),
                )?;
                return Err(if exists {
                    StoreError::QueueItemNotActive
                } else {
                    StoreError::QueueItemNotFound
                });
            };
            let project = parse_id::<ProjectId>(&project_text)?;
            if parse_id::<TaskId>(&task_text)? != task {
                return Err(StoreError::TaskNotFound);
            }
            if parse_id::<SeatId>(&owner_text)? != owner {
                return Err(StoreError::WrongOwner);
            }
            if blocked_reason.is_some() {
                return Err(StoreError::WorkBlocked);
            }
            let scope = task_event_scope(&transaction, task, project)?;
            transaction.execute(
                "UPDATE queue_items SET state=?2,version=version+1 WHERE id=?1 AND state='pending'",
                params![item.to_string(), state],
            )?;
            let aggregate_version = next_aggregate_version(
                &transaction,
                "queue_item",
                &item.to_string(),
            )?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::QueueItem(item),
                aggregate_version,
                command_id,
                Actor::Seat(owner),
                DomainEvent::QueueItemClosed {
                    task,
                    item,
                    reason,
                    successor: None,
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: Some(task),
                queue_item: Some(item),
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Creates a project and records its creation event atomically.
    ///
    /// # Errors
    ///
    /// Returns an error if the command conflicts with an earlier receipt or any database or
    /// serialization operation fails.
    pub fn create_project(
        &self,
        command_id: CommandId,
        project: ProjectId,
        name: &str,
    ) -> Result<CommitReceipt, StoreError> {
        self.create_project_inner(command_id, project, name, None)
    }

    /// Creates a project with a canonical absolute workspace root.
    ///
    /// # Errors
    ///
    /// Returns an error if the root is not absolute or UTF-8, or if persistence fails.
    pub fn create_project_with_root(
        &self,
        command_id: CommandId,
        project: ProjectId,
        name: &str,
        root: &Path,
    ) -> Result<CommitReceipt, StoreError> {
        if !root.is_absolute() {
            return Err(StoreError::InvalidProjectRoot);
        }
        if root.to_str().is_none() {
            return Err(StoreError::InvalidProjectRoot);
        }
        self.create_project_inner(command_id, project, name, Some(root))
    }

    fn create_project_inner(
        &self,
        command_id: CommandId,
        project: ProjectId,
        name: &str,
        root: Option<&Path>,
    ) -> Result<CommitReceipt, StoreError> {
        let name = normalize_project_name(name)?;
        let root_text = root
            .map(|path| path.to_str().ok_or(StoreError::InvalidProjectRoot))
            .transpose()?;
        let payload_hash = if let Some(root) = root_text {
            payload_hash("create_project", &(project, &name, root))?
        } else {
            payload_hash("create_project", &(project, &name))?
        };
        let created_at = Timestamp::now();
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let sort_order: i64 = transaction.query_row(
                "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM projects WHERE archived_at IS NULL",
                [],
                |row| row.get(0),
            )?;
            transaction.execute(
                "INSERT INTO projects(id, name, created_at, root, sort_order) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    project.to_string(),
                    name,
                    created_at
                        .as_utc()
                        .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
                    root_text,
                    sort_order
                ],
            )?;
            let scope = Scope::new(project, None, None).map_err(|_| StoreError::MalformedRecord)?;
            let root = root.map(Path::to_path_buf);
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Project(project),
                next_aggregate_version(&transaction, "project", &project.to_string())?,
                command_id,
                Actor::User,
                DomainEvent::ProjectCreated {
                    name: name.clone(),
                    root,
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: None,
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Reads a bounded project list in active-first, persisted order.
    ///
    /// # Errors
    ///
    /// Returns an error if the limit or offset is invalid, or if reading the database fails.
    pub fn list_projects(
        &self,
        offset: usize,
        limit: usize,
    ) -> Result<ProjectListPage, StoreError> {
        if limit == 0 || limit > MAX_PROJECT_LIST_LIMIT {
            return Err(StoreError::LimitExceeded);
        }
        let query_limit = i64::try_from(limit + 1).map_err(|_| StoreError::LimitExceeded)?;
        let query_offset = i64::try_from(offset).map_err(|_| StoreError::LimitExceeded)?;
        let next_offset = offset.checked_add(limit).ok_or(StoreError::LimitExceeded)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let mut statement = transaction.prepare(
                "SELECT id,name,root,created_at,sort_order,archived_at
                   FROM projects
                  ORDER BY (archived_at IS NOT NULL),sort_order,id
                  LIMIT ?1 OFFSET ?2",
            )?;
            let mut rows = statement.query(params![query_limit, query_offset])?;
            let mut projects = Vec::with_capacity(limit);
            let mut has_more = false;
            while let Some(row) = rows.next()? {
                if projects.len() == limit {
                    has_more = true;
                    break;
                }
                let id = parse_id(&row.get::<_, String>(0)?)?;
                let root = row.get::<_, Option<String>>(2)?.map(PathBuf::from);
                let created_at = row
                    .get::<_, Option<String>>(3)?
                    .as_deref()
                    .map(parse_timestamp)
                    .transpose()?;
                let order = u64::try_from(row.get::<_, i64>(4)?)
                    .map_err(|_| StoreError::MalformedRecord)?;
                let archived_at = row
                    .get::<_, Option<String>>(5)?
                    .as_deref()
                    .map(parse_timestamp)
                    .transpose()?;
                projects.push(ProjectListItem {
                    id,
                    name: row.get(1)?,
                    root,
                    created_at,
                    order,
                    archived_at,
                });
            }
            drop(rows);
            drop(statement);
            transaction.commit()?;
            Ok(ProjectListPage {
                projects,
                next_offset: has_more.then_some(next_offset),
            })
        })
    }

    /// Renames a project with receipt and event committed atomically.
    ///
    /// # Errors
    ///
    /// Returns an error if the project does not exist, the name is invalid, or persistence fails.
    pub fn rename_project(
        &self,
        command_id: CommandId,
        project: ProjectId,
        name: &str,
    ) -> Result<CommitReceipt, StoreError> {
        let name = normalize_project_name(name)?;
        let payload_hash = payload_hash("rename_project", &(project, &name))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_project_exists(&transaction, project)?;
            transaction.execute(
                "UPDATE projects SET name=?2 WHERE id=?1",
                params![project.to_string(), name],
            )?;
            let scope = Scope::new(project, None, None).map_err(|_| StoreError::MalformedRecord)?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Project(project),
                next_aggregate_version(&transaction, "project", &project.to_string())?,
                command_id,
                Actor::User,
                DomainEvent::ProjectRenamed { name },
            )?;
            let receipt = project_receipt(command_id, Some(cursor));
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Archives or restores a project. Restoring appends it to the active list.
    ///
    /// # Errors
    ///
    /// Returns an error if the project does not exist or persistence fails.
    pub fn set_project_archived(
        &self,
        command_id: CommandId,
        project: ProjectId,
        archived: bool,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("set_project_archived", &(project, archived))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let current: Option<Option<String>> = transaction
                .query_row(
                    "SELECT archived_at FROM projects WHERE id=?1",
                    [project.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(current) = current else {
                return Err(StoreError::ProjectNotFound);
            };
            if current.is_some() == archived {
                let receipt = project_receipt(command_id, None);
                save_receipt(&transaction, &payload_hash, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }
            let archived_at = archived.then(Timestamp::now);
            let order = if archived {
                None
            } else {
                Some(transaction.query_row(
                    "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM projects WHERE archived_at IS NULL",
                    [],
                    |row| row.get::<_, i64>(0),
                )?)
            };
            transaction.execute(
                "UPDATE projects SET archived_at=?2,sort_order=COALESCE(?3,sort_order) WHERE id=?1",
                params![
                    project.to_string(),
                    archived_at.map(timestamp_text),
                    order
                ],
            )?;
            let scope = Scope::new(project, None, None).map_err(|_| StoreError::MalformedRecord)?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Project(project),
                next_aggregate_version(&transaction, "project", &project.to_string())?,
                command_id,
                Actor::User,
                DomainEvent::ProjectArchived { archived_at },
            )?;
            let receipt = project_receipt(command_id, Some(cursor));
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Moves an active project before another active project, or to the end when `before` is None.
    ///
    /// # Errors
    ///
    /// Returns an error if either project is missing or archived, or if persistence fails.
    pub fn reorder_project(
        &self,
        command_id: CommandId,
        project: ProjectId,
        before: Option<ProjectId>,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("reorder_project", &(project, before))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let mut statement = transaction.prepare(
                "SELECT id FROM projects WHERE archived_at IS NULL ORDER BY sort_order,id",
            )?;
            let mut rows = statement.query([])?;
            let mut ids = Vec::new();
            while let Some(row) = rows.next()? {
                ids.push(parse_id(&row.get::<_, String>(0)?)?);
            }
            drop(rows);
            drop(statement);
            if !ids.contains(&project) {
                let exists = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                    [project.to_string()],
                    |row| row.get::<_, bool>(0),
                )?;
                return Err(if exists {
                    StoreError::ProjectArchived
                } else {
                    StoreError::ProjectNotFound
                });
            }
            if before == Some(project) || before.is_some_and(|target| !ids.contains(&target)) {
                return Err(StoreError::InvalidProjectOrderTarget);
            }
            let old = ids
                .iter()
                .position(|id| *id == project)
                .ok_or(StoreError::MalformedRecord)?;
            ids.remove(old);
            let new = before
                .and_then(|target| ids.iter().position(|id| *id == target))
                .unwrap_or(ids.len());
            ids.insert(new, project);
            let unchanged = ids.iter().enumerate().all(|(index, id)| {
                transaction
                    .query_row(
                        "SELECT sort_order FROM projects WHERE id=?1",
                        [id.to_string()],
                        |row| row.get::<_, i64>(0),
                    )
                    .is_ok_and(|order| usize::try_from(order).ok() == Some(index))
            });
            if unchanged {
                let receipt = project_receipt(command_id, None);
                save_receipt(&transaction, &payload_hash, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }
            for (order, id) in ids.into_iter().enumerate() {
                transaction.execute(
                    "UPDATE projects SET sort_order=?2 WHERE id=?1",
                    params![
                        id.to_string(),
                        i64::try_from(order).map_err(|_| StoreError::LimitExceeded)?
                    ],
                )?;
            }
            let scope = Scope::new(project, None, None).map_err(|_| StoreError::MalformedRecord)?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Project(project),
                next_aggregate_version(&transaction, "project", &project.to_string())?,
                command_id,
                Actor::User,
                DomainEvent::ProjectReordered { before },
            )?;
            let receipt = project_receipt(command_id, Some(cursor));
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Creates a durable project member with a descriptive role.
    ///
    /// # Errors
    ///
    /// Returns an error if the project does not exist, the seat ID is already registered, the
    /// role is invalid, the command payload conflicts with an earlier receipt, or persistence fails.
    pub fn create_seat(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        name: &str,
        role: &str,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("create_seat", &(project, seat, name, role))?;
        let created_at = Timestamp::now();
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            if role.trim().is_empty()
                || role.chars().count() > 128
                || role.chars().any(char::is_control)
            {
                return Err(StoreError::InvalidSeatRole);
            }
            let project_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [project.to_string()],
                |row| row.get(0),
            )?;
            if !project_exists {
                return Err(StoreError::ProjectNotFound);
            }
            let seat_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1)",
                [seat.to_string()],
                |row| row.get(0),
            )?;
            if seat_exists {
                return Err(StoreError::SeatAlreadyExists);
            }
            transaction.execute(
                "INSERT INTO seats(id,project_id,name,role,created_at) VALUES (?1,?2,?3,?4,?5)",
                params![
                    seat.to_string(),
                    project.to_string(),
                    name,
                    role,
                    created_at
                        .as_utc()
                        .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
                ],
            )?;
            let scope = Scope::new(project, None, None).map_err(|_| StoreError::MalformedRecord)?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Seat(seat),
                1,
                command_id,
                Actor::User,
                DomainEvent::SeatCreated {
                    seat,
                    name: name.to_owned(),
                    role: role.to_owned(),
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: None,
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Reads a coherent, bounded project roster and its latest project event cursor.
    ///
    /// The project timestamp is absent only for rows migrated from a schema that did not record it.
    /// Seats are ordered by creation time and then stable ID. `has_more` reports truncation.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ProjectNotFound`] when the project is absent or
    /// [`StoreError::LimitExceeded`] when `limit` is zero or exceeds 500.
    pub fn project_roster(
        &self,
        project: ProjectId,
        limit: usize,
    ) -> Result<ProjectRoster, StoreError> {
        if limit == 0 || limit > MAX_PROJECT_ROSTER_LIMIT {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let project_row: Option<(String, Option<String>, Option<String>)> = transaction
                .query_row(
                    "SELECT name,created_at,root FROM projects WHERE id=?1",
                    [project.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((name, created_at, root)) = project_row else {
                return Err(StoreError::ProjectNotFound);
            };
            let project_record = ProjectRecord {
                id: project,
                name,
                root: root.map(PathBuf::from),
                created_at: created_at
                    .as_deref()
                    .map(parse_timestamp)
                    .transpose()?,
            };
            let mut statement = transaction.prepare(
                "SELECT id,name,role,created_at FROM seats WHERE project_id=?1 ORDER BY created_at,id LIMIT ?2",
            )?;
            let mut rows = statement.query(params![
                project.to_string(),
                i64::try_from(limit + 1).map_err(|_| StoreError::LimitExceeded)?
            ])?;
            let mut seats = Vec::with_capacity(limit);
            let mut has_more = false;
            while let Some(row) = rows.next()? {
                if seats.len() == limit {
                    has_more = true;
                    break;
                }
                seats.push(SeatRecord {
                    id: parse_id(&row.get::<_, String>(0)?)?,
                    project,
                    name: row.get(1)?,
                    role: row.get(2)?,
                    created_at: parse_timestamp(&row.get::<_, String>(3)?)?,
                });
            }
            drop(rows);
            drop(statement);
            let cursor = transaction.query_row(
                "SELECT COALESCE(MAX(cursor),0) FROM events WHERE project_id=?1",
                [project.to_string()],
                |row| row.get::<_, i64>(0),
            )?;
            transaction.commit()?;
            Ok(ProjectRoster {
                project: project_record,
                seats,
                cursor: EventCursor::new(
                    u64::try_from(cursor).map_err(|_| StoreError::MalformedRecord)?,
                ),
                has_more,
            })
        })
    }

    /// Acquires or replaces an expired owner lease with a strictly newer generation.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease is unexpired, the expiry is invalid, or database access fails.
    pub fn acquire_owner(
        &self,
        seat: SeatId,
        holder: &str,
        expires_at: Timestamp,
    ) -> Result<OwnerLease, StoreError> {
        if expires_at.as_utc() <= chrono::Utc::now() {
            return Err(StoreError::StaleFence);
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let existing: Option<(i64, String)> = transaction.query_row(
                "SELECT generation, expires_at FROM owner_leases WHERE seat_id=?1",
                [seat.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            ).optional()?;
            let generation = match existing {
                Some((_generation, expiry)) if is_unexpired(&expiry, chrono::Utc::now()) => return Err(StoreError::StaleFence),
                Some((generation, _)) => generation.checked_add(1).ok_or(StoreError::StaleFence)?,
                None => 1,
            };
            transaction.execute(
                "INSERT INTO owner_leases(seat_id,generation,holder,expires_at) VALUES(?1,?2,?3,?4) ON CONFLICT(seat_id) DO UPDATE SET generation=excluded.generation, holder=excluded.holder, expires_at=excluded.expires_at",
                params![seat.to_string(), generation, holder, expires_at.as_utc().to_rfc3339()],
            )?;
            transaction.commit()?;
            let generation = Generation::new(
                u64::try_from(generation).map_err(|_| StoreError::MalformedRecord)?,
            )
            .map_err(|_| StoreError::MalformedRecord)?;
            Ok(OwnerLease { fence: OwnerFence::new(seat, generation), expires_at })
        })
    }

    /// Atomically admits a provider Generate command, pinning its source and acquiring owner
    /// generation only for the first matching command ID and versioned payload hash.
    ///
    /// `payload_hash` must be the SHA-256 digest of the canonical full external Generate payload
    /// (run, attempt, task, scope, owner, route, route source, messages, and output limit). Exact
    /// retries return the original receipt and persisted context without acquiring a lease.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::CommandPayloadConflict`] when the command ID is reused with different
    /// payload data, [`StoreError::StaleFence`] when the seat has a live lease, or a typed
    /// validation/database error when the run cannot be admitted.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn admit_generate(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: &Scope,
        sources: Vec<SourceRevision>,
        owner: SeatId,
        holder: &str,
        expires_at: Timestamp,
    ) -> Result<GenerateAdmission, StoreError> {
        self.admit_generate_inner(
            command_id,
            external_payload_hash,
            run,
            attempt,
            task,
            scope,
            sources,
            owner,
            holder,
            expires_at,
            None,
            None,
            None,
        )
        .and_then(expect_generate_admission)
    }

    /// Admits generation under an existing wake claim and consumes the wake atomically with the
    /// run admission. The claim fence is validated and reused, never replaced by a new generation.
    ///
    /// # Errors
    /// Returns an error if the wake, claim, fence, task input pin, project, or automatic admission
    /// state is stale or ineligible, or if the command conflicts or persistence fails.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn admit_wake_generate(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: &Scope,
        sources: Vec<SourceRevision>,
        owner: SeatId,
        expires_at: Timestamp,
        held: &WakeGenerateAdmission,
    ) -> Result<GenerateAdmission, StoreError> {
        self.admit_generate_inner(
            command_id,
            external_payload_hash,
            run,
            attempt,
            task,
            scope,
            sources,
            owner,
            &held.holder,
            expires_at,
            None,
            Some(held),
            None,
        )
        .and_then(expect_generate_admission)
    }

    /// Atomically admits a new Generate and changes one selected held item to Submitted.
    /// Runtime must verify the held artifact bytes and hash before calling this method. Store
    /// compares that verified hash with the immutable reference and performs the held-row CAS,
    /// guard validation, Generate admission, events, and receipt in one immediate transaction.
    ///
    /// # Errors
    /// Returns an error if the command conflicts with a prior receipt, held delivery or control
    /// preconditions are stale, or the database cannot atomically persist the admission.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn admit_held_generate(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: &Scope,
        sources: Vec<SourceRevision>,
        owner: SeatId,
        holder: &str,
        expires_at: Timestamp,
        held: &seat_view::HeldGenerateAdmission,
    ) -> Result<GenerateAdmission, StoreError> {
        self.admit_generate_inner(
            command_id,
            external_payload_hash,
            run,
            attempt,
            task,
            scope,
            sources,
            owner,
            holder,
            expires_at,
            Some(held),
            None,
            None,
        )
        .and_then(expect_generate_admission)
    }

    /// Atomically records a user message as held or admits its Generate command.
    ///
    /// # Errors
    /// Returns an error when the user sender or command identity is invalid, control state is
    /// stale, the message conflicts with an existing receipt, or persistence fails.
    #[allow(clippy::too_many_arguments)]
    pub fn admit_seat_message(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: &Scope,
        sources: Vec<SourceRevision>,
        owner: SeatId,
        holder: &str,
        expires_at: Timestamp,
        message: &SeatMessageAdmissionInput,
    ) -> Result<SeatMessageAdmission, StoreError> {
        if message.source.actor != Actor::User || message.source.command != command_id {
            return Err(StoreError::InvalidTransition);
        }
        self.admit_generate_inner(
            command_id,
            external_payload_hash,
            run,
            attempt,
            task,
            scope,
            sources,
            owner,
            holder,
            expires_at,
            None,
            None,
            Some(message),
        )
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn admit_generate_inner(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        scope: &Scope,
        sources: Vec<SourceRevision>,
        owner: SeatId,
        holder: &str,
        expires_at: Timestamp,
        held: Option<&seat_view::HeldGenerateAdmission>,
        wake: Option<&WakeGenerateAdmission>,
        seat_message: Option<&SeatMessageAdmissionInput>,
    ) -> Result<SeatMessageAdmission, StoreError> {
        let receipt_hash = payload_hash("runtime.generate.v1", &external_payload_hash)?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt::<CommitReceipt>(
                &transaction,
                command_id,
                &receipt_hash,
            )? {
                if let Some(message) = &seat_message {
                    let record_json: Option<String> = transaction
                        .query_row(
                            "SELECT record_json FROM held_deliveries
                             WHERE id=?1 AND project_id=?2 AND seat_id=?3 AND source_command_id=?4",
                            params![
                                message.delivery.to_string(),
                                scope.project().to_string(),
                                owner.to_string(),
                                command_id.to_string(),
                            ],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if let Some(record_json) = record_json {
                        let record: hull_core::HeldDeliveryRecord =
                            serde_json::from_str(&record_json)?;
                        if record.payload != message.payload || record.source != message.source {
                            return Err(StoreError::CommandPayloadConflict);
                        }
                        transaction.commit()?;
                        return Ok(SeatMessageAdmission::Held { record, receipt });
                    }
                }
                let (stored_run, stored_attempt): (String, String) = transaction.query_row(
                    "SELECT run_id,attempt_id FROM generate_admissions WHERE command_id=?1",
                    [command_id.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
                if parse_id::<RunId>(&stored_run)? != run
                    || parse_id::<AttemptId>(&stored_attempt)? != attempt
                {
                    return Err(StoreError::CommandPayloadConflict);
                }
                let context = load_run_context(&transaction, run)?;
                transaction.commit()?;
                return Ok(SeatMessageAdmission::Admitted(GenerateAdmission {
                    receipt,
                    context,
                    attempt,
                    newly_admitted: false,
                }));
            }

            let held_record = if let Some(held) = held {
                if held.project != scope.project() || held.seat != owner {
                    return Err(StoreError::SeatNotFound);
                }
                validate_project_seat(&transaction, held.project, held.seat)?;
                validate_expected_generation(
                    &transaction,
                    held.seat,
                    held.expected_generation,
                    Timestamp::now(),
                )?;
                if current_control_revision(&transaction, held.project, held.seat)?
                    != held.expected_control_revision
                {
                    return Err(StoreError::RevisionConflict);
                }
                let row: Option<(i64, String)> = transaction
                    .query_row(
                        "SELECT revision,record_json FROM held_deliveries
                         WHERE id=?1 AND project_id=?2 AND seat_id=?3 AND disposition='held'",
                        params![
                            held.delivery.to_string(),
                            held.project.to_string(),
                            held.seat.to_string(),
                        ],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?;
                let Some((revision, record_json)) = row else {
                    return Err(StoreError::HeldDeliveryNotFound);
                };
                if u64::try_from(revision).map_err(|_| StoreError::MalformedRecord)?
                    != held.expected_delivery_revision
                {
                    return Err(StoreError::RevisionConflict);
                }
                let record: hull_core::HeldDeliveryRecord = serde_json::from_str(&record_json)?;
                if record.payload != held.payload {
                    return Err(StoreError::HeldDeliveryConflict);
                }
                Some(record)
            } else {
                None
            };

            if expires_at.as_utc() <= chrono::Utc::now() {
                return Err(StoreError::StaleFence);
            }

            let project_text: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM tasks WHERE id=?1",
                    [task.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(project_text) = project_text else {
                return Err(StoreError::TaskNotFound);
            };
            if parse_id::<ProjectId>(&project_text)? != scope.project() {
                return Err(StoreError::ProjectNotFound);
            }
            if let Some(message) = &seat_message {
                validate_project_seat(&transaction, scope.project(), owner)?;
                if message.source.actor != Actor::User || message.source.command != command_id {
                    return Err(StoreError::InvalidTransition);
                }
                if current_control_revision(&transaction, scope.project(), owner)?
                    != message.expected_control_revision
                {
                    return Err(StoreError::RevisionConflict);
                }
                let hold_reason = seat_message_hold_reason(
                    &transaction,
                    scope.project(),
                    owner,
                    message.expected_generation,
                    Timestamp::now(),
                )?;
                if let Some(reason) = hold_reason {
                    let duplicate: bool = transaction.query_row(
                        "SELECT EXISTS(SELECT 1 FROM held_deliveries WHERE id=?1)",
                        [message.delivery.to_string()],
                        |row| row.get(0),
                    )?;
                    if duplicate {
                        return Err(StoreError::HeldDeliveryConflict);
                    }
                    let created_at = Timestamp::now();
                    let record = hull_core::HeldDeliveryRecord {
                        id: message.delivery,
                        project: scope.project(),
                        seat: owner,
                        original_generation: message.expected_generation,
                        source: message.source,
                        payload: message.payload.clone(),
                        reason,
                        created_at,
                        control_revision: message.expected_control_revision,
                        revision: 1,
                        disposition: hull_core::HeldDeliveryDisposition::Held,
                    };
                    transaction.execute(
                        "INSERT INTO held_deliveries(id,project_id,seat_id,original_generation,source_command_id,created_at,control_revision,revision,disposition,record_json) VALUES(?1,?2,?3,?4,?5,?6,?7,1,'held',?8)",
                        params![
                            record.id.to_string(),
                            record.project.to_string(),
                            record.seat.to_string(),
                            record.original_generation.map(|generation| {
                                i64::try_from(generation.get()).map_err(|_| StoreError::MalformedRecord)
                            }).transpose()?,
                            record.source.command.to_string(),
                            timestamp_text(created_at),
                            i64::try_from(record.control_revision)
                                .map_err(|_| StoreError::MalformedRecord)?,
                            serde_json::to_string(&record)?,
                        ],
                    )?;
                    let held_scope = Scope::new(record.project, None, None)
                        .map_err(|_| StoreError::MalformedRecord)?;
                    let cursor = append_event(
                        &transaction,
                        &held_scope,
                        AggregateId::HeldDelivery(record.id),
                        1,
                        command_id,
                        Actor::User,
                        DomainEvent::HeldDeliveryRecorded { record: record.clone() },
                    )?;
                    let receipt = CommitReceipt {
                        command_id,
                        first_cursor: Some(cursor),
                        last_cursor: Some(cursor),
                        task: Some(task),
                        queue_item: None,
                    };
                    save_receipt(&transaction, &receipt_hash, &receipt)?;
                    transaction.commit()?;
                    return Ok(SeatMessageAdmission::Held { record, receipt });
                }
            }
            seat_view::ensure_automatic_admission(
                &transaction,
                scope.project(),
                owner,
                Timestamp::now(),
            )?;
            validate_unblocked_pending_obligation(&transaction, task, owner)?;
            if let Some(wake) = wake {
                let wake_row: Option<(String, String, i64, String)> = transaction
                    .query_row(
                        "SELECT task_id,target_seat,revision,state FROM wake_intents
                         WHERE id=?1 AND project_id=?2 AND stop_reason IS NULL",
                        params![wake.wake.to_string(), scope.project().to_string()],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                    )
                    .optional()?;
                let Some((wake_task, target, revision, state)) = wake_row else {
                    return Err(StoreError::WakeNotEligible);
                };
                if state != "pending"
                    || parse_id::<TaskId>(&wake_task)? != task
                    || parse_id::<SeatId>(&target)? != owner
                    || u64::try_from(revision).map_err(|_| StoreError::MalformedRecord)?
                        != wake.wake_revision
                {
                    return Err(StoreError::WakeNotEligible);
                }
                let claim: Option<(String, i64, String)> = transaction
                    .query_row(
                        "SELECT holder,generation,expires_at FROM wake_claims
                         WHERE project_id=?1 AND wake_id=?2 AND seat_id=?3",
                        params![
                            scope.project().to_string(),
                            wake.wake.to_string(),
                            owner.to_string(),
                        ],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()?;
                let Some((holder, generation, claim_expiry)) = claim else {
                    return Err(StoreError::WakeNotEligible);
                };
                if holder != wake.holder
                    || generation != i64::try_from(wake.fence.generation.get()).unwrap_or(i64::MAX)
                    || !is_unexpired(&claim_expiry, chrono::Utc::now())
                {
                    return Err(StoreError::StaleFence);
                }
                validate_fence(&transaction, wake.fence)?;
                let pin: Option<(i64, String)> = transaction
                    .query_row(
                        "SELECT revision,artifact_json FROM work_execution_inputs
                         WHERE task_id=?1 AND project_id=?2",
                        params![task.to_string(), scope.project().to_string()],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?;
                let Some((pin_revision, artifact_json)) = pin else {
                    return Err(StoreError::WorkExecutionInputNotFound);
                };
                let artifact: ArtifactRef = serde_json::from_str(&artifact_json)?;
                if u64::try_from(pin_revision).map_err(|_| StoreError::MalformedRecord)?
                    != wake.input_revision
                    || artifact != wake.input
                    || !sources.iter().any(|source| {
                        source.path == artifact.path && source.content_hash == artifact.content_hash
                    })
                {
                    return Err(StoreError::WorkExecutionInputChanged);
                }
            }
            let run_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE id=?1)",
                [run.to_string()],
                |row| row.get(0),
            )?;
            if run_exists {
                return Err(StoreError::InvalidTransition);
            }

            let fence = if let Some(wake) = wake {
                let changed = transaction.execute(
                    "UPDATE owner_leases SET expires_at=?3 WHERE seat_id=?1 AND generation=?2 AND holder=?4",
                    params![
                        owner.to_string(),
                        i64::try_from(wake.fence.generation.get()).unwrap_or(i64::MAX),
                        expires_at.as_utc().to_rfc3339(),
                        wake.holder,
                    ],
                )?;
                if changed != 1 {
                    return Err(StoreError::StaleFence);
                }
                wake.fence
            } else {
                let existing_lease: Option<(i64, String)> = transaction
                    .query_row(
                        "SELECT generation, expires_at FROM owner_leases WHERE seat_id=?1",
                        [owner.to_string()],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?;
                let generation = match existing_lease {
                    Some((_generation, expiry)) if is_unexpired(&expiry, chrono::Utc::now()) => {
                        return Err(StoreError::StaleFence);
                    }
                    Some((generation, _)) => {
                        generation.checked_add(1).ok_or(StoreError::StaleFence)?
                    }
                    None => 1,
                };
                let generation_value =
                    u64::try_from(generation).map_err(|_| StoreError::MalformedRecord)?;
                let fence = OwnerFence::new(
                    owner,
                    Generation::new(generation_value).map_err(|_| StoreError::MalformedRecord)?,
                );
                transaction.execute(
                    "INSERT INTO owner_leases(seat_id,generation,holder,expires_at) VALUES(?1,?2,?3,?4) ON CONFLICT(seat_id) DO UPDATE SET generation=excluded.generation, holder=excluded.holder, expires_at=excluded.expires_at",
                    params![
                        owner.to_string(),
                        generation,
                        holder,
                        expires_at.as_utc().to_rfc3339(),
                    ],
                )?;
                fence
            };

            let context = RunContext::new(run, task, scope.clone(), fence, sources);
            transaction.execute(
                "INSERT INTO runs(id,project_id,task_id,context_json,state,owner_seat,owner_generation) VALUES(?1,?2,?3,?4,'running',?5,?6)",
                params![
                    run.to_string(),
                    scope.project().to_string(),
                    task.to_string(),
                    serde_json::to_string(&context)?,
                    owner.to_string(),
                    i64::try_from(fence.generation.get()).map_err(|_| StoreError::MalformedRecord)?,
                ],
            )?;
            routine::occurrence_started(&transaction, scope.project(), task, run, Timestamp::now())?;
            if let Some(wake) = wake {
                let changed = transaction.execute(
                    "UPDATE wake_intents SET state='delivered', attempts=attempts+1
                     WHERE id=?1 AND project_id=?2 AND state='pending' AND revision=?3",
                    params![
                        wake.wake.to_string(),
                        scope.project().to_string(),
                        i64::try_from(wake.wake_revision).map_err(|_| StoreError::MalformedRecord)?,
                    ],
                )?;
                if changed != 1 {
                    return Err(StoreError::WakeNotEligible);
                }
            }
            let cursor = append_event(
                &transaction,
                scope,
                AggregateId::Run(run),
                1,
                command_id,
                Actor::Seat(owner),
                DomainEvent::RunTransitioned {
                    run,
                    state: RunState::Running,
                },
            )?;
            let mut last_cursor = cursor;
            if let (Some(held), Some(mut record)) = (held.as_ref(), held_record) {
                let next_revision = held
                    .expected_delivery_revision
                    .checked_add(1)
                    .ok_or(StoreError::MalformedRecord)?;
                let at = Timestamp::now();
                record.revision = next_revision;
                record.disposition = hull_core::HeldDeliveryDisposition::Submitted {
                    new_command: command_id,
                    at,
                };
                let changed = transaction.execute(
                    "UPDATE held_deliveries SET revision=?2,disposition='submitted',
                     disposition_command_id=?3,disposition_at=?4,record_json=?5
                     WHERE id=?1 AND project_id=?6 AND seat_id=?7 AND revision=?8 AND disposition='held'",
                    params![
                        held.delivery.to_string(),
                        i64::try_from(next_revision).map_err(|_| StoreError::MalformedRecord)?,
                        command_id.to_string(),
                        timestamp_text(at),
                        serde_json::to_string(&record)?,
                        held.project.to_string(),
                        held.seat.to_string(),
                        i64::try_from(held.expected_delivery_revision)
                            .map_err(|_| StoreError::MalformedRecord)?,
                    ],
                )?;
                if changed != 1 {
                    return Err(StoreError::RevisionConflict);
                }
                let held_scope = Scope::new(held.project, None, None)
                    .map_err(|_| StoreError::MalformedRecord)?;
                last_cursor = append_event(
                    &transaction,
                    &held_scope,
                    AggregateId::HeldDelivery(held.delivery),
                    next_revision,
                    command_id,
                    held.actor,
                    DomainEvent::HeldDeliverySubmitted {
                        delivery: held.delivery,
                        record_revision: next_revision,
                        command: command_id,
                    },
                )?;
            }
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(last_cursor),
                task: Some(task),
                queue_item: None,
            };
            save_receipt(&transaction, &receipt_hash, &receipt)?;
            transaction.execute(
                "INSERT INTO generate_admissions(command_id,run_id,attempt_id) VALUES(?1,?2,?3)",
                params![command_id.to_string(), run.to_string(), attempt.to_string()],
            )?;
            transaction.commit()?;
            Ok(SeatMessageAdmission::Admitted(GenerateAdmission {
                receipt,
                context,
                attempt,
                newly_admitted: true,
            }))
        })
    }

    /// Atomically admits a fresh Generate command as a retry of an interrupted run.
    ///
    /// The caller must acquire a fresh owner generation first. The retry command is recorded with
    /// the external Generate payload hash and its own `(run, attempt)` association, so it cannot
    /// conflict with the original Generate command or a `start_attempt` receipt.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::CommandPayloadConflict`] when the command ID is already bound to a
    /// different payload, [`StoreError::InvalidTransition`] if the run is not retryable, or a
    /// fence/database error if the retry cannot be committed.
    pub fn admit_interrupted_generate(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
        run: RunId,
        attempt: AttemptId,
        route: &AttemptRouteSnapshot,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        let receipt_hash = payload_hash("runtime.generate.v1", external_payload_hash)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) =
                replay_receipt::<CommitReceipt>(&transaction, command_id, &receipt_hash)?
            {
                let (stored_run, stored_attempt): (String, String) = transaction.query_row(
                    "SELECT run_id,attempt_id FROM generate_admissions WHERE command_id=?1",
                    [command_id.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
                if parse_id::<RunId>(&stored_run)? != run
                    || parse_id::<AttemptId>(&stored_attempt)? != attempt
                {
                    return Err(StoreError::CommandPayloadConflict);
                }
                transaction.commit()?;
                return Ok(receipt);
            }

            let (_, retrying_interrupted_run) =
                validate_run_owner_fence_for_attempt_start(&transaction, run, fence)?;
            if !retrying_interrupted_run {
                return Err(StoreError::InvalidTransition);
            }
            let (receipt, _) = start_attempt_in_transaction(
                &transaction,
                command_id,
                run,
                attempt,
                route,
                fence,
                &receipt_hash,
            )?;
            transaction.execute(
                "INSERT INTO generate_admissions(command_id,run_id,attempt_id) VALUES(?1,?2,?3)",
                params![command_id.to_string(), run.to_string(), attempt.to_string()],
            )?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Looks up an already admitted Generate command without changing durable state.
    ///
    /// This read-only fast path lets Runtime return an exact persisted replay before consulting
    /// current provider configuration. A first admission still must use [`Self::admit_generate`],
    /// which repeats the receipt check inside its immediate write transaction.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::CommandPayloadConflict`] if `command_id` is already bound to a
    /// different operation or payload, or a typed database/record error if the receipt is corrupt.
    pub fn replay_generate(
        &self,
        command_id: CommandId,
        external_payload_hash: &GeneratePayloadHashV1,
    ) -> Result<Option<GenerateAdmission>, StoreError> {
        let receipt_hash = payload_hash("runtime.generate.v1", external_payload_hash)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let Some(receipt) =
                replay_receipt::<CommitReceipt>(&transaction, command_id, &receipt_hash)?
            else {
                transaction.commit()?;
                return Ok(None);
            };
            let (run, attempt): (String, String) = transaction.query_row(
                "SELECT run_id,attempt_id FROM generate_admissions WHERE command_id=?1",
                [command_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let context = load_run_context(&transaction, parse_id::<RunId>(&run)?)?;
            transaction.commit()?;
            Ok(Some(GenerateAdmission {
                receipt,
                context,
                attempt: parse_id::<AttemptId>(&attempt)?,
                newly_admitted: false,
            }))
        })
    }

    /// Extends a live lease only when both its fence and holder match.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::StaleFence`] if the fence is expired, superseded, or held by another
    /// coordinator, and a database error if the update fails.
    pub fn renew_owner(
        &self,
        fence: OwnerFence,
        holder: &str,
        expires_at: Timestamp,
    ) -> Result<OwnerLease, StoreError> {
        if expires_at.as_utc() <= chrono::Utc::now() {
            return Err(StoreError::StaleFence);
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_fence(&transaction, fence)?;
            let changed = transaction.execute(
                "UPDATE owner_leases SET expires_at=?3 WHERE seat_id=?1 AND generation=?2 AND holder=?4",
                params![
                    fence.seat.to_string(),
                    i64::try_from(fence.generation.get()).map_err(|_| StoreError::StaleFence)?,
                    expires_at.as_utc().to_rfc3339(),
                    holder,
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::StaleFence);
            }
            transaction.commit()?;
            Ok(OwnerLease { fence, expires_at })
        })
    }

    /// Releases a live lease only when both its fence and holder match.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::StaleFence`] if the fence is expired, superseded, or held by another
    /// coordinator, and a database error if the update fails.
    pub fn release_owner(&self, fence: OwnerFence, holder: &str) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_fence(&transaction, fence)?;
            let changed = transaction.execute(
                "UPDATE owner_leases SET expires_at=?4 WHERE seat_id=?1 AND generation=?2 AND holder=?3",
                params![
                    fence.seat.to_string(),
                    i64::try_from(fence.generation.get()).map_err(|_| StoreError::StaleFence)?,
                    holder,
                    chrono::Utc::now().to_rfc3339(),
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::StaleFence);
            }
            transaction.commit()?;
            Ok(())
        })
    }

    /// Atomically claims an eligible pending wake and acquires its target seat generation.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::WakeNotEligible`] for an unavailable wake,
    /// [`StoreError::WakeAlreadyClaimed`] for an active claim, or a database/serialization error.
    #[allow(clippy::too_many_lines)]
    pub fn claim_wake(
        &self,
        command_id: CommandId,
        project: ProjectId,
        wake: WakeId,
        holder: &str,
        now: Timestamp,
        expires_at: Timestamp,
    ) -> Result<WakeClaim, StoreError> {
        let payload_hash = payload_hash("claim_wake", &(project, wake, holder, now, expires_at))?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) =
                replay_receipt::<WakeClaimCommandReceipt>(&transaction, command_id, &payload_hash)?
            {
                return Ok(receipt.claim);
            }
            if expires_at.as_utc() <= now.as_utc() || holder.is_empty() {
                return Err(StoreError::StaleFence);
            }
            let intent: Option<(String, String)> = transaction
                .query_row(
                    "SELECT task_id,target_seat FROM wake_intents WHERE id=?1 AND project_id=?2 AND state='pending' AND stop_reason IS NULL
                     AND (next_attempt_at IS NULL OR next_attempt_at<=?3)",
                    params![
                        wake.to_string(),
                        project.to_string(),
                        now.as_utc().to_rfc3339(),
                    ],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((task_text, seat_text)) = intent else {
                return Err(StoreError::WakeNotEligible);
            };
            let task = parse_id::<TaskId>(&task_text)?;
            let seat = parse_id::<SeatId>(&seat_text)?;
            seat_view::ensure_automatic_admission(&transaction, project, seat, now)?;
            let assigned_owner: Option<(String, Option<String>)> = transaction
                .query_row(
                    "SELECT owner,blocked_reason FROM queue_items WHERE task_id=?1 AND state='pending'",
                    [task.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((assigned_owner, blocked_reason)) = assigned_owner else {
                return Err(StoreError::WakeNotEligible);
            };
            if assigned_owner != seat.to_string() {
                return Err(StoreError::WakeNotEligible);
            }
            if blocked_reason.is_some() {
                return Err(StoreError::WorkBlocked);
            }
            let prior_claim: Option<(String, String, i64, String)> = transaction
                .query_row(
                    "SELECT holder,seat_id,generation,expires_at FROM wake_claims WHERE project_id=?1 AND wake_id=?2",
                    params![project.to_string(), wake.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            if let Some((_claim_holder, claim_seat, generation, expiry)) = &prior_claim {
                if is_unexpired(expiry, now.as_utc()) {
                    return Err(StoreError::WakeAlreadyClaimed);
                }
                if parse_id::<SeatId>(claim_seat)? != seat {
                    return Err(StoreError::MalformedRecord);
                }
                let current: Option<(i64, String, String)> = transaction
                    .query_row(
                        "SELECT generation,holder,expires_at FROM owner_leases WHERE seat_id=?1",
                        [seat.to_string()],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()?;
                let next = match current {
                    Some((_, _, expiry)) if is_unexpired(&expiry, now.as_utc()) => {
                        return Err(StoreError::WakeAlreadyClaimed);
                    }
                    Some((current_generation, _, _)) => current_generation.checked_add(1).ok_or(StoreError::StaleFence)?,
                    None => generation.checked_add(1).ok_or(StoreError::StaleFence)?,
                };
                set_owner_lease(&transaction, seat, holder, expires_at, next)?;
                let generation = Generation::new(u64::try_from(next).map_err(|_| StoreError::MalformedRecord)?)
                    .map_err(|_| StoreError::MalformedRecord)?;
                let lease = OwnerLease { fence: OwnerFence::new(seat, generation), expires_at };
                transaction.execute(
                    "UPDATE wake_claims SET command_id=?3,holder=?4,generation=?5,expires_at=?6 WHERE project_id=?1 AND wake_id=?2",
                    params![project.to_string(), wake.to_string(), command_id.to_string(), holder, next, expires_at.as_utc().to_rfc3339()],
                )?;
                let claim = WakeClaim { lease, wake, newly_claimed: false };
                let scope = Scope::new(project, None, None).map_err(|_| StoreError::MalformedRecord)?;
                let cursor = append_event(
                    &transaction,
                    &scope,
                    AggregateId::Seat(seat),
                    next_aggregate_version(&transaction, "seat", &seat.to_string())?,
                    command_id,
                    Actor::System,
                    DomainEvent::OwnershipGenerationChanged { seat, generation },
                )?;
                let commit_receipt = CommitReceipt {
                    command_id,
                    first_cursor: Some(cursor),
                    last_cursor: Some(cursor),
                    task: Some(task),
                    queue_item: None,
                };
                let receipt = WakeClaimCommandReceipt {
                    command_id,
                    claim: claim.clone(),
                    commit: commit_receipt,
                };
                save_receipt(&transaction, &payload_hash, &receipt)?;
                transaction.commit()?;
                return Ok(claim);
            }
            let current: Option<(i64, String, String)> = transaction
                .query_row(
                    "SELECT generation,holder,expires_at FROM owner_leases WHERE seat_id=?1",
                    [seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let next = match current {
                Some((_, _, expiry)) if is_unexpired(&expiry, now.as_utc()) => {
                    return Err(StoreError::WakeAlreadyClaimed);
                }
                Some((generation, _, _)) => generation.checked_add(1).ok_or(StoreError::StaleFence)?,
                None => 1,
            };
            set_owner_lease(&transaction, seat, holder, expires_at, next)?;
            let generation = Generation::new(u64::try_from(next).map_err(|_| StoreError::MalformedRecord)?)
                .map_err(|_| StoreError::MalformedRecord)?;
            let lease = OwnerLease { fence: OwnerFence::new(seat, generation), expires_at };
            transaction.execute(
                "INSERT INTO wake_claims(project_id,wake_id,command_id,seat_id,holder,generation,expires_at) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![project.to_string(), wake.to_string(), command_id.to_string(), seat.to_string(), holder, next, expires_at.as_utc().to_rfc3339()],
            )?;
            let scope = Scope::new(project, None, None).map_err(|_| StoreError::MalformedRecord)?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Seat(seat),
                next_aggregate_version(&transaction, "seat", &seat.to_string())?,
                command_id,
                Actor::System,
                DomainEvent::OwnershipGenerationChanged { seat, generation },
            )?;
            let claim = WakeClaim { lease, wake, newly_claimed: true };
            let commit_receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: Some(task),
                queue_item: None,
            };
            let receipt = WakeClaimCommandReceipt {
                command_id,
                claim: claim.clone(),
                commit: commit_receipt,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(claim)
        })
    }

    /// Reads a coherent project snapshot and the event cursor from one `SQLite` transaction.
    ///
    /// # Errors
    ///
    /// Returns an error if the database is unavailable or a persisted record cannot be decoded.
    pub fn snapshot(&self, project: ProjectId) -> Result<SnapshotWithCursor, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let cursor = current_cursor(&transaction)?;
            let mut task_statement = transaction.prepare("SELECT id,title FROM tasks WHERE project_id=?1 ORDER BY id")?;
            let task_rows = task_statement.query_map([project.to_string()], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
            let mut tasks = Vec::new();
            for row in task_rows {
                let (id, title) = row?;
                let task_id = parse_id::<TaskId>(&id)?;
                let mut queue_statement = transaction.prepare("SELECT id,owner,state,predecessor,successor FROM queue_items WHERE task_id=?1 ORDER BY rowid")?;
                let rows = queue_statement.query_map([id], |row| Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,Option<String>>(3)?,row.get::<_,Option<String>>(4)?)))?;
                let mut queue_items = Vec::new();
                for row in rows {
                    let (id, owner, state, predecessor, successor) = row?;
                    queue_items.push(QueueItemSnapshot {
                        id: parse_id(&id)?, task: task_id, owner: parse_id(&owner)?, state,
                        predecessor: predecessor.map(|value| parse_id(&value)).transpose()?,
                        successor: successor.map(|value| parse_id(&value)).transpose()?,
                    });
                }
                drop(queue_statement);
                tasks.push(TaskSnapshot { id: task_id, title, queue_items });
            }
            drop(task_statement);
            transaction.commit()?;
            Ok(SnapshotWithCursor { project, cursor, tasks })
        })
    }

    /// Reads at most `limit` events strictly after `cursor` for one project.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid limit/cursor, a database failure, or malformed event data.
    pub fn events_after(
        &self,
        project: ProjectId,
        cursor: EventCursor,
        limit: usize,
    ) -> Result<EventPage, StoreError> {
        if limit == 0 || limit > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let cursor_value = i64::try_from(cursor.get()).map_err(|_| StoreError::LimitExceeded)?;
            let limit = i64::try_from(limit).map_err(|_| StoreError::LimitExceeded)?;
            let events = {
                let mut statement = transaction.prepare("SELECT payload FROM events WHERE project_id=?1 AND cursor>?2 ORDER BY cursor LIMIT ?3")?;
                let rows = statement.query_map(params![project.to_string(), cursor_value, limit], |row| row.get::<_, String>(0))?;
                let mut events = Vec::new();
                for row in rows { events.push(serde_json::from_str(&row?)?); }
                events
            };
            let next_cursor = events.last().map_or(cursor, |event: &EventEnvelope| event.cursor);
            transaction.commit()?;
            Ok(EventPage { events, next_cursor })
        })
    }

    /// Lists undelivered wake intents for a project in insertion order.
    ///
    /// # Errors
    ///
    /// Returns an error if the database is unavailable or a persisted wake is malformed.
    pub fn pending_wakes(&self, project: ProjectId) -> Result<Vec<WakeIntent>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare("SELECT id,project_id,task_id,target_seat,state,attempts,revision,next_attempt_at,last_failure,stop_reason FROM wake_intents WHERE project_id=?1 AND state='pending' AND stop_reason IS NULL ORDER BY rowid")?;
            let rows = statement.query_map([project.to_string()], |row| Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,String>(3)?,row.get::<_,String>(4)?,row.get::<_,i64>(5)?,row.get::<_,i64>(6)?,row.get::<_,Option<String>>(7)?,row.get::<_,Option<String>>(8)?,row.get::<_,Option<String>>(9)?)))?;
            let mut wakes = Vec::new();
            for row in rows {
                let (id, project, task, target, state, attempts, revision, next_attempt_at, last_failure, stop_reason) = row?;
                wakes.push(WakeIntent {
                    id: parse_id(&id)?,
                    project: parse_id(&project)?,
                    task: parse_id(&task)?,
                    target: parse_id(&target)?,
                    state: parse_wake_state(&state)?,
                    attempts: u32::try_from(attempts).map_err(|_| StoreError::MalformedRecord)?,
                    revision: u64::try_from(revision).map_err(|_| StoreError::MalformedRecord)?,
                    next_attempt_at: next_attempt_at.map(|value| parse_timestamp(&value)).transpose()?,
                    last_failure: last_failure.map(|value| parse_wake_failure(&value)).transpose()?,
                    stop_reason: stop_reason.map(|value| parse_wake_stop_reason(&value)).transpose()?,
                });
            }
            Ok(wakes)
        })
    }

    /// Returns pending, delivered, and stopped wake history for a project, bounded by `limit`.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::LimitExceeded`] for an invalid limit, or a database/record error.
    pub fn wake_history(
        &self,
        project: ProjectId,
        limit: usize,
    ) -> Result<Vec<WakeIntent>, StoreError> {
        if limit == 0 || limit > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT id,project_id,task_id,target_seat,state,attempts,revision,next_attempt_at,last_failure,stop_reason
                 FROM wake_intents WHERE project_id=?1 ORDER BY rowid LIMIT ?2",
            )?;
            let rows = statement.query_map(
                params![project.to_string(), i64::try_from(limit + 1).map_err(|_| StoreError::LimitExceeded)?],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, i64>(6)?,
                        row.get::<_, Option<String>>(7)?,
                        row.get::<_, Option<String>>(8)?,
                        row.get::<_, Option<String>>(9)?,
                    ))
                },
            )?;
            let mut wakes = Vec::new();
            for row in rows {
                if wakes.len() == limit {
                    return Err(StoreError::LimitExceeded);
                }
                let (id, project, task, target, state, attempts, revision, next_attempt_at, last_failure, stop_reason) = row?;
                let stop_reason = stop_reason
                    .map(|value| parse_wake_stop_reason(&value))
                    .transpose()?;
                wakes.push(WakeIntent {
                    id: parse_id(&id)?,
                    project: parse_id(&project)?,
                    task: parse_id(&task)?,
                    target: parse_id(&target)?,
                    state: if stop_reason.is_some() { WakeState::Stopped } else { parse_wake_state(&state)? },
                    attempts: u32::try_from(attempts).map_err(|_| StoreError::MalformedRecord)?,
                    revision: u64::try_from(revision).map_err(|_| StoreError::MalformedRecord)?,
                    next_attempt_at: next_attempt_at.map(|value| parse_timestamp(&value)).transpose()?,
                    last_failure: last_failure.map(|value| parse_wake_failure(&value)).transpose()?,
                    stop_reason,
                });
            }
            Ok(wakes)
        })
    }

    /// Returns all startup reconciliation inputs from one bounded `SQLite` read transaction.
    ///
    /// Returns [`StoreError::LimitExceeded`] instead of a partial snapshot when any projection
    /// exceeds the cap or the combined record count is too large.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ProjectNotFound`] for an unknown project, or a database,
    /// deserialization, or limit error if the snapshot cannot be returned completely.
    #[allow(clippy::too_many_lines)]
    pub fn startup_snapshot(
        &self,
        project: ProjectId,
        max_records: usize,
    ) -> Result<StartupSnapshot, StoreError> {
        if max_records == 0 || max_records > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        let query_limit = i64::try_from(max_records + 1).map_err(|_| StoreError::LimitExceeded)?;
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let cursor = current_cursor(&transaction)?;
            let project_text = project.to_string();
            let project_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [&project_text],
                |row| row.get(0),
            )?;
            if !project_exists {
                return Err(StoreError::ProjectNotFound);
            }

            let runs = {
                let mut statement = transaction.prepare(
                    "SELECT context_json,state FROM runs WHERE project_id=?1 ORDER BY rowid LIMIT ?2",
                )?;
                let rows = statement.query_map(params![project_text, query_limit], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                let mut records = Vec::new();
                for row in rows {
                    let (context, state) = row?;
                    records.push(RunRecord {
                        context: serde_json::from_str(&context)?,
                        state: parse_run_state(&state)?,
                    });
                    if records.len() > max_records {
                        return Err(StoreError::LimitExceeded);
                    }
                }
                records
            };
            let attempts = {
                let mut statement = transaction.prepare(
                    "SELECT a.run_id,a.attempt_id,a.state,a.route_json,a.owner_seat,a.owner_generation
                     FROM attempts a JOIN runs r ON r.id=a.run_id
                     WHERE r.project_id=?1 ORDER BY r.rowid,a.rowid LIMIT ?2",
                )?;
                let rows = statement.query_map(params![project_text, query_limit], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)?,
                    ))
                })?;
                let mut records = Vec::new();
                for row in rows {
                    let (run, attempt, state, route, seat, generation) = row?;
                    records.push(AttemptRecord {
                        run: parse_id(&run)?,
                        attempt: parse_id(&attempt)?,
                        state: parse_attempt_state(&state)?,
                        route: serde_json::from_str(&route)?,
                        owner: OwnerFence::new(
                            parse_id(&seat)?,
                            Generation::new(
                                u64::try_from(generation).map_err(|_| StoreError::MalformedRecord)?,
                            )
                            .map_err(|_| StoreError::MalformedRecord)?,
                        ),
                    });
                    if records.len() > max_records {
                        return Err(StoreError::LimitExceeded);
                    }
                }
                records
            };
            let effects = {
                let mut statement = transaction.prepare(
                    "SELECT e.run_id FROM effects e JOIN runs r ON r.id=e.run_id
                     WHERE r.project_id=?1 AND e.state IN ('intent','dispatched','unknown')
                     GROUP BY e.run_id ORDER BY MIN(r.rowid) LIMIT ?2",
                )?;
                let rows = statement.query_map(params![project_text, query_limit], |row| {
                    row.get::<_, String>(0)
                })?;
                let mut records = Vec::new();
                let mut run_ids = Vec::new();
                let effect_budget = max_records.saturating_sub(runs.len().saturating_add(attempts.len()));
                for row in rows {
                    run_ids.push(parse_id::<RunId>(&row?)?);
                    if run_ids.len() > effect_budget {
                        return Err(StoreError::LimitExceeded);
                    }
                }
                drop(statement);
                for run in run_ids {
                    let remaining = effect_budget.saturating_sub(records.len());
                    records.extend(load_unsettled_effects(&transaction, run, remaining)?);
                    if records.len() > effect_budget {
                        return Err(StoreError::LimitExceeded);
                    }
                }
                records
            };
            let obligations = {
                let mut statement = transaction.prepare(
                    "SELECT q.id,q.task_id,q.owner,q.state,q.predecessor,q.successor
                     FROM queue_items q JOIN tasks t ON t.id=q.task_id
                     WHERE t.project_id=?1 AND q.state='pending' ORDER BY q.rowid LIMIT ?2",
                )?;
                let rows = statement.query_map(params![project_text, query_limit], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                    ))
                })?;
                let mut records = Vec::new();
                for row in rows {
                    let (id, task, owner, state, predecessor, successor) = row?;
                    records.push(QueueItemSnapshot {
                        id: parse_id(&id)?,
                        task: parse_id(&task)?,
                        owner: parse_id(&owner)?,
                        state,
                        predecessor: predecessor.map(|value| parse_id(&value)).transpose()?,
                        successor: successor.map(|value| parse_id(&value)).transpose()?,
                    });
                    if records.len() > max_records {
                        return Err(StoreError::LimitExceeded);
                    }
                }
                records
            };
            let wakes = load_pending_wakes(&transaction, project, None, max_records)?;
            let owners = {
                let mut statement = transaction.prepare(
                    "SELECT seat_id,generation,expires_at FROM owner_leases
                     WHERE seat_id IN (
                         SELECT q.owner FROM queue_items q JOIN tasks t ON t.id=q.task_id WHERE t.project_id=?1
                         UNION SELECT r.owner_seat FROM runs r WHERE r.project_id=?1
                         UNION SELECT seat_id FROM seat_lifecycle WHERE project_id=?1
                         UNION SELECT seat_id FROM human_control_state WHERE project_id=?1
                     ) ORDER BY seat_id LIMIT ?2",
                )?;
                let rows = statement.query_map(params![project_text, query_limit], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })?;
                let mut records = Vec::new();
                for row in rows {
                    let (seat, generation, expiry) = row?;
                    records.push(OwnerLease {
                        fence: OwnerFence::new(
                            parse_id(&seat)?,
                            Generation::new(
                                u64::try_from(generation).map_err(|_| StoreError::MalformedRecord)?,
                            )
                            .map_err(|_| StoreError::MalformedRecord)?,
                        ),
                        expires_at: parse_timestamp(&expiry)?,
                    });
                    if records.len() > max_records {
                        return Err(StoreError::LimitExceeded);
                    }
                }
                records
            };
            let seats = {
                let mut statement = transaction.prepare(
                    "SELECT seat_id,state,last_activity_utc,source_revision,revision
                     FROM seat_lifecycle WHERE project_id=?1 ORDER BY seat_id LIMIT ?2",
                )?;
                let rows = statement.query_map(params![project_text, query_limit], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, i64>(4)?,
                    ))
                })?;
                let mut records = Vec::new();
                for row in rows {
                    let (seat, state, activity, source_revision, revision) = row?;
                    records.push(SeatLifecycleRecord {
                        project,
                        seat: parse_id(&seat)?,
                        state: parse_seat_lifecycle_state(&state)?,
                        last_activity_utc: parse_timestamp(&activity)?,
                        source_revision: serde_json::from_str(&source_revision)?,
                        revision: u64::try_from(revision).map_err(|_| StoreError::MalformedRecord)?,
                    });
                    if records.len() > max_records {
                        return Err(StoreError::LimitExceeded);
                    }
                }
                records
            };
            let human_control_leases = {
                let mut statement = transaction.prepare(
                    "SELECT seat_id,generation,control_revision,expires_at FROM human_control_state
                     WHERE project_id=?1 ORDER BY seat_id LIMIT ?2",
                )?;
                let rows = statement.query_map(params![project_text, query_limit], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<i64>>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, Option<String>>(3)?,
                    ))
                })?;
                let mut records = Vec::new();
                for row in rows {
                    let (seat, generation, control_revision, expiry) = row?;
                    let revoked = expiry.is_none();
                    let expires_at = expiry.map(|value| parse_timestamp(&value)).transpose()?;
                    records.push(HumanControlLeaseRecord {
                        project,
                        seat: parse_id(&seat)?,
                        generation: generation
                            .map(|value| {
                                Generation::new(
                                    u64::try_from(value).map_err(|_| StoreError::MalformedRecord)?,
                                )
                                .map_err(|_| StoreError::MalformedRecord)
                            })
                            .transpose()?,
                        control_revision: u64::try_from(control_revision)
                            .map_err(|_| StoreError::MalformedRecord)?,
                        expires_at,
                        revoked,
                    });
                    if records.len() > max_records {
                        return Err(StoreError::LimitExceeded);
                    }
                }
                records
            };
            let staged_writes = load_pending_staged_writes(&transaction, project, max_records)?;
            let total = runs
                .len()
                .saturating_add(attempts.len())
                .saturating_add(effects.len())
                .saturating_add(obligations.len())
                .saturating_add(wakes.len())
                .saturating_add(owners.len())
                .saturating_add(seats.len())
                .saturating_add(human_control_leases.len())
                .saturating_add(staged_writes.len());
            if total > max_records {
                return Err(StoreError::LimitExceeded);
            }
            transaction.commit()?;
            Ok(StartupSnapshot {
                project,
                cursor,
                runs,
                attempts,
                unsettled_effects: effects,
                obligations,
                wakes,
                owners,
                seats,
                human_control_leases,
                staged_writes,
            })
        })
    }

    /// Persists operational seat lifecycle state using an expected revision and owner fence.
    ///
    /// User-configured thresholds remain in authored settings.
    ///
    /// # Errors
    ///
    /// Returns a project, fence, revision-conflict, serialization, or database error.
    #[allow(clippy::needless_pass_by_value, clippy::too_many_arguments)]
    pub fn set_seat_lifecycle(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_revision: u64,
        state: SeatLifecycleState,
        last_activity_utc: Timestamp,
        source_revision: SourceRevision,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        self.set_seat_lifecycle_inner(
            command_id,
            project,
            seat,
            expected_revision,
            state,
            last_activity_utc,
            source_revision,
            fence,
            None,
        )
    }

    /// Applies lifecycle state with snapshot, control, and lifecycle revision checks in one write transaction.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RevisionConflict`] for stale lifecycle, event-cursor, or control
    /// revisions; [`StoreError::LifecycleBlocked`] when dormancy has active blockers; or an owner,
    /// serialization, or database error.
    #[allow(clippy::needless_pass_by_value, clippy::too_many_arguments)]
    pub fn set_seat_lifecycle_checked(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_revision: u64,
        state: SeatLifecycleState,
        last_activity_utc: Timestamp,
        source_revision: SourceRevision,
        fence: OwnerFence,
        preconditions: LifecyclePreconditions,
    ) -> Result<CommitReceipt, StoreError> {
        self.set_seat_lifecycle_inner(
            command_id,
            project,
            seat,
            expected_revision,
            state,
            last_activity_utc,
            source_revision,
            fence,
            Some(preconditions),
        )
    }

    #[allow(
        clippy::needless_pass_by_value,
        clippy::too_many_arguments,
        clippy::too_many_lines
    )]
    fn set_seat_lifecycle_inner(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_revision: u64,
        state: SeatLifecycleState,
        last_activity_utc: Timestamp,
        source_revision: SourceRevision,
        fence: OwnerFence,
        preconditions: Option<LifecyclePreconditions>,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = if let Some(preconditions) = &preconditions {
            payload_hash(
                "set_seat_lifecycle_checked",
                &(
                    project,
                    seat,
                    expected_revision,
                    state,
                    last_activity_utc,
                    &source_revision,
                    fence,
                    preconditions,
                ),
            )?
        } else {
            payload_hash(
                "set_seat_lifecycle",
                &(
                    project,
                    seat,
                    expected_revision,
                    state,
                    last_activity_utc,
                    &source_revision,
                    fence,
                ),
            )?
        };
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            if fence.seat != seat {
                return Err(StoreError::WrongOwner);
            }
            let now = preconditions
                .as_ref()
                .map_or_else(Timestamp::now, |value| value.now);
            validate_fence_at(&transaction, fence, now.as_utc())?;
            let project_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [project.to_string()],
                |row| row.get(0),
            )?;
            if !project_exists {
                return Err(StoreError::ProjectNotFound);
            }
            let stored_revision: Option<i64> = transaction
                .query_row(
                    "SELECT revision FROM seat_lifecycle WHERE project_id=?1 AND seat_id=?2",
                    params![project.to_string(), seat.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let stored_revision = stored_revision
                .map(|revision| u64::try_from(revision).map_err(|_| StoreError::MalformedRecord))
                .transpose()?
                .unwrap_or(0);
            if stored_revision != expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            if let Some(guard) = &preconditions {
                if current_cursor(&transaction)? != guard.expected_snapshot_cursor {
                    return Err(StoreError::RevisionConflict);
                }
                let control_revision: Option<i64> = transaction
                    .query_row(
                        "SELECT control_revision FROM human_control_state WHERE project_id=?1 AND seat_id=?2",
                        params![project.to_string(), seat.to_string()],
                        |row| row.get(0),
                    )
                    .optional()?;
                let control_revision = control_revision
                    .map(|revision| u64::try_from(revision).map_err(|_| StoreError::MalformedRecord))
                    .transpose()?
                    .unwrap_or(0);
                if control_revision != guard.expected_control_revision {
                    return Err(StoreError::RevisionConflict);
                }
            }
            if state == SeatLifecycleState::Dormant
                && has_lifecycle_blockers(&transaction, project, seat, fence, now)?
            {
                return Err(StoreError::LifecycleBlocked);
            }
            let next_revision = expected_revision
                .checked_add(1)
                .ok_or(StoreError::MalformedRecord)?;
            let source_revision = serde_json::to_string(&source_revision)?;
            transaction.execute(
                "INSERT INTO seat_lifecycle(project_id,seat_id,state,last_activity_utc,source_revision,revision)
                 VALUES(?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(project_id,seat_id) DO UPDATE SET state=excluded.state,
                    last_activity_utc=excluded.last_activity_utc,source_revision=excluded.source_revision,
                    revision=excluded.revision",
                params![
                    project.to_string(),
                    seat.to_string(),
                    seat_lifecycle_state_text(state),
                    last_activity_utc.as_utc().to_rfc3339(),
                    source_revision,
                    i64::try_from(next_revision).map_err(|_| StoreError::MalformedRecord)?,
                ],
            )?;
            let scope = Scope::new(project, None, None).map_err(|_| StoreError::MalformedRecord)?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Seat(seat),
                next_aggregate_version(&transaction, "seat", &seat.to_string())?,
                command_id,
                Actor::Seat(seat),
                DomainEvent::DormancyChanged {
                    dormant: state == SeatLifecycleState::Dormant,
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: None,
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Records a failed wake delivery while keeping the wake pending for retry.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::WakeNotEligible`] for a missing/terminal wake,
    /// [`StoreError::RevisionConflict`] for a stale retry revision, or a database error.
    pub fn defer_wake(
        &self,
        command_id: CommandId,
        project: ProjectId,
        wake: WakeId,
        expected_revision: u64,
        next_attempt_at: Timestamp,
        failure: WakeFailure,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash(
            "defer_wake",
            &(project, wake, expected_revision, next_attempt_at, failure),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let row: Option<(String, i64)> = transaction
                .query_row(
                    "SELECT task_id,revision FROM wake_intents WHERE id=?1 AND project_id=?2 AND state='pending' AND stop_reason IS NULL",
                    params![wake.to_string(), project.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((task, stored_revision)) = row else {
                return Err(StoreError::WakeNotEligible);
            };
            let task = parse_id::<TaskId>(&task)?;
            if u64::try_from(stored_revision).map_err(|_| StoreError::MalformedRecord)?
                != expected_revision
            {
                return Err(StoreError::RevisionConflict);
            }
            let next_revision = expected_revision
                .checked_add(1)
                .ok_or(StoreError::MalformedRecord)?;
            let changed = transaction.execute(
                "UPDATE wake_intents SET attempts=attempts+1,next_attempt_at=?3,last_failure=?4,revision=?5
                 WHERE id=?1 AND project_id=?2 AND state='pending' AND stop_reason IS NULL AND revision=?6",
                params![
                    wake.to_string(),
                    project.to_string(),
                    next_attempt_at.as_utc().to_rfc3339(),
                    wake_failure_text(failure),
                    i64::try_from(next_revision).map_err(|_| StoreError::MalformedRecord)?,
                    i64::try_from(expected_revision).map_err(|_| StoreError::MalformedRecord)?,
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::RevisionConflict);
            }
            let receipt = CommitReceipt {
                command_id,
                first_cursor: None,
                last_cursor: None,
                task: Some(task),
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Permanently stops a pending wake after retry exhaustion without deleting its history.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RevisionConflict`] for a stale wake revision,
    /// [`StoreError::WakeNotEligible`] for a missing or non-pending wake, or a database/record error.
    pub fn stop_wake(
        &self,
        command_id: CommandId,
        project: ProjectId,
        wake: WakeId,
        expected_revision: u64,
        reason: WakeStopReason,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("stop_wake", &(project, wake, expected_revision, reason))?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let row: Option<(String, i64, String, Option<String>)> = transaction
                .query_row(
                    "SELECT task_id,revision,state,stop_reason FROM wake_intents WHERE id=?1 AND project_id=?2",
                    params![wake.to_string(), project.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((task, stored_revision, state, stop_reason)) = row else {
                return Err(StoreError::WakeNotEligible);
            };
            if u64::try_from(stored_revision).map_err(|_| StoreError::MalformedRecord)? != expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            if state != "pending" || stop_reason.is_some() {
                return Err(StoreError::WakeNotEligible);
            }
            let next_revision = expected_revision.checked_add(1).ok_or(StoreError::MalformedRecord)?;
            let changed = transaction.execute(
                "UPDATE wake_intents SET stop_reason=?3,revision=?4
                 WHERE id=?1 AND project_id=?2 AND state='pending' AND stop_reason IS NULL AND revision=?5",
                params![
                    wake.to_string(),
                    project.to_string(),
                    wake_stop_reason_text(reason),
                    i64::try_from(next_revision).map_err(|_| StoreError::MalformedRecord)?,
                    i64::try_from(expected_revision).map_err(|_| StoreError::MalformedRecord)?,
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::RevisionConflict);
            }
            let receipt = CommitReceipt {
                command_id,
                first_cursor: None,
                last_cursor: None,
                task: Some(parse_id(&task)?),
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Returns pending wakes whose persisted retry time is due, in insertion order.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::LimitExceeded`] for an invalid limit, or a database/record error.
    pub fn pending_wakes_due(
        &self,
        project: ProjectId,
        now: Timestamp,
        limit: usize,
    ) -> Result<Vec<WakeIntent>, StoreError> {
        if limit == 0 || limit > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT id,project_id,task_id,target_seat,state,attempts,revision,next_attempt_at,last_failure,stop_reason
                 FROM wake_intents WHERE project_id=?1 AND state='pending' AND stop_reason IS NULL
                 AND (next_attempt_at IS NULL OR next_attempt_at<=?2) ORDER BY rowid LIMIT ?3",
            )?;
            let rows = statement.query_map(
                params![
                    project.to_string(),
                    now.as_utc().to_rfc3339(),
                    i64::try_from(limit + 1).map_err(|_| StoreError::LimitExceeded)?,
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, i64>(6)?,
                        row.get::<_, Option<String>>(7)?,
                        row.get::<_, Option<String>>(8)?,
                        row.get::<_, Option<String>>(9)?,
                    ))
                },
            )?;
            let mut wakes = Vec::new();
            for row in rows {
                let (id, project, task, target, state, attempts, revision, next_attempt_at, last_failure, stop_reason) = row?;
                if wakes.len() == limit {
                    return Err(StoreError::LimitExceeded);
                }
                wakes.push(WakeIntent {
                    id: parse_id(&id)?,
                    project: parse_id(&project)?,
                    task: parse_id(&task)?,
                    target: parse_id(&target)?,
                    state: parse_wake_state(&state)?,
                    attempts: u32::try_from(attempts).map_err(|_| StoreError::MalformedRecord)?,
                    revision: u64::try_from(revision).map_err(|_| StoreError::MalformedRecord)?,
                    next_attempt_at: next_attempt_at.map(|value| parse_timestamp(&value)).transpose()?,
                    last_failure: last_failure.map(|value| parse_wake_failure(&value)).transpose()?,
                    stop_reason: stop_reason.map(|value| parse_wake_stop_reason(&value)).transpose()?,
                });
            }
            Ok(wakes)
        })
    }

    /// Sets or revokes a project-scoped human-control lease using an expected revision.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RevisionConflict`] for a stale control revision,
    /// [`StoreError::StaleFence`] for an expired lease or invalid owner generation, or a
    /// project/database error.
    #[allow(clippy::needless_pass_by_value, clippy::too_many_lines)]
    pub fn set_human_control_lease(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_revision: u64,
        lease: Option<HumanControlLease>,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash(
            "set_human_control_lease",
            &(project, seat, expected_revision, &lease),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            if lease
                .as_ref()
                .is_some_and(|value| value.project != project || value.seat != seat)
            {
                return Err(StoreError::WrongOwner);
            }
            let exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [project.to_string()],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(StoreError::ProjectNotFound);
            }
            let stored: Option<(Option<i64>, i64, Option<String>)> = transaction
                .query_row(
                    "SELECT generation,control_revision,expires_at FROM human_control_state
                     WHERE project_id=?1 AND seat_id=?2",
                    params![project.to_string(), seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let stored_revision = stored
                .as_ref()
                .map(|(_, revision, _)| u64::try_from(*revision).map_err(|_| StoreError::MalformedRecord))
                .transpose()?
                .unwrap_or(0);
            if stored_revision != expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            if lease
                .as_ref()
                .is_some_and(|value| value.expires_at.as_utc() <= chrono::Utc::now())
            {
                return Err(StoreError::StaleFence);
            }
            let next_revision = expected_revision
                .checked_add(1)
                .ok_or(StoreError::MalformedRecord)?;
            let next_revision_sql =
                i64::try_from(next_revision).map_err(|_| StoreError::MalformedRecord)?;
            if let Some(lease) = &lease {
                if lease.control_revision != next_revision {
                    return Err(StoreError::RevisionConflict);
                }
                validate_fence(
                    &transaction,
                    OwnerFence::new(seat, lease.generation),
                )?;
                transaction.execute(
                    "INSERT INTO human_control_state(project_id,seat_id,generation,control_revision,expires_at)
                     VALUES(?1,?2,?3,?4,?5)
                     ON CONFLICT(project_id,seat_id) DO UPDATE SET generation=excluded.generation,
                        control_revision=excluded.control_revision,expires_at=excluded.expires_at",
                    params![
                        project.to_string(),
                        seat.to_string(),
                        i64::try_from(lease.generation.get()).map_err(|_| StoreError::MalformedRecord)?,
                        i64::try_from(lease.control_revision).map_err(|_| StoreError::MalformedRecord)?,
                        lease.expires_at.as_utc().to_rfc3339(),
                    ],
                )?;
            } else {
                let expected_revision_sql =
                    i64::try_from(expected_revision).map_err(|_| StoreError::MalformedRecord)?;
                if stored.is_some() {
                    let changed = transaction.execute(
                        "UPDATE human_control_state SET control_revision=?3,expires_at=NULL
                         WHERE project_id=?1 AND seat_id=?2 AND control_revision=?4",
                        params![project.to_string(), seat.to_string(), next_revision_sql, expected_revision_sql],
                    )?;
                    if changed != 1 {
                        return Err(StoreError::RevisionConflict);
                    }
                } else {
                    transaction.execute(
                        "INSERT INTO human_control_state(project_id,seat_id,generation,control_revision,expires_at)
                         VALUES(?1,?2,NULL,?3,NULL)",
                        params![project.to_string(), seat.to_string(), next_revision_sql],
                    )?;
                }
            }
            let receipt = CommitReceipt {
                command_id,
                first_cursor: None,
                last_cursor: None,
                task: None,
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Returns a human-control lease only while it is active at `now`.
    ///
    /// # Errors
    ///
    /// Returns a database, malformed-record, or timestamp parsing error.
    pub fn human_control_lease(
        &self,
        project: ProjectId,
        seat: SeatId,
        now: Timestamp,
    ) -> Result<Option<HumanControlLease>, StoreError> {
        self.with_connection(|connection| {
            let row: Option<(Option<i64>, i64, Option<String>)> = connection
                .query_row(
                    "SELECT generation,control_revision,expires_at FROM human_control_state
                     WHERE project_id=?1 AND seat_id=?2 AND expires_at IS NOT NULL",
                    params![project.to_string(), seat.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((Some(generation), control_revision, Some(expires_at))) = row else {
                return Ok(None);
            };
            let expires_at = parse_timestamp(&expires_at)?;
            if expires_at.as_utc() <= now.as_utc() {
                return Ok(None);
            }
            Ok(Some(HumanControlLease {
                project,
                seat,
                generation: Generation::new(
                    u64::try_from(generation).map_err(|_| StoreError::MalformedRecord)?,
                )
                .map_err(|_| StoreError::MalformedRecord)?,
                control_revision: u64::try_from(control_revision)
                    .map_err(|_| StoreError::MalformedRecord)?,
                expires_at,
            }))
        })
    }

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
            if u64::try_from(generation).map_err(|_| StoreError::MalformedRecord)?
                != fence.generation.get()
                || expires_at.as_utc() <= now.as_utc()
            {
                return Err(StoreError::StaleFence);
            }
            Ok(())
        })
    }

    /// Marks a pending wake as delivered after the external notification succeeds.
    ///
    /// # Errors
    ///
    /// Returns an error if the wake is not pending or the database is unavailable.
    pub fn mark_wake_delivered(&self, wake: WakeId) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let project: String = transaction.query_row(
                "SELECT project_id FROM wake_intents WHERE id=?1 AND state='pending' AND stop_reason IS NULL",
                [wake.to_string()],
                |row| row.get(0),
            )?;
            let project = parse_id::<ProjectId>(&project)?;
            let changed = transaction.execute("UPDATE wake_intents SET state='delivered', attempts=attempts+1 WHERE id=?1 AND state='pending' AND stop_reason IS NULL", [wake.to_string()])?;
            if changed != 1 { return Err(StoreError::MalformedRecord); }
            routine::occurrence_delivered(&transaction, project, wake, Timestamp::now())?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Persists the immutable authored-source pin and initial run transition.
    ///
    /// # Errors
    ///
    /// Returns a typed store error if the command conflicts, the fence or task owner is invalid,
    /// the task/project is missing, or persistence fails.
    #[allow(clippy::needless_pass_by_value)]
    pub fn begin_run(
        &self,
        command_id: CommandId,
        context: RunContext,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("begin_run", &context)?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_fence(&transaction, context.owner)?;
            let project_text: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM tasks WHERE id=?1",
                    [context.task.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(project_text) = project_text else {
                return Err(StoreError::TaskNotFound);
            };
            if parse_id::<ProjectId>(&project_text)? != context.scope.project() {
                return Err(StoreError::ProjectNotFound);
            }
            validate_unblocked_pending_obligation(&transaction, context.task, context.owner.seat)?;
            let existing: Option<String> = transaction
                .query_row(
                    "SELECT context_json FROM runs WHERE id=?1",
                    [context.run.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if existing.is_some() {
                return Err(StoreError::InvalidTransition);
            }
            transaction.execute(
                "INSERT INTO runs(id,project_id,task_id,context_json,state,owner_seat,owner_generation) VALUES(?1,?2,?3,?4,'running',?5,?6)",
                params![
                    context.run.to_string(),
                    context.scope.project().to_string(),
                    context.task.to_string(),
                    serde_json::to_string(&context)?,
                    context.owner.seat.to_string(),
                    i64::try_from(context.owner.generation.get()).map_err(|_| StoreError::MalformedRecord)?,
                ],
            )?;
            routine::occurrence_started(
                &transaction,
                context.scope.project(),
                context.task,
                context.run,
                Timestamp::now(),
            )?;
            append_event(
                &transaction,
                &context.scope,
                AggregateId::Run(context.run),
                1,
                command_id,
                Actor::Seat(context.owner.seat),
                DomainEvent::RunTransitioned {
                    run: context.run,
                    state: RunState::Running,
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(current_cursor(&transaction)?),
                last_cursor: Some(current_cursor(&transaction)?),
                task: Some(context.task),
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Persists an approved provider route before the attempt can be dispatched.
    ///
    /// # Errors
    ///
    /// Returns a typed store error if the run/fence is invalid, the route source is not pinned,
    /// the attempt already exists, or persistence fails.
    #[allow(clippy::needless_pass_by_value, clippy::too_many_lines)]
    pub fn start_attempt(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        route: AttemptRouteSnapshot,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("start_attempt", &(run, attempt, &route, fence))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let (receipt, _) = start_attempt_in_transaction(
                &transaction,
                command_id,
                run,
                attempt,
                &route,
                fence,
                &payload_hash,
            )?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Applies one legal terminal attempt transition under the current owner fence.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidTransition`] for an illegal transition,
    /// [`StoreError::AttemptNotFound`] for an unknown attempt, or a fence/database error.
    pub fn transition_attempt(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        state: AttemptState,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("transition_attempt", &(run, attempt, state, fence))?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_run_owner_fence(&transaction, run, fence)?;
            let context: RunContext = load_run_context(&transaction, run)?;
            let current: Option<String> = transaction
                .query_row(
                    "SELECT state FROM attempts WHERE run_id=?1 AND attempt_id=?2",
                    params![run.to_string(), attempt.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(current) = current else {
                return Err(StoreError::AttemptNotFound);
            };
            if parse_attempt_state(&current)? != AttemptState::Running || state == AttemptState::Running {
                return Err(StoreError::InvalidTransition);
            }
            transaction.execute(
                "UPDATE attempts SET state=?3 WHERE run_id=?1 AND attempt_id=?2 AND state='running'",
                params![run.to_string(), attempt.to_string(), attempt_state_text(state)],
            )?;
            let cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Attempt(attempt),
                next_aggregate_version(&transaction, "attempt", &attempt.to_string())?,
                command_id,
                Actor::Seat(fence.seat),
                DomainEvent::AttemptTransitioned { run, attempt, state },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: Some(context.task),
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Atomically cancels a running run and its active attempt.
    ///
    /// The receipt is checked before state or fence validation so retries return the original
    /// result. The run-owner fence and the persisted attempt-owner fence must both match. The
    /// transaction emits `RunTransitioned` before `AttemptTransitioned`; callers should signal
    /// cancellation only after this method commits. Dispatched effects are not settled here.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidTransition`] unless both the run and attempt are running,
    /// [`StoreError::AttemptNotFound`] for an unknown attempt, or a fence/database error.
    pub fn cancel_run_attempt(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("cancel_run_attempt", &(run, attempt, fence))?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_run_owner_fence(&transaction, run, fence)?;
            let attempt_row: Option<(String, String, i64)> = transaction
                .query_row(
                    "SELECT state,owner_seat,owner_generation FROM attempts WHERE run_id=?1 AND attempt_id=?2",
                    params![run.to_string(), attempt.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((attempt_state, owner_seat, owner_generation)) = attempt_row else {
                return Err(StoreError::AttemptNotFound);
            };
            let attempt_fence = OwnerFence::new(
                parse_id(&owner_seat)?,
                Generation::new(
                    u64::try_from(owner_generation).map_err(|_| StoreError::MalformedRecord)?,
                )
                .map_err(|_| StoreError::MalformedRecord)?,
            );
            if attempt_fence != fence || parse_attempt_state(&attempt_state)? != AttemptState::Running
            {
                return Err(StoreError::InvalidTransition);
            }

            let context = load_run_context(&transaction, run)?;
            transaction.execute(
                "UPDATE runs SET state='cancelled' WHERE id=?1 AND state='running'",
                [run.to_string()],
            )?;
            let run_cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Run(run),
                next_aggregate_version(&transaction, "run", &run.to_string())?,
                command_id,
                Actor::Seat(fence.seat),
                DomainEvent::RunTransitioned {
                    run,
                    state: RunState::Cancelled,
                },
            )?;
            transaction.execute(
                "UPDATE attempts SET state='cancelled' WHERE run_id=?1 AND attempt_id=?2 AND state='running'",
                params![run.to_string(), attempt.to_string()],
            )?;
            let attempt_cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Attempt(attempt),
                next_aggregate_version(&transaction, "attempt", &attempt.to_string())?,
                command_id,
                Actor::Seat(fence.seat),
                DomainEvent::AttemptTransitioned {
                    run,
                    attempt,
                    state: AttemptState::Cancelled,
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(run_cursor),
                last_cursor: Some(attempt_cursor),
                task: Some(context.task),
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Applies a terminal run transition under the current owner fence.
    ///
    /// Cancelling is rejected while any attempt is running. Use
    /// [`Store::cancel_run_attempt`] to atomically cancel a run with its active attempt.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidTransition`] for an illegal transition,
    /// [`StoreError::RunNotFound`] for an unknown run, or a fence/database error.
    pub fn transition_run(
        &self,
        command_id: CommandId,
        run: RunId,
        state: RunState,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("transition_run", &(run, state, fence))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_run_owner_fence(&transaction, run, fence)?;
            if state == RunState::Running {
                return Err(StoreError::InvalidTransition);
            }
            if state == RunState::Interrupted {
                let has_running_attempt: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND state='running')",
                    [run.to_string()],
                    |row| row.get(0),
                )?;
                let has_unsettled_effect: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM effects WHERE run_id=?1 AND state IN ('intent','dispatched','unknown'))",
                    [run.to_string()],
                    |row| row.get(0),
                )?;
                if has_running_attempt || has_unsettled_effect {
                    return Err(StoreError::InvalidTransition);
                }
            }
            let context = load_run_context(&transaction, run)?;
            if state == RunState::Cancelled {
                let has_running_attempt: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND state='running')",
                    [run.to_string()],
                    |row| row.get(0),
                )?;
                if has_running_attempt {
                    return Err(StoreError::InvalidTransition);
                }
            }
            transaction.execute(
                "UPDATE runs SET state=?2 WHERE id=?1 AND state='running'",
                params![run.to_string(), run_state_text(state)],
            )?;
            routine::occurrence_run_transition(
                &transaction,
                context.scope.project(),
                run,
                state,
                Timestamp::now(),
            )?;
            let cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Run(run),
                next_aggregate_version(&transaction, "run", &run.to_string())?,
                command_id,
                Actor::Seat(fence.seat),
                DomainEvent::RunTransitioned { run, state },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: Some(context.task),
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Returns a bounded, single-transaction view of active runs and unresolved effects.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::LimitExceeded`] if the snapshot exceeds the safety bound, or a
    /// database/serialization error if persisted data cannot be read.
    #[allow(clippy::too_many_lines)]
    pub fn recovery_snapshot(&self, project: ProjectId) -> Result<RecoverySnapshot, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let cursor = current_cursor(&transaction)?;
            let runs = {
                let mut statement = transaction.prepare(
                    "SELECT context_json,state FROM runs WHERE project_id=?1 AND state IN ('running','interrupted') ORDER BY rowid LIMIT 10001",
                )?;
                let rows = statement.query_map([project.to_string()], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                let mut runs = Vec::new();
                for row in rows {
                    let (context, state) = row?;
                    runs.push(RunRecord {
                        context: serde_json::from_str(&context)?,
                        state: parse_run_state(&state)?,
                    });
                }
                runs
            };
            if runs.len() > 10_000 {
                return Err(StoreError::LimitExceeded);
            }
            let run_ids = runs.iter().map(|record| record.context.run).collect::<Vec<_>>();
            let mut attempts = Vec::new();
            let mut effects = Vec::new();
            for run in run_ids {
                let attempt_records = {
                    let mut statement = transaction.prepare(
                        "SELECT attempt_id,state,route_json,owner_seat,owner_generation FROM attempts WHERE run_id=?1 ORDER BY rowid LIMIT 10001",
                    )?;
                    let rows = statement.query_map([run.to_string()], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?, row.get::<_, i64>(4)?))
                    })?;
                    let mut items = Vec::new();
                    for row in rows {
                        let (attempt, state, route, seat, generation) = row?;
                        items.push(AttemptRecord {
                            run,
                            attempt: parse_id(&attempt)?,
                            state: parse_attempt_state(&state)?,
                            route: serde_json::from_str(&route)?,
                            owner: OwnerFence::new(
                                parse_id(&seat)?,
                                Generation::new(u64::try_from(generation).map_err(|_| StoreError::MalformedRecord)?)
                                    .map_err(|_| StoreError::MalformedRecord)?,
                            ),
                        });
                    }
                    items
                };
                if attempt_records.len() > 10_000 {
                    return Err(StoreError::LimitExceeded);
                }
                attempts.extend(attempt_records);
                let effect_records =
                    load_unsettled_effects(&transaction, run, 10_000usize.saturating_sub(effects.len()))?;
                if effect_records.len() > 10_000 {
                    return Err(StoreError::LimitExceeded);
                }
                effects.extend(effect_records);
            }
            let terminal_effect_runs = {
                let mut statement = transaction.prepare(
                    "SELECT DISTINCT r.id FROM runs r JOIN effects e ON e.run_id=r.id WHERE r.project_id=?1 AND r.state!='running' AND e.state IN ('intent','dispatched','unknown') ORDER BY r.rowid LIMIT 10001",
                )?;
                let rows = statement.query_map([project.to_string()], |row| row.get::<_, String>(0))?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            if terminal_effect_runs.len() > 10_000 {
                return Err(StoreError::LimitExceeded);
            }
            for run in terminal_effect_runs {
                let run = parse_id::<RunId>(&run)?;
                let remaining = 10_000usize.saturating_sub(effects.len());
                effects.extend(load_unsettled_effects(&transaction, run, remaining)?);
                if effects.len() > 10_000 {
                    return Err(StoreError::LimitExceeded);
                }
            }
            transaction.commit()?;
            Ok(RecoverySnapshot { project, cursor, runs, attempts, effects })
        })
    }

    /// Records a tool-effect intent before any external dispatch is authorized.
    ///
    /// # Errors
    ///
    /// Returns a typed store error if the run, attempt, fence, or effect transition is invalid, or
    /// if persistence fails.
    #[allow(clippy::too_many_arguments)]
    pub fn record_effect_intent(
        &self,
        command_id: CommandId,
        run: RunId,
        attempt: AttemptId,
        effect: EffectId,
        call: ToolCallId,
        tool_name: &str,
        arguments_hash: ContentHash,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash(
            "record_effect_intent",
            &(
                run,
                attempt,
                effect,
                call,
                tool_name,
                &arguments_hash,
                fence,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_run_owner_fence(&transaction, run, fence)?;
            let context = load_run_context(&transaction, run)?;
            seat_view::ensure_automatic_admission(
                &transaction,
                context.scope.project(),
                fence.seat,
                Timestamp::now(),
            )?;
            validate_unblocked_pending_obligation(&transaction, context.task, fence.seat)?;
            let attempt_state: Option<String> = transaction
                .query_row(
                    "SELECT state FROM attempts WHERE run_id=?1 AND attempt_id=?2",
                    params![run.to_string(), attempt.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if attempt_state.as_deref() != Some("running") {
                return Err(if attempt_state.is_some() { StoreError::InvalidTransition } else { StoreError::AttemptNotFound });
            }
            transaction.execute(
                "INSERT INTO effects(effect_id,run_id,attempt_id,call_id,tool_name,arguments_hash,state) VALUES(?1,?2,?3,?4,?5,?6,'intent')",
                params![effect.to_string(), run.to_string(), attempt.to_string(), call.to_string(), tool_name, arguments_hash.as_str()],
            )?;
            let cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Effect(effect),
                1,
                command_id,
                Actor::Seat(fence.seat),
                DomainEvent::EffectIntent { run, attempt, effect, call, tool_name: tool_name.to_owned(), arguments_hash },
            )?;
            let receipt = CommitReceipt { command_id, first_cursor: Some(cursor), last_cursor: Some(cursor), task: Some(context.task), queue_item: None };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Atomically records dispatch admission only while the run, attempt and owner fence remain active.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::EffectNotFound`] for an unknown effect,
    /// [`StoreError::InvalidTransition`] for a non-running run/attempt, or a fence/database error.
    pub fn mark_effect_dispatched(
        &self,
        command_id: CommandId,
        effect: EffectId,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("mark_effect_dispatched", &(effect, fence))?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_fence(&transaction, fence)?;
            let row: Option<(String, String, String)> = transaction
                .query_row(
                    "SELECT e.run_id,e.attempt_id,e.state FROM effects e WHERE e.effect_id=?1",
                    [effect.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((run, attempt, state)) = row else { return Err(StoreError::EffectNotFound); };
            let run = parse_id::<RunId>(&run)?;
            if state != "intent" { return Err(StoreError::InvalidTransition); }
            let project = validate_run_owner_fence(&transaction, run, fence)?;
            seat_view::ensure_automatic_admission(
                &transaction,
                project,
                fence.seat,
                Timestamp::now(),
            )?;
            let context = load_run_context(&transaction, run)?;
            validate_unblocked_pending_obligation(&transaction, context.task, fence.seat)?;
            let attempt_state: String = transaction.query_row(
                "SELECT state FROM attempts WHERE run_id=?1 AND attempt_id=?2",
                params![run.to_string(), attempt],
                |row| row.get(0),
            )?;
            if attempt_state != "running" { return Err(StoreError::InvalidTransition); }
            transaction.execute(
                "UPDATE effects SET state='dispatched',dispatch_seat=?2,dispatch_generation=?3 WHERE effect_id=?1 AND state='intent'",
                params![effect.to_string(), fence.seat.to_string(), i64::try_from(fence.generation.get()).map_err(|_| StoreError::MalformedRecord)?],
            )?;
            let receipt = CommitReceipt { command_id, first_cursor: None, last_cursor: None, task: None, queue_item: None };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Settles an admitted effect, accepting a matching late receipt after ownership changes.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::EffectNotDispatched`] before dispatch admission,
    /// [`StoreError::EffectOutcomeConflict`] for a conflicting receipt, or an identity/database
    /// error.
    pub fn settle_effect(
        &self,
        command_id: CommandId,
        effect: EffectId,
        outcome: ToolOutcome,
        recorded_dispatch_fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash(
            "settle_effect",
            &(effect, &outcome, recorded_dispatch_fence),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let row: Option<EffectSettlementRow> = transaction
                .query_row(
                    "SELECT e.state,e.dispatch_seat,e.dispatch_generation,e.outcome_json,r.context_json FROM effects e JOIN runs r ON r.id=e.run_id WHERE e.effect_id=?1",
                    [effect.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
                )
                .optional()?;
            let Some((state, seat, generation, prior_outcome, context_json)) = row else { return Err(StoreError::EffectNotFound); };
            if state == "intent" { return Err(StoreError::EffectNotDispatched); }
            let persisted_fence = seat
                .zip(generation)
                .map(|(seat, generation)| -> Result<OwnerFence, StoreError> {
                    Ok(OwnerFence::new(
                        parse_id(&seat)?,
                        Generation::new(
                            u64::try_from(generation).map_err(|_| StoreError::MalformedRecord)?,
                        )
                        .map_err(|_| StoreError::MalformedRecord)?,
                    ))
                })
                .transpose()?
                .ok_or(StoreError::MalformedRecord)?;
            if persisted_fence != recorded_dispatch_fence { return Err(StoreError::StaleFence); }
            if state == "settled" {
                let existing: ToolOutcome = serde_json::from_str(prior_outcome.as_deref().ok_or(StoreError::MalformedRecord)?)?;
                if existing != outcome { return Err(StoreError::EffectOutcomeConflict); }
                let receipt = CommitReceipt { command_id, first_cursor: None, last_cursor: None, task: None, queue_item: None };
                save_receipt(&transaction, &payload_hash, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }
            if state != "dispatched" && state != "unknown" { return Err(StoreError::InvalidTransition); }
            let context: RunContext = serde_json::from_str(&context_json)?;
            transaction.execute(
                "UPDATE effects SET state='settled',outcome_json=?2 WHERE effect_id=?1 AND state IN ('dispatched','unknown')",
                params![effect.to_string(), serde_json::to_string(&outcome)?],
            )?;
            let cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Effect(effect),
                next_aggregate_version(&transaction, "effect", &effect.to_string())?,
                command_id,
                Actor::Seat(recorded_dispatch_fence.seat),
                DomainEvent::EffectSettled { effect, outcome },
            )?;
            let receipt = CommitReceipt { command_id, first_cursor: Some(cursor), last_cursor: Some(cursor), task: Some(context.task), queue_item: None };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Persists deduplicated usage independently of the attempt terminal outcome.
    ///
    /// Usage reports are authorized by the immutable fence stored for the attempt. Late reports
    /// remain valid after that generation has expired, but a different generation is rejected.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::UsageConflict`] for conflicting or invalid revisions,
    /// [`StoreError::WrongOwner`] for a mismatched attempt fence, or a database/serialization error.
    #[allow(clippy::too_many_lines)]
    pub fn record_usage(
        &self,
        command_id: CommandId,
        usage: UsageRecord,
        attempt_fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("record_usage", &(&usage, attempt_fence))?;
        if usage.report_key.trim().is_empty()
            || (usage.status == UsageStatus::Unknown
                && (usage.tokens.is_some() || usage.cost.is_some()))
        {
            return Err(StoreError::UsageConflict);
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let context = load_run_context(&transaction, usage.run)?;
            if usage.scope != context.scope {
                return Err(StoreError::WrongOwner);
            }
            let attempt_row: Option<(String, String, i64)> = transaction
                .query_row(
                    "SELECT route_json,owner_seat,owner_generation FROM attempts WHERE run_id=?1 AND attempt_id=?2",
                    params![usage.run.to_string(), usage.attempt.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((route_json, attempt_owner, attempt_generation)) = attempt_row else {
                return Err(StoreError::AttemptNotFound);
            };
            let route: AttemptRouteSnapshot = serde_json::from_str(&route_json)?;
            let persisted_fence = OwnerFence {
                seat: parse_id(&attempt_owner)?,
                generation: Generation::new(
                    u64::try_from(attempt_generation).map_err(|_| StoreError::MalformedRecord)?,
                )
                .map_err(|_| StoreError::MalformedRecord)?,
            };
            if attempt_fence != persisted_fence || usage.seat != persisted_fence.seat {
                return Err(StoreError::WrongOwner);
            }
            if usage.route.provider != route.provider || usage.route.model != route.model {
                return Err(StoreError::InvalidTransition);
            }
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let prior: Option<(String, i64)> = transaction
                .query_row(
                    "SELECT payload_json,revision FROM usage_records WHERE run_id=?1 AND attempt_id=?2 AND report_key=?3",
                    params![usage.run.to_string(), usage.attempt.to_string(), &usage.report_key],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let revision = if let Some((prior, prior_revision)) = prior {
                let previous: UsageRecord = serde_json::from_str(&prior)?;
                if previous == usage {
                    let receipt = CommitReceipt {
                        command_id,
                        first_cursor: None,
                        last_cursor: None,
                        task: Some(context.task),
                        queue_item: None,
                    };
                    save_receipt(&transaction, &payload_hash, &receipt)?;
                    transaction.commit()?;
                    return Ok(receipt);
                }
                let immutable_match = previous.run == usage.run
                    && previous.attempt == usage.attempt
                    && previous.report_key == usage.report_key
                    && previous.scope == usage.scope
                    && previous.seat == usage.seat
                    && previous.route == usage.route
                    && previous.terminal_reason == usage.terminal_reason;
                if !immutable_match
                    || usage_status_rank(usage.status) <= usage_status_rank(previous.status)
                {
                    return Err(StoreError::UsageConflict);
                }
                let revision = u32::try_from(prior_revision)
                    .map_err(|_| StoreError::MalformedRecord)?
                    .checked_add(1)
                    .ok_or(StoreError::LimitExceeded)?;
                transaction.execute(
                    "UPDATE usage_records SET payload_json=?4,revision=?5 WHERE run_id=?1 AND attempt_id=?2 AND report_key=?3",
                    params![
                        usage.run.to_string(),
                        usage.attempt.to_string(),
                        &usage.report_key,
                        serde_json::to_string(&usage)?,
                        i64::from(revision),
                    ],
                )?;
                revision
            } else {
                transaction.execute(
                    "INSERT INTO usage_records(run_id,attempt_id,report_key,payload_json,revision) VALUES(?1,?2,?3,?4,1)",
                    params![
                        usage.run.to_string(),
                        usage.attempt.to_string(),
                        &usage.report_key,
                        serde_json::to_string(&usage)?,
                    ],
                )?;
                1
            };
            let cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Run(usage.run),
                next_aggregate_version(&transaction, "run", &usage.run.to_string())?,
                command_id,
                Actor::Seat(usage.seat),
                DomainEvent::UsageRecorded { usage, revision },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: Some(context.task),
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Durably records an artifact reference and its transcript event after the caller has
    /// written and verified the artifact bytes.
    ///
    /// Commits are allowed with the immutable original run fence or a fence recorded for an
    /// attempt. This preserves late terminal commits while allowing retries to use a fresh owner
    /// generation. This method does not verify filesystem bytes.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::CommandPayloadConflict`] if a command or run/sequence identifies a
    /// different artifact, [`StoreError::WrongOwner`] for a mismatched fence, or a database error.
    pub fn commit_transcript(
        &self,
        command_id: CommandId,
        run: RunId,
        artifact: ArtifactRef,
        sequence: u64,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("commit_transcript", &(run, &artifact, sequence, fence))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let context = load_run_context(&transaction, run)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_transcript_fence(&transaction, run, fence, &context)?;
            let sequence_sql = i64::try_from(sequence).map_err(|_| StoreError::LimitExceeded)?;
            let existing: Option<String> = transaction
                .query_row(
                    "SELECT artifact_json FROM transcripts WHERE run_id=?1 AND sequence=?2",
                    params![run.to_string(), sequence_sql],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(existing) = existing {
                let existing: ArtifactRef = serde_json::from_str(&existing)?;
                if existing != artifact {
                    return Err(StoreError::CommandPayloadConflict);
                }
                let receipt = CommitReceipt {
                    command_id,
                    first_cursor: None,
                    last_cursor: None,
                    task: Some(context.task),
                    queue_item: None,
                };
                save_receipt(&transaction, &payload_hash, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }
            transaction.execute(
                "INSERT INTO transcripts(run_id,sequence,artifact_json) VALUES(?1,?2,?3)",
                params![
                    run.to_string(),
                    sequence_sql,
                    serde_json::to_string(&artifact)?
                ],
            )?;
            let cursor = append_event(
                &transaction,
                &context.scope,
                AggregateId::Run(run),
                next_aggregate_version(&transaction, "run", &run.to_string())?,
                command_id,
                Actor::Seat(fence.seat),
                DomainEvent::TranscriptCommitted {
                    run,
                    artifact,
                    sequence,
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: Some(context.task),
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Returns the latest committed transcript sequence for a run.
    ///
    /// Returns `None` when the run has no committed transcript messages.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::MalformedRecord`] for a negative sequence or a database error.
    pub fn latest_transcript_sequence(&self, run: RunId) -> Result<Option<u64>, StoreError> {
        self.with_connection(|connection| {
            let latest: Option<i64> = connection.query_row(
                "SELECT MAX(sequence) FROM transcripts WHERE run_id=?1",
                [run.to_string()],
                |row| row.get(0),
            )?;
            latest
                .map(|sequence| u64::try_from(sequence).map_err(|_| StoreError::MalformedRecord))
                .transpose()
        })
    }

    /// Returns committed artifact references in transcript sequence order.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RunNotFound`] for an unknown run, or a database/serialization error.
    pub fn transcripts_for_run(&self, run: RunId) -> Result<Vec<TranscriptRecord>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT sequence,artifact_json FROM transcripts WHERE run_id=?1 ORDER BY sequence",
            )?;
            let records = statement
                .query_map([run.to_string()], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?
                .map(|row| {
                    let (sequence, artifact) = row?;
                    let sequence =
                        u64::try_from(sequence).map_err(|_| StoreError::MalformedRecord)?;
                    Ok(TranscriptRecord {
                        run,
                        sequence,
                        artifact: serde_json::from_str(&artifact)?,
                    })
                })
                .collect::<Result<Vec<_>, StoreError>>()?;
            Ok(records)
        })
    }

    /// Persists a write intent and its command receipt before creating the stage file.
    ///
    /// # Errors
    ///
    /// Returns a typed store error for invalid roots/paths, stale fences, command conflicts, or
    /// filesystem/database failures.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_staged_write(
        &self,
        command_id: CommandId,
        project_root: impl AsRef<Path>,
        project: ProjectId,
        run: RunId,
        path: ProjectRelativePath,
        expected_hash: Option<ContentHash>,
        bytes: &[u8],
        fence: OwnerFence,
    ) -> Result<FileWriteReceipt, StoreError> {
        let root = canonical_project_root(project_root.as_ref())?;
        let root_identity = root.to_string_lossy().into_owned();
        let new_hash = ContentHash::sha256(bytes);
        let payload_hash = payload_hash(
            "prepare_staged_write",
            &(
                &root_identity,
                project,
                run,
                &path,
                &expected_hash,
                &new_hash,
                fence,
            ),
        )?;
        let receipt = self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                let stored_root: String = transaction.query_row(
                    "SELECT root_identity FROM staged_writes WHERE command_id=?1",
                    [command_id.to_string()],
                    |row| row.get(0),
                )?;
                if stored_root != root_identity {
                    return Err(StoreError::CommandPayloadConflict);
                }
                return Ok(receipt);
            }
            validate_fence(&transaction, fence)?;
            validate_run_owner(&transaction, run, project, fence)?;
            let context_json: String = transaction.query_row(
                "SELECT context_json FROM runs WHERE id=?1",
                [run.to_string()],
                |row| row.get(0),
            )?;
            let context: RunContext = serde_json::from_str(&context_json)?;
            let record_scope = context.scope;
            validate_unblocked_pending_obligation(&transaction, context.task, fence.seat)?;
            transaction.execute(
                "INSERT INTO staged_writes(command_id,project_id,root_identity,run_id,path,expected_hash,new_hash,state) VALUES(?1,?2,?3,?4,?5,?6,?7,'pending')",
                params![
                    command_id.to_string(),
                    project.to_string(),
                    root_identity,
                    run.to_string(),
                    path.as_str(),
                    expected_hash.as_ref().map(ContentHash::as_str),
                    new_hash.as_str(),
                ],
            )?;
            append_event(
                &transaction,
                &record_scope,
                AggregateId::Run(run),
                1,
                command_id,
                Actor::Seat(fence.seat),
                DomainEvent::FileWriteIntent {
                    path: path.clone(),
                    expected_hash,
                    new_hash: new_hash.clone(),
                },
            )?;
            let receipt = FileWriteReceipt {
                command_id,
                path,
                new_hash,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })?;
        ensure_stage_file(&root, command_id, bytes, &receipt.new_hash, &receipt.path)?;
        Ok(receipt)
    }

    /// Installs one prepared write after checking its pinned root, stage and prior target hash.
    ///
    /// The expected-hash check and rename are separate filesystem operations. A concurrent writer
    /// can still race that interval, so installed bytes are hashed again and any discrepancy is
    /// surfaced as a conflict rather than claimed as a successful installation.
    ///
    /// # Errors
    ///
    /// Returns an error for an unknown write command, stale owner fence, invalid project root,
    /// filesystem failure, corrupt staging metadata, or database failure.
    pub fn install_staged_write(
        &self,
        project_root: impl AsRef<Path>,
        command_id: CommandId,
        fence: OwnerFence,
    ) -> Result<StagedWriteRecord, StoreError> {
        self.install_staged_write_internal(project_root.as_ref(), command_id, fence, false)
    }

    #[allow(clippy::too_many_lines)]
    fn install_staged_write_internal(
        &self,
        project_root: &Path,
        command_id: CommandId,
        fence: OwnerFence,
        use_recorded_owner: bool,
    ) -> Result<StagedWriteRecord, StoreError> {
        let intent = self.staged_write_intent(command_id)?;
        if let Some(record) = intent.settled {
            return Ok(record);
        }
        let root = canonical_project_root(project_root)?;
        let outcome = self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let state: Option<String> = transaction
                .query_row(
                    "SELECT state FROM staged_writes WHERE command_id=?1",
                    [command_id.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            match state.as_deref() {
                Some("settled") => {
                    let record = load_staged_write_record(&transaction, command_id)?;
                    transaction.commit()?;
                    return Ok(StagedWriteInstallOutcome::Existing(record));
                }
                Some("pending") => {}
                Some(_) => return Err(StoreError::MalformedRecord),
                None => return Err(StoreError::StagedWriteNotFound),
            }
            Self::validate_staged_write_install_owner(
                &transaction,
                &intent,
                fence,
                use_recorded_owner,
            )?;
            let result = Self::dispatch_pending_staged_write(
                &transaction,
                &root,
                command_id,
                &intent,
                fence,
            )?;
            transaction.commit()?;
            Ok(result)
        })?;
        match outcome {
            StagedWriteInstallOutcome::Existing(record) => Ok(record),
            StagedWriteInstallOutcome::Settle {
                status,
                observed_hash,
                conflict_reason,
            } => self.settle_staged_write(
                &intent,
                fence,
                status,
                observed_hash,
                conflict_reason,
                use_recorded_owner,
            ),
        }
    }

    fn validate_staged_write_install_owner(
        transaction: &Transaction<'_>,
        intent: &StagedWriteIntent,
        fence: OwnerFence,
        use_recorded_owner: bool,
    ) -> Result<(), StoreError> {
        if use_recorded_owner {
            if fence != intent.owner_fence {
                return Err(StoreError::WrongOwner);
            }
            ensure_no_project_human_control(transaction, intent.project, Timestamp::now())
        } else {
            validate_fence(transaction, fence)?;
            validate_run_owner(transaction, intent.run, intent.project, fence)
        }
    }

    fn dispatch_pending_staged_write(
        transaction: &Transaction<'_>,
        root: &Path,
        command_id: CommandId,
        intent: &StagedWriteIntent,
        fence: OwnerFence,
    ) -> Result<StagedWriteInstallOutcome, StoreError> {
        if root.to_string_lossy() != intent.root_identity {
            return Ok(StagedWriteInstallOutcome::Settle {
                status: FileWriteStatus::Conflict,
                observed_hash: None,
                conflict_reason: Some(FileWriteConflictReason::ProjectRootChanged),
            });
        }
        let target = checked_target_path(root, &intent.path, false)?;
        let target_hash = hash_file_if_present(&target)?;
        if target_hash.as_ref() == Some(&intent.new_hash) {
            return Ok(StagedWriteInstallOutcome::Settle {
                status: FileWriteStatus::Installed,
                observed_hash: target_hash,
                conflict_reason: None,
            });
        }

        let context = load_run_context(transaction, intent.run)?;
        validate_unblocked_pending_obligation(transaction, context.task, fence.seat)?;

        let stage_directory = stage_directory(root, true)?;
        let stage = stage_path(root, command_id);
        let target = checked_target_path(root, &intent.path, true)?;
        let stage_bytes = match fs::read(&stage) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(StagedWriteInstallOutcome::Settle {
                    status: FileWriteStatus::MissingStage,
                    observed_hash: target_hash,
                    conflict_reason: None,
                });
            }
            Err(error) => return Err(error.into()),
        };
        if ContentHash::sha256(&stage_bytes) != intent.new_hash {
            return Ok(StagedWriteInstallOutcome::Settle {
                status: FileWriteStatus::CorruptStage,
                observed_hash: target_hash,
                conflict_reason: None,
            });
        }
        if target_hash != intent.expected_hash {
            return Ok(StagedWriteInstallOutcome::Settle {
                status: FileWriteStatus::Conflict,
                observed_hash: target_hash,
                conflict_reason: Some(FileWriteConflictReason::TargetChanged),
            });
        }
        if let Some(expected) = &intent.expected_hash
            && !preserve_original(root, command_id, &target, expected)?
        {
            return Ok(StagedWriteInstallOutcome::Settle {
                status: FileWriteStatus::Conflict,
                observed_hash: hash_file_if_present(&target)?,
                conflict_reason: Some(FileWriteConflictReason::TargetChanged),
            });
        }
        fs::rename(&stage, &target)?;
        File::open(stage_directory)?.sync_all()?;
        if let Some(parent) = target.parent() {
            File::open(parent)?.sync_all()?;
        }
        let observed_hash = hash_file_if_present(&target)?;
        if observed_hash.as_ref() != Some(&intent.new_hash) {
            return Ok(StagedWriteInstallOutcome::Settle {
                status: FileWriteStatus::Conflict,
                observed_hash,
                conflict_reason: Some(FileWriteConflictReason::PostInstallHashMismatch),
            });
        }
        Ok(StagedWriteInstallOutcome::Settle {
            status: FileWriteStatus::Installed,
            observed_hash,
            conflict_reason: None,
        })
    }

    /// Reconciles all writes for the project and returns their command/path-correlated outcomes.
    ///
    /// # Errors
    ///
    /// Returns a typed store error for invalid roots, stale fences, malformed staged records, or
    /// filesystem/database failures.
    pub fn reconcile_staged_writes(
        &self,
        project_root: impl AsRef<Path>,
        project: ProjectId,
        fence: OwnerFence,
    ) -> Result<Vec<StagedWriteRecord>, StoreError> {
        let commands = self.with_connection(|connection| {
            let mut statement = connection.prepare(
                "SELECT command_id FROM staged_writes WHERE project_id=?1 ORDER BY rowid",
            )?;
            let rows = statement.query_map([project.to_string()], |row| row.get::<_, String>(0))?;
            rows.map(|row| parse_id::<CommandId>(&row?))
                .collect::<Result<Vec<_>, StoreError>>()
        })?;
        commands
            .into_iter()
            .map(|command| self.install_staged_write(project_root.as_ref(), command, fence))
            .collect()
    }

    /// Reconciles only existing pending intents for a project using each run's immutable owner.
    ///
    /// This startup-recovery path does not authorize new writes and is safe after ownership
    /// takeover because the durable intent was committed before the filesystem install.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::LimitExceeded`] for invalid or excessive pending writes,
    /// [`StoreError::HumanControlActive`] while a project human-control lease is live, or a typed
    /// root, filesystem, staged-record, or database error.
    pub fn reconcile_staged_writes_for_project(
        &self,
        project_root: impl AsRef<Path>,
        project: ProjectId,
        max_records: usize,
    ) -> Result<Vec<StagedWriteRecord>, StoreError> {
        if max_records == 0 || max_records > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        let root = canonical_project_root(project_root.as_ref())?;
        let commands = self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            ensure_no_project_human_control(&transaction, project, Timestamp::now())?;
            let mut statement = transaction.prepare(
                "SELECT command_id FROM staged_writes WHERE project_id=?1 AND state='pending' ORDER BY rowid LIMIT ?2",
            )?;
            let rows = statement.query_map(
                params![project.to_string(), i64::try_from(max_records + 1).map_err(|_| StoreError::LimitExceeded)?],
                |row| row.get::<_, String>(0),
            )?;
            let mut commands = Vec::new();
            for row in rows {
                if commands.len() == max_records {
                    return Err(StoreError::LimitExceeded);
                }
                commands.push(parse_id::<CommandId>(&row?)?);
            }
            drop(statement);
            transaction.commit()?;
            Ok(commands)
        })?;
        let mut reconciled = Vec::with_capacity(commands.len());
        for command in commands {
            let intent = self.staged_write_intent(command)?;
            if intent.project != project {
                return Err(StoreError::ProjectNotFound);
            }
            match self.install_staged_write_internal(&root, command, intent.owner_fence, true) {
                Ok(record) => reconciled.push(record),
                Err(StoreError::WorkBlocked | StoreError::WrongOwner) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(reconciled)
    }

    fn staged_write_intent(&self, command_id: CommandId) -> Result<StagedWriteIntent, StoreError> {
        self.with_connection(|connection| {
            let row: Option<StagedWriteIntentRow> = connection
                .query_row(
                    "SELECT project_id,root_identity,run_id,path,expected_hash,new_hash,state,status,observed_hash,conflict_reason FROM staged_writes WHERE command_id=?1",
                    [command_id.to_string()],
                    |row| {
                        Ok((
                            row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?,
                            row.get(5)?, row.get(6)?, row.get(7)?, row.get(8)?, row.get(9)?,
                        ))
                    },
                )
                .optional()?;
            let Some((project, root_identity, run, path, expected, new, state, status, observed, reason)) = row else {
                return Err(StoreError::StagedWriteNotFound);
            };
            let context_json: String = connection.query_row(
                "SELECT context_json FROM runs WHERE id=?1",
                [&run],
                |row| row.get(0),
            )?;
            let context: RunContext = serde_json::from_str(&context_json)?;
            let path = ProjectRelativePath::new(path).map_err(|_| StoreError::MalformedRecord)?;
            let new_hash = ContentHash::new(new).map_err(|_| StoreError::MalformedRecord)?;
            let settled = if state == "settled" {
                Some(staged_write_record(
                    command_id,
                    path.clone(),
                    parse_file_write_status(status.as_deref().ok_or(StoreError::MalformedRecord)?)?,
                    new_hash.clone(),
                    observed
                        .map(ContentHash::new)
                        .transpose()
                        .map_err(|_| StoreError::MalformedRecord)?,
                    reason
                        .as_deref()
                        .map(parse_file_write_conflict_reason)
                        .transpose()?,
                ))
            } else if state == "pending" {
                None
            } else {
                return Err(StoreError::MalformedRecord);
            };
            Ok(StagedWriteIntent {
                command_id,
                project: parse_id(&project)?,
                root_identity,
                run: parse_id(&run)?,
                path,
                expected_hash: expected
                    .map(ContentHash::new)
                    .transpose()
                    .map_err(|_| StoreError::MalformedRecord)?,
                new_hash,
                scope: context.scope,
                owner_fence: context.owner,
                settled,
            })
        })
    }

    fn settle_staged_write(
        &self,
        intent: &StagedWriteIntent,
        fence: OwnerFence,
        status: FileWriteStatus,
        observed_hash: Option<ContentHash>,
        conflict_reason: Option<FileWriteConflictReason>,
        use_recorded_owner: bool,
    ) -> Result<StagedWriteRecord, StoreError> {
        if (status == FileWriteStatus::Conflict) != conflict_reason.is_some()
            || (status == FileWriteStatus::Installed
                && observed_hash.as_ref() != Some(&intent.new_hash))
            || (status != FileWriteStatus::Installed
                && status != FileWriteStatus::Conflict
                && conflict_reason.is_some())
        {
            return Err(StoreError::MalformedRecord);
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let state: Option<String> = transaction
                .query_row(
                    "SELECT state FROM staged_writes WHERE command_id=?1",
                    [intent.command_id.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(state) = state else {
                return Err(StoreError::StagedWriteNotFound);
            };
            if state == "settled" {
                let record = load_staged_write_record(&transaction, intent.command_id)?;
                transaction.commit()?;
                return Ok(record);
            }
            if use_recorded_owner {
                if fence != intent.owner_fence {
                    return Err(StoreError::WrongOwner);
                }
                ensure_no_project_human_control(
                    &transaction,
                    intent.project,
                    Timestamp::now(),
                )?;
            } else {
                validate_fence(&transaction, fence)?;
            }
            let record = staged_write_record(
                intent.command_id,
                intent.path.clone(),
                status,
                intent.new_hash.clone(),
                observed_hash.clone(),
                conflict_reason,
            );
            transaction.execute(
                "UPDATE staged_writes SET state='settled',status=?2,observed_hash=?3,conflict_reason=?4 WHERE command_id=?1 AND state='pending'",
                params![
                    intent.command_id.to_string(),
                    file_write_status_text(status),
                    observed_hash.as_ref().map(ContentHash::as_str),
                    conflict_reason.map(file_write_conflict_reason_text),
                ],
            )?;
            append_event(
                &transaction,
                &intent.scope,
                AggregateId::Run(intent.run),
                2,
                intent.command_id,
                Actor::Seat(fence.seat),
                DomainEvent::FileWriteSettled {
                    command: intent.command_id,
                    project: intent.project,
                    run: intent.run,
                    path: intent.path.clone(),
                    new_hash: intent.new_hash.clone(),
                    status,
                    observed_hash,
                    conflict_reason,
                },
            )?;
            transaction.commit()?;
            Ok(record)
        })
    }

    fn with_connection<T>(
        &self,
        operation: impl FnOnce(&mut MutexGuard<'_, Connection>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let mut connection = self
            .inner
            .connection
            .lock()
            .map_err(|_| StoreError::Poisoned)?;
        operation(&mut connection)
    }
}

fn coordinator_lock_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".lock");
    PathBuf::from(name)
}

fn acquire_coordinator_lock(lock: &File, lock_wait: Duration) -> Result<(), StoreError> {
    let started = Instant::now();
    let mut attempted = false;
    loop {
        if attempted && started.elapsed() >= lock_wait {
            return Err(StoreError::CoordinatorAlreadyRunning);
        }
        attempted = true;

        match FileExt::try_lock(lock) {
            Ok(()) => return Ok(()),
            Err(TryLockError::WouldBlock) => {
                let remaining = lock_wait.saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    return Err(StoreError::CoordinatorAlreadyRunning);
                }
                std::thread::sleep(COORDINATOR_LOCK_RETRY_INTERVAL.min(remaining));
            }
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
}

fn load_unsettled_effects(
    transaction: &Transaction<'_>,
    run: RunId,
    limit: usize,
) -> Result<Vec<EffectRecord>, StoreError> {
    let query_limit =
        i64::try_from(limit.saturating_add(1)).map_err(|_| StoreError::LimitExceeded)?;
    let mut statement = transaction.prepare(
        "SELECT attempt_id,effect_id,call_id,tool_name,arguments_hash,state,outcome_json,dispatch_seat,dispatch_generation FROM effects WHERE run_id=?1 AND state IN ('intent','dispatched','unknown') ORDER BY rowid LIMIT ?2",
    )?;
    let rows = statement.query_map(params![run.to_string(), query_limit], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, Option<String>>(6)?,
            row.get::<_, Option<String>>(7)?,
            row.get::<_, Option<i64>>(8)?,
        ))
    })?;
    let mut effects = Vec::new();
    for row in rows {
        if effects.len() == limit {
            return Err(StoreError::LimitExceeded);
        }
        let (attempt, effect, call, tool, hash, persisted_state, outcome, seat, generation) = row?;
        let persisted_state = parse_effect_state(&persisted_state)?;
        let state = if persisted_state == EffectState::Dispatched {
            EffectState::Unknown
        } else {
            persisted_state
        };
        let dispatch_fence = seat
            .zip(generation)
            .map(|(seat, generation)| -> Result<OwnerFence, StoreError> {
                Ok(OwnerFence::new(
                    parse_id(&seat)?,
                    Generation::new(
                        u64::try_from(generation).map_err(|_| StoreError::MalformedRecord)?,
                    )
                    .map_err(|_| StoreError::MalformedRecord)?,
                ))
            })
            .transpose()?;
        effects.push(EffectRecord {
            run,
            attempt: parse_id(&attempt)?,
            effect: parse_id(&effect)?,
            call: parse_id(&call)?,
            tool_name: tool,
            arguments_hash: ContentHash::new(hash).map_err(|_| StoreError::MalformedRecord)?,
            state,
            outcome: outcome
                .map(|json| serde_json::from_str(&json))
                .transpose()?,
            dispatch_fence,
        });
    }
    Ok(effects)
}

#[allow(clippy::too_many_lines)]
fn migrate(connection: &mut Connection) -> Result<(), StoreError> {
    let mut version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > CURRENT_SCHEMA_VERSION {
        return Err(StoreError::Sqlite(rusqlite::Error::InvalidQuery));
    }
    if version == 0 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE projects(id TEXT PRIMARY KEY, name TEXT NOT NULL);
             CREATE TABLE tasks(id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), title TEXT NOT NULL);
             CREATE TABLE queue_items(id TEXT PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(id), owner TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('pending','completed','cancelled','handed_off')), predecessor TEXT REFERENCES queue_items(id) DEFERRABLE INITIALLY DEFERRED, successor TEXT REFERENCES queue_items(id) DEFERRABLE INITIALLY DEFERRED, version INTEGER NOT NULL DEFAULT 1);
             CREATE UNIQUE INDEX one_pending_queue_item_per_task ON queue_items(task_id) WHERE state='pending';
             CREATE TABLE events(cursor INTEGER PRIMARY KEY AUTOINCREMENT, event_id TEXT NOT NULL UNIQUE, project_id TEXT NOT NULL REFERENCES projects(id), payload TEXT NOT NULL);
             CREATE TABLE receipts(command_id TEXT PRIMARY KEY, payload_hash TEXT NOT NULL, receipt_json TEXT NOT NULL);
             CREATE TABLE wake_intents(id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), task_id TEXT NOT NULL REFERENCES tasks(id), target_seat TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('pending','delivered')), attempts INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE owner_leases(seat_id TEXT PRIMARY KEY, generation INTEGER NOT NULL CHECK(generation > 0), holder TEXT NOT NULL, expires_at TEXT NOT NULL);
             PRAGMA user_version=1;"
        )?;
        transaction.commit()?;
        version = 1;
    }
    if version == 1 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE runs(
                 id TEXT PRIMARY KEY,
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 task_id TEXT NOT NULL REFERENCES tasks(id),
                 context_json TEXT NOT NULL,
                 state TEXT NOT NULL CHECK(state IN ('running','completed','failed','cancelled','uncertain')),
                 owner_seat TEXT NOT NULL,
                 owner_generation INTEGER NOT NULL CHECK(owner_generation > 0),
                 UNIQUE(project_id,id)
             );
             CREATE INDEX runs_by_project_state ON runs(project_id,state);
             CREATE TABLE attempts(
                 run_id TEXT NOT NULL REFERENCES runs(id),
                 attempt_id TEXT NOT NULL,
                 state TEXT NOT NULL CHECK(state IN ('running','completed','failed','cancelled','interrupted')),
                 route_json TEXT NOT NULL,
                 owner_seat TEXT NOT NULL,
                 owner_generation INTEGER NOT NULL CHECK(owner_generation > 0),
                 PRIMARY KEY(run_id,attempt_id)
             );
             CREATE TABLE effects(
                 effect_id TEXT PRIMARY KEY,
                 run_id TEXT NOT NULL REFERENCES runs(id),
                 attempt_id TEXT NOT NULL,
                 call_id TEXT NOT NULL,
                 tool_name TEXT NOT NULL,
                 arguments_hash TEXT NOT NULL,
                 state TEXT NOT NULL CHECK(state IN ('intent','dispatched','settled','unknown')),
                 outcome_json TEXT,
                 dispatch_seat TEXT,
                 dispatch_generation INTEGER,
                 FOREIGN KEY(run_id,attempt_id) REFERENCES attempts(run_id,attempt_id)
             );
             CREATE INDEX effects_by_run_state ON effects(run_id,state);
             CREATE TABLE staged_writes(
                 command_id TEXT PRIMARY KEY,
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 root_identity TEXT NOT NULL,
                 run_id TEXT NOT NULL REFERENCES runs(id),
                 path TEXT NOT NULL,
                 expected_hash TEXT,
                 new_hash TEXT NOT NULL,
                 state TEXT NOT NULL CHECK(state IN ('pending','settled')),
                 status TEXT CHECK(status IN ('installed','conflict','missing_stage','corrupt_stage')),
                 observed_hash TEXT,
                 conflict_reason TEXT CHECK(conflict_reason IN ('target_changed','post_install_hash_mismatch','project_root_changed')),
                 FOREIGN KEY(project_id,run_id) REFERENCES runs(project_id,id)
             );
             CREATE INDEX staged_writes_by_project_state ON staged_writes(project_id,state);
             CREATE TABLE wake_claims(
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 wake_id TEXT NOT NULL REFERENCES wake_intents(id),
                 command_id TEXT NOT NULL,
                 seat_id TEXT NOT NULL,
                 holder TEXT NOT NULL,
                 generation INTEGER NOT NULL CHECK(generation > 0),
                 expires_at TEXT NOT NULL,
                 PRIMARY KEY(project_id,wake_id)
             );
             PRAGMA user_version=2;"
        )?;
        transaction.commit()?;
        version = 2;
    }
    if version == 2 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE usage_records(
                 run_id TEXT NOT NULL,
                 attempt_id TEXT NOT NULL,
                 report_key TEXT NOT NULL,
                 payload_json TEXT NOT NULL,
                 PRIMARY KEY(run_id,attempt_id,report_key),
                 FOREIGN KEY(run_id,attempt_id) REFERENCES attempts(run_id,attempt_id)
             );
             PRAGMA user_version=3;",
        )?;
        transaction.commit()?;
        version = 3;
    }
    if version == 3 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "ALTER TABLE usage_records ADD COLUMN revision INTEGER NOT NULL DEFAULT 1 CHECK(revision > 0);
             CREATE TABLE transcripts(
                 run_id TEXT NOT NULL REFERENCES runs(id),
                 sequence INTEGER NOT NULL CHECK(sequence >= 0),
                 artifact_json TEXT NOT NULL,
                 PRIMARY KEY(run_id,sequence)
             );
             PRAGMA user_version=4;",
        )?;
        transaction.commit()?;
        version = 4;
    }
    if version == 4 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE generate_admissions(
                 command_id TEXT PRIMARY KEY REFERENCES receipts(command_id),
                 run_id TEXT NOT NULL REFERENCES runs(id),
                 attempt_id TEXT NOT NULL
             );
             PRAGMA user_version=5;",
        )?;
        transaction.commit()?;
        version = 5;
    }
    if version == 5 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "ALTER TABLE wake_intents ADD COLUMN next_attempt_at TEXT;
             ALTER TABLE wake_intents ADD COLUMN last_failure TEXT
                 CHECK(last_failure IS NULL OR last_failure IN ('transient','target_unavailable','stale_owner','cancelled'));
             CREATE TABLE seat_lifecycle(
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 seat_id TEXT NOT NULL,
                 state TEXT NOT NULL CHECK(state IN ('awake','idle_pending','dormant')),
                 last_activity_utc TEXT NOT NULL,
                 source_revision TEXT NOT NULL,
                 revision INTEGER NOT NULL CHECK(revision > 0),
                 PRIMARY KEY(project_id,seat_id)
             );
             CREATE TABLE human_control_leases(
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 seat_id TEXT NOT NULL,
                 generation INTEGER NOT NULL CHECK(generation > 0),
                 control_revision INTEGER NOT NULL CHECK(control_revision >= 0),
                 expires_at TEXT NOT NULL,
                 PRIMARY KEY(project_id,seat_id)
             );
             PRAGMA user_version=6;",
        )?;
        transaction.commit()?;
        version = 6;
    }
    if version == 6 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "ALTER TABLE wake_intents ADD COLUMN revision INTEGER NOT NULL DEFAULT 0 CHECK(revision >= 0);
             CREATE TABLE human_control_state(
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 seat_id TEXT NOT NULL,
                 generation INTEGER CHECK(generation IS NULL OR generation > 0),
                 control_revision INTEGER NOT NULL CHECK(control_revision >= 0),
                 expires_at TEXT,
                 PRIMARY KEY(project_id,seat_id)
             );
             INSERT INTO human_control_state(project_id,seat_id,generation,control_revision,expires_at)
                 SELECT project_id,seat_id,generation,control_revision,expires_at FROM human_control_leases;
             PRAGMA user_version=7;",
        )?;
        transaction.commit()?;
        version = 7;
    }
    if version == 7 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "ALTER TABLE wake_intents ADD COLUMN stop_reason TEXT
                 CHECK(stop_reason IS NULL OR stop_reason IN ('attempts_exhausted'));
             PRAGMA user_version=8;",
        )?;
        transaction.commit()?;
        version = 8;
    }
    if version == 8 {
        connection.pragma_update(None, "foreign_keys", "OFF")?;
        let migration_result = (|| -> Result<(), StoreError> {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
            transaction.execute_batch(
                "CREATE TABLE runs_with_interrupted(
                     id TEXT PRIMARY KEY,
                     project_id TEXT NOT NULL REFERENCES projects(id),
                     task_id TEXT NOT NULL REFERENCES tasks(id),
                     context_json TEXT NOT NULL,
                     state TEXT NOT NULL CHECK(state IN ('running','interrupted','completed','failed','cancelled','uncertain')),
                     owner_seat TEXT NOT NULL,
                     owner_generation INTEGER NOT NULL CHECK(owner_generation > 0),
                     UNIQUE(project_id,id)
                 );
                 INSERT INTO runs_with_interrupted(id,project_id,task_id,context_json,state,owner_seat,owner_generation)
                     SELECT id,project_id,task_id,context_json,state,owner_seat,owner_generation FROM runs;
                 DROP TABLE runs;
                 ALTER TABLE runs_with_interrupted RENAME TO runs;
                 CREATE INDEX runs_by_project_state ON runs(project_id,state);
                 PRAGMA user_version=9;",
            )?;
            transaction.commit()?;
            Ok(())
        })();
        connection.pragma_update(None, "foreign_keys", "ON")?;
        migration_result?;
        let has_foreign_key_violations: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
            [],
            |row| row.get(0),
        )?;
        if has_foreign_key_violations {
            return Err(StoreError::Sqlite(rusqlite::Error::InvalidQuery));
        }
        version = 9;
    }
    if version == 9 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "ALTER TABLE projects ADD COLUMN created_at TEXT;
             CREATE TABLE seats(
                 id TEXT PRIMARY KEY,
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 name TEXT NOT NULL,
                 role TEXT NOT NULL,
                 created_at TEXT NOT NULL
             );
             CREATE INDEX seats_by_project_created ON seats(project_id,created_at,id);
             PRAGMA user_version=10;",
        )?;
        transaction.commit()?;
        version = 10;
    }
    if version == 10 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE seat_delivery_controls(
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 seat_id TEXT NOT NULL REFERENCES seats(id),
                 desired_policy TEXT CHECK(desired_policy IS NULL OR desired_policy IN ('automatic','paused')),
                 control_revision INTEGER NOT NULL DEFAULT 0 CHECK(control_revision >= 0),
                 PRIMARY KEY(project_id,seat_id)
             );
             CREATE TABLE held_deliveries(
                 sequence INTEGER PRIMARY KEY AUTOINCREMENT,
                 id TEXT NOT NULL UNIQUE,
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 seat_id TEXT NOT NULL REFERENCES seats(id),
                 original_generation INTEGER CHECK(original_generation IS NULL OR original_generation > 0),
                 source_command_id TEXT NOT NULL,
                 created_at TEXT NOT NULL,
                 control_revision INTEGER NOT NULL CHECK(control_revision >= 0),
                 revision INTEGER NOT NULL CHECK(revision > 0),
                 disposition TEXT NOT NULL CHECK(disposition IN ('held','retired','submitted')),
                 retired_reason TEXT CHECK(retired_reason IS NULL OR retired_reason IN ('user_discarded','superseded')),
                 retired_actor TEXT,
                 disposition_command_id TEXT,
                 disposition_at TEXT,
                 record_json TEXT NOT NULL,
                 CHECK((disposition='held' AND disposition_command_id IS NULL AND disposition_at IS NULL)
                    OR (disposition!='held' AND disposition_command_id IS NOT NULL AND disposition_at IS NOT NULL))
             );
             CREATE INDEX held_deliveries_by_project_seat_sequence
                 ON held_deliveries(project_id,seat_id,sequence);
             PRAGMA user_version=11;",
        )?;
        transaction.commit()?;
        version = 11;
    }
    if version == 11 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE seat_control_sessions(
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 seat_id TEXT NOT NULL REFERENCES seats(id),
                 request_id TEXT NOT NULL,
                 expected_generation INTEGER CHECK(expected_generation IS NULL OR expected_generation > 0),
                 control_revision INTEGER NOT NULL CHECK(control_revision >= 0),
                 holder TEXT NOT NULL,
                 runtime_epoch TEXT NOT NULL,
                 actor_json TEXT NOT NULL,
                 outcome TEXT NOT NULL CHECK(outcome IN ('pending','blocked','acquired','released')),
                 reason TEXT CHECK(reason IS NULL OR reason IN ('delivery_in_flight','execution_in_flight','uncancellable_operation','stale_generation','store_unavailable','unsupported_operation')),
                 lease_hash TEXT,
                 PRIMARY KEY(project_id,seat_id),
                 CHECK((outcome='acquired' AND lease_hash IS NOT NULL) OR (outcome!='acquired' AND lease_hash IS NULL))
             );
             PRAGMA user_version=12;",
        )?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 12 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE missions(
                 id TEXT PRIMARY KEY,
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 name TEXT NOT NULL,
                 UNIQUE(project_id,id)
             );
             CREATE TABLE slices(
                 id TEXT PRIMARY KEY,
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 mission_id TEXT NOT NULL,
                 name TEXT NOT NULL,
                 UNIQUE(project_id,mission_id,id),
                 FOREIGN KEY(project_id,mission_id) REFERENCES missions(project_id,id)
             );
             CREATE TABLE work_intents(
                 task_id TEXT PRIMARY KEY REFERENCES tasks(id),
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 mission_id TEXT,
                 slice_id TEXT,
                 outcome TEXT NOT NULL,
                 done_condition TEXT NOT NULL,
                 source_revision_json TEXT,
                 revision INTEGER NOT NULL CHECK(revision > 0),
                 FOREIGN KEY(project_id,mission_id) REFERENCES missions(project_id,id),
                 FOREIGN KEY(project_id,mission_id,slice_id) REFERENCES slices(project_id,mission_id,id)
             );
             CREATE TABLE work_evidence(
                 task_id TEXT NOT NULL REFERENCES work_intents(task_id),
                 item_id TEXT NOT NULL REFERENCES queue_items(id),
                 artifact_json TEXT NOT NULL,
                 actor_json TEXT NOT NULL,
                 attached_at TEXT NOT NULL,
                 PRIMARY KEY(task_id,item_id,artifact_json)
             );
             CREATE TABLE work_acceptances(
                 task_id TEXT PRIMARY KEY REFERENCES work_intents(task_id),
                 revision INTEGER NOT NULL CHECK(revision > 0),
                 actor_json TEXT NOT NULL,
                 accepted_at TEXT NOT NULL,
                 evidence_json TEXT NOT NULL
             );
             ALTER TABLE queue_items ADD COLUMN blocked_reason TEXT;
             PRAGMA user_version=13;",
        )?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 13 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE decision_snapshots(
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 decision_id TEXT NOT NULL,
                 cursor INTEGER NOT NULL REFERENCES events(cursor),
                 urgency TEXT NOT NULL CHECK(urgency IN ('urgent','normal')),
                 created_at TEXT NOT NULL,
                 current_holder_json TEXT NOT NULL,
                 state TEXT NOT NULL CHECK(state IN ('open','answered','cancelled')),
                 snapshot_json TEXT NOT NULL,
                 PRIMARY KEY(decision_id,cursor)
             );
             CREATE INDEX decision_snapshots_by_project_cursor
                 ON decision_snapshots(project_id,cursor,decision_id);
             CREATE INDEX decision_snapshots_by_inbox
                 ON decision_snapshots(project_id,state,urgency,created_at,decision_id,cursor);
             PRAGMA user_version=14;",
        )?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 14 {
        let prior_event_sequence: Option<i64> = connection
            .query_row(
                "SELECT seq FROM sqlite_sequence WHERE name='events'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        connection.pragma_update(None, "foreign_keys", "OFF")?;
        let migration_result = (|| -> Result<(), StoreError> {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
            transaction.execute_batch(
                r#"CREATE TABLE events_with_global_scope(
                     cursor INTEGER PRIMARY KEY AUTOINCREMENT,
                     event_id TEXT NOT NULL UNIQUE,
                     project_id TEXT REFERENCES projects(id),
                     payload TEXT NOT NULL,
                     CHECK(
                         COALESCE(
                             (project_id IS NULL
                                 AND json_type(payload,'$.scope')='object'
                                 AND json(json_extract(payload,'$.scope'))='{"kind":"owner_global"}')
                             OR
                             (project_id IS NOT NULL
                                 AND json_type(payload,'$.scope')='object'
                                 AND json_type(payload,'$.scope.kind') IS NULL
                                 AND json_type(payload,'$.scope.project')='text'
                                 AND json_extract(payload,'$.scope.project')=project_id),
                             0
                         )
                     )
                 );
                 INSERT INTO events_with_global_scope(cursor,event_id,project_id,payload)
                     SELECT cursor,event_id,project_id,payload FROM events ORDER BY cursor;
                 DROP TABLE events;
                 ALTER TABLE events_with_global_scope RENAME TO events;"#,
            )?;
            let maximum_cursor: i64 =
                transaction.query_row("SELECT COALESCE(MAX(cursor),0) FROM events", [], |row| {
                    row.get(0)
                })?;
            let event_sequence = prior_event_sequence.unwrap_or_default().max(maximum_cursor);
            transaction.execute("DELETE FROM sqlite_sequence WHERE name='events'", [])?;
            if prior_event_sequence.is_some() || maximum_cursor > 0 {
                transaction.execute(
                    "INSERT INTO sqlite_sequence(name,seq) VALUES('events',?1)",
                    [event_sequence],
                )?;
            }
            transaction.execute_batch("PRAGMA user_version=15;")?;
            transaction.commit()?;
            Ok(())
        })();
        connection.pragma_update(None, "foreign_keys", "ON")?;
        migration_result?;
        let has_foreign_key_violations: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
            [],
            |row| row.get(0),
        )?;
        if has_foreign_key_violations {
            return Err(StoreError::Sqlite(rusqlite::Error::InvalidQuery));
        }
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 15 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE INDEX events_by_project_cursor ON events(project_id,cursor); PRAGMA user_version=16;",
        )?;
        transaction.commit()?;
    }
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == 16 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "ALTER TABLE work_evidence ADD COLUMN event_cursor INTEGER REFERENCES events(cursor);
             UPDATE work_evidence
                SET event_cursor=(
                    SELECT MIN(e.cursor) FROM events e
                     WHERE e.project_id=(SELECT t.project_id FROM tasks t WHERE t.id=work_evidence.task_id)
                       AND json_extract(e.payload,'$.event.kind')='work_evidence_attached'
                       AND json_extract(e.payload,'$.event.data.task')=work_evidence.task_id
                       AND json_extract(e.payload,'$.event.data.item')=work_evidence.item_id
                       AND json(json_extract(e.payload,'$.event.data.artifact'))=json(work_evidence.artifact_json)
                );
             PRAGMA user_version=17;",
        )?;
        transaction.commit()?;
    }
    user_model::migrate(connection)?;
    migrate_project_list(connection)?;
    migrate_work_execution_inputs(connection)?;
    routine::migrate(connection)?;
    Ok(())
}

fn migrate_project_list(connection: &mut Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version >= 19 {
        return Ok(());
    }
    if version != 18 {
        return Err(StoreError::MalformedRecord);
    }

    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(
        "ALTER TABLE projects ADD COLUMN root TEXT;
         ALTER TABLE projects ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0 CHECK(sort_order >= 0);
         ALTER TABLE projects ADD COLUMN archived_at TEXT;
         UPDATE projects
            SET sort_order=(
                SELECT COUNT(*)
                  FROM projects AS earlier
                 WHERE (earlier.created_at IS NOT NULL
                        AND (projects.created_at IS NULL OR earlier.created_at < projects.created_at))
                    OR (earlier.created_at IS projects.created_at AND earlier.id < projects.id)
            );
         CREATE INDEX projects_by_archive_order ON projects(archived_at, sort_order, id);
         PRAGMA user_version=19;",
    )?;
    transaction.commit()?;
    Ok(())
}

fn migrate_work_execution_inputs(connection: &mut Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version >= 20 {
        return Ok(());
    }
    if version != 19 {
        return Err(StoreError::MalformedRecord);
    }
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(
        "CREATE TABLE work_execution_inputs(
             task_id TEXT PRIMARY KEY REFERENCES tasks(id),
             project_id TEXT NOT NULL REFERENCES projects(id),
             revision INTEGER NOT NULL CHECK(revision > 0),
             artifact_json TEXT NOT NULL
         );
         PRAGMA user_version=20;",
    )?;
    transaction.commit()?;
    Ok(())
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

fn validate_seat_membership(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<(), StoreError> {
    let exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1 AND project_id=?2)",
        params![seat.to_string(), project.to_string()],
        |row| row.get(0),
    )?;
    if exists {
        Ok(())
    } else {
        Err(StoreError::SeatNotFound)
    }
}

fn validate_scope_parents(transaction: &Transaction<'_>, scope: &Scope) -> Result<(), StoreError> {
    validate_project_exists(transaction, scope.project())?;
    if let Some(mission) = scope.mission() {
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM missions WHERE id=?1 AND project_id=?2)",
            params![mission.to_string(), scope.project().to_string()],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(StoreError::MissionNotFound);
        }
    }
    if let Some(slice) = scope.slice() {
        let Some(mission) = scope.mission() else {
            return Err(StoreError::SliceNotFound);
        };
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM slices WHERE id=?1 AND project_id=?2 AND mission_id=?3)",
            params![
                slice.to_string(),
                scope.project().to_string(),
                mission.to_string()
            ],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(StoreError::SliceNotFound);
        }
    }
    Ok(())
}

fn work_scope(transaction: &Transaction<'_>, task: TaskId) -> Result<Scope, StoreError> {
    let row: Option<(String, Option<String>, Option<String>)> = transaction
        .query_row(
            "SELECT project_id,mission_id,slice_id FROM work_intents WHERE task_id=?1",
            [task.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((project, mission, slice)) = row else {
        return Err(StoreError::WorkNotFound);
    };
    Scope::new(
        parse_id(&project)?,
        mission.map(|value| parse_id(&value)).transpose()?,
        slice.map(|value| parse_id(&value)).transpose()?,
    )
    .map_err(|_| StoreError::MalformedRecord)
}

fn task_event_scope(
    transaction: &Transaction<'_>,
    task: TaskId,
    project: ProjectId,
) -> Result<Scope, StoreError> {
    match work_scope(transaction, task) {
        Ok(scope) if scope.project() == project => Ok(scope),
        Ok(_) => Err(StoreError::ProjectNotFound),
        Err(StoreError::WorkNotFound) => {
            Scope::new(project, None, None).map_err(|_| StoreError::MalformedRecord)
        }
        Err(error) => Err(error),
    }
}

fn validate_handoff_target_membership(
    transaction: &Transaction<'_>,
    project: ProjectId,
    task: TaskId,
    seat: SeatId,
) -> Result<(), StoreError> {
    let is_w2a_work: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_intents WHERE task_id=?1)",
        [task.to_string()],
        |row| row.get(0),
    )?;
    let seat_is_registered: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1)",
        [seat.to_string()],
        |row| row.get(0),
    )?;
    if is_w2a_work || seat_is_registered {
        validate_seat_membership(transaction, project, seat)?;
    }
    Ok(())
}

fn validate_work_revision(
    transaction: &Transaction<'_>,
    task: TaskId,
    expected_revision: u64,
) -> Result<(), StoreError> {
    let revision: Option<i64> = transaction
        .query_row(
            "SELECT revision FROM work_intents WHERE task_id=?1",
            [task.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(revision) = revision else {
        return Err(StoreError::WorkNotFound);
    };
    let accepted: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_acceptances WHERE task_id=?1)",
        [task.to_string()],
        |row| row.get(0),
    )?;
    if accepted {
        return Err(StoreError::WorkAlreadyAccepted);
    }
    if u64::try_from(revision).map_err(|_| StoreError::MalformedRecord)? != expected_revision {
        return Err(StoreError::RevisionConflict);
    }
    Ok(())
}

fn validate_evidence_obligation(
    transaction: &Transaction<'_>,
    task: TaskId,
    item: QueueItemId,
    fence: OwnerFence,
) -> Result<(), StoreError> {
    let row: Option<(String, String, String, Option<String>)> = transaction
        .query_row(
            "SELECT task_id,owner,state,blocked_reason FROM queue_items WHERE id=?1",
            [item.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((task_text, owner_text, state, blocked_reason)) = row else {
        return Err(StoreError::WorkObligationNotFound);
    };
    if parse_id::<TaskId>(&task_text)? != task {
        return Err(StoreError::WorkObligationNotFound);
    }
    if parse_id::<SeatId>(&owner_text)? != fence.seat {
        return Err(StoreError::WrongOwner);
    }
    if state != "pending" {
        return Err(StoreError::QueueItemNotActive);
    }
    if blocked_reason.is_some() {
        return Err(StoreError::WorkBlocked);
    }
    Ok(())
}

fn validate_unblocked_pending_obligation(
    transaction: &Transaction<'_>,
    task: TaskId,
    owner: SeatId,
) -> Result<(), StoreError> {
    let has_pending: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM queue_items WHERE task_id=?1 AND owner=?2 AND state='pending')",
        params![task.to_string(), owner.to_string()],
        |row| row.get(0),
    )?;
    if !has_pending {
        return Err(StoreError::WrongOwner);
    }
    let is_blocked: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM queue_items WHERE task_id=?1 AND state='pending' AND blocked_reason IS NOT NULL)",
        [task.to_string()],
        |row| row.get(0),
    )?;
    if is_blocked {
        return Err(StoreError::WorkBlocked);
    }
    Ok(())
}

fn increment_work_revision(
    transaction: &Transaction<'_>,
    task: TaskId,
    expected_revision: u64,
) -> Result<u64, StoreError> {
    let revision = expected_revision
        .checked_add(1)
        .ok_or(StoreError::MalformedRecord)?;
    let changed = transaction.execute(
        "UPDATE work_intents SET revision=?2 WHERE task_id=?1 AND revision=?3 AND NOT EXISTS(SELECT 1 FROM work_acceptances WHERE task_id=?1)",
        params![
            task.to_string(),
            i64::try_from(revision).map_err(|_| StoreError::MalformedRecord)?,
            i64::try_from(expected_revision).map_err(|_| StoreError::MalformedRecord)?
        ],
    )?;
    if changed == 1 {
        Ok(revision)
    } else {
        Err(StoreError::RevisionConflict)
    }
}

fn insert_work_evidence(
    transaction: &Transaction<'_>,
    scope: &Scope,
    command_id: CommandId,
    task: TaskId,
    item: QueueItemId,
    artifact: &ArtifactRef,
    actor: Actor,
) -> Result<EventCursor, StoreError> {
    let attached_at = Timestamp::now();
    transaction.execute(
        "INSERT INTO work_evidence(task_id,item_id,artifact_json,actor_json,attached_at,event_cursor) VALUES(?1,?2,?3,?4,?5,NULL)",
        params![
            task.to_string(),
            item.to_string(),
            serde_json::to_string(artifact)?,
            serde_json::to_string(&actor)?,
            timestamp_text(attached_at)
        ],
    )?;
    let aggregate_version = next_aggregate_version(transaction, "task", &task.to_string())?;
    let cursor = append_event(
        transaction,
        scope,
        AggregateId::Task(task),
        aggregate_version,
        command_id,
        actor,
        DomainEvent::WorkEvidenceAttached {
            task,
            item,
            artifact: artifact.clone(),
        },
    )?;
    let updated = transaction.execute(
        "UPDATE work_evidence SET event_cursor=?4 WHERE task_id=?1 AND item_id=?2 AND artifact_json=?3 AND event_cursor IS NULL",
        params![task.to_string(), item.to_string(), serde_json::to_string(artifact)?, i64::try_from(cursor.get()).map_err(|_| StoreError::LimitExceeded)?],
    )?;
    if updated != 1 {
        return Err(StoreError::MalformedRecord);
    }
    Ok(cursor)
}

fn load_work_artifacts(
    transaction: &Transaction<'_>,
    task: TaskId,
) -> Result<Vec<ArtifactRef>, StoreError> {
    let mut statement = transaction
        .prepare("SELECT artifact_json FROM work_evidence WHERE task_id=?1 ORDER BY rowid")?;
    let rows = statement.query_map([task.to_string()], |row| row.get::<_, String>(0))?;
    rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
}

fn parse_queue_item_state(value: &str) -> Result<QueueItemState, StoreError> {
    match value {
        "pending" => Ok(QueueItemState::Pending),
        "completed" => Ok(QueueItemState::Completed),
        "cancelled" => Ok(QueueItemState::Cancelled),
        "handed_off" => Ok(QueueItemState::HandedOff),
        _ => Err(StoreError::MalformedRecord),
    }
}

fn to_sql_conversion_error(error: StoreError) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error))
}

fn payload_hash<T: Serialize>(kind: &'static str, data: &T) -> Result<ContentHash, StoreError> {
    let encoded = serde_json::to_vec(&CommandPayload { kind, data })?;
    Ok(ContentHash::sha256(&encoded))
}

fn attach_work_evidence_payload_hash(
    task: TaskId,
    item: QueueItemId,
    expected_work_revision: u64,
    fence: OwnerFence,
    artifact: &ArtifactRef,
) -> Result<ContentHash, StoreError> {
    payload_hash(
        "attach_work_evidence",
        &(task, item, expected_work_revision, fence, artifact),
    )
}

fn complete_work_with_evidence_payload_hash(
    task: TaskId,
    item: QueueItemId,
    expected_work_revision: u64,
    fence: OwnerFence,
    evidence: &[ArtifactRef],
) -> Result<ContentHash, StoreError> {
    payload_hash(
        "complete_work_with_evidence",
        &(task, item, expected_work_revision, fence, evidence),
    )
}

fn replay_receipt<T: DeserializeOwned>(
    connection: &Connection,
    command_id: CommandId,
    payload_hash: &ContentHash,
) -> Result<Option<T>, StoreError> {
    let stored: Option<(String, String)> = connection
        .query_row(
            "SELECT payload_hash,receipt_json FROM receipts WHERE command_id=?1",
            [command_id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match stored {
        Some((hash, receipt)) if hash == payload_hash.as_str() => {
            Ok(Some(serde_json::from_str(&receipt)?))
        }
        Some(_) => Err(StoreError::CommandPayloadConflict),
        None => Ok(None),
    }
}

fn save_receipt<T: Serialize>(
    transaction: &Transaction<'_>,
    payload_hash: &ContentHash,
    receipt: &T,
) -> Result<(), StoreError> {
    let command_id = receipt_command_id(receipt)?;
    transaction.execute(
        "INSERT INTO receipts(command_id,payload_hash,receipt_json) VALUES(?1,?2,?3)",
        params![
            command_id.to_string(),
            payload_hash.as_str(),
            serde_json::to_string(receipt)?
        ],
    )?;
    Ok(())
}

fn receipt_command_id<T: Serialize>(receipt: &T) -> Result<CommandId, StoreError> {
    let value = serde_json::to_value(receipt)?;
    let command = value
        .get("command_id")
        .and_then(serde_json::Value::as_str)
        .ok_or(StoreError::MalformedRecord)?;
    parse_id(command)
}

fn validate_run_owner(
    transaction: &Transaction<'_>,
    run: RunId,
    project: ProjectId,
    fence: OwnerFence,
) -> Result<(), StoreError> {
    let row: Option<(String, String, String)> = transaction
        .query_row(
            "SELECT project_id,state,task_id FROM runs WHERE id=?1",
            [run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((project_text, state, task_text)) = row else {
        return Err(StoreError::RunNotFound);
    };
    if parse_id::<ProjectId>(&project_text)? != project {
        return Err(StoreError::ProjectNotFound);
    }
    if state != "running" {
        return Err(StoreError::InvalidTransition);
    }
    let current_owner: Option<String> = transaction
        .query_row(
            "SELECT owner FROM queue_items WHERE task_id=?1 AND state='pending'",
            [task_text],
            |row| row.get(0),
        )
        .optional()?;
    if current_owner.as_deref() != Some(&fence.seat.to_string()) {
        return Err(StoreError::WrongOwner);
    }
    Ok(())
}

fn validate_run_owner_fence(
    transaction: &Transaction<'_>,
    run: RunId,
    fence: OwnerFence,
) -> Result<ProjectId, StoreError> {
    validate_fence(transaction, fence)?;
    let row: Option<(String, String, String)> = transaction
        .query_row(
            "SELECT project_id,state,task_id FROM runs WHERE id=?1",
            [run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((project, state, task)) = row else {
        return Err(StoreError::RunNotFound);
    };
    if state != "running" {
        return Err(StoreError::InvalidTransition);
    }
    let owner: Option<String> = transaction
        .query_row(
            "SELECT owner FROM queue_items WHERE task_id=?1 AND state='pending'",
            [task],
            |row| row.get(0),
        )
        .optional()?;
    if owner.as_deref() != Some(&fence.seat.to_string()) {
        return Err(StoreError::WrongOwner);
    }
    parse_id(&project)
}

fn validate_run_owner_fence_for_attempt_start(
    transaction: &Transaction<'_>,
    run: RunId,
    fence: OwnerFence,
) -> Result<(ProjectId, bool), StoreError> {
    validate_fence(transaction, fence)?;
    let row: Option<(String, String, String)> = transaction
        .query_row(
            "SELECT project_id,state,task_id FROM runs WHERE id=?1",
            [run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((project, state, task)) = row else {
        return Err(StoreError::RunNotFound);
    };
    let interrupted = match state.as_str() {
        "running" => false,
        "interrupted" => true,
        _ => return Err(StoreError::InvalidTransition),
    };
    let owner: Option<String> = transaction
        .query_row(
            "SELECT owner FROM queue_items WHERE task_id=?1 AND state='pending'",
            [task],
            |row| row.get(0),
        )
        .optional()?;
    if owner.as_deref() != Some(&fence.seat.to_string()) {
        return Err(StoreError::WrongOwner);
    }
    Ok((parse_id(&project)?, interrupted))
}

fn validate_transcript_fence(
    transaction: &Transaction<'_>,
    run: RunId,
    fence: OwnerFence,
    context: &RunContext,
) -> Result<(), StoreError> {
    let owns_run = context.owner == fence;
    let owns_attempt: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND owner_seat=?2 AND owner_generation=?3)",
        params![
            run.to_string(),
            fence.seat.to_string(),
            i64::try_from(fence.generation.get()).map_err(|_| StoreError::MalformedRecord)?,
        ],
        |row| row.get(0),
    )?;
    if owns_run || owns_attempt {
        Ok(())
    } else {
        Err(StoreError::WrongOwner)
    }
}

fn usage_status_rank(status: UsageStatus) -> u8 {
    match status {
        UsageStatus::Unknown => 0,
        UsageStatus::Estimated => 1,
        UsageStatus::ProviderReported => 2,
    }
}

fn load_run_context(transaction: &Transaction<'_>, run: RunId) -> Result<RunContext, StoreError> {
    let json: Option<String> = transaction
        .query_row(
            "SELECT context_json FROM runs WHERE id=?1",
            [run.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    serde_json::from_str(&json.ok_or(StoreError::RunNotFound)?).map_err(Into::into)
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
    .map_err(|_| StoreError::MalformedRecord)
}

fn run_state_text(state: RunState) -> &'static str {
    match state {
        RunState::Running => "running",
        RunState::Interrupted => "interrupted",
        RunState::Completed => "completed",
        RunState::Failed => "failed",
        RunState::Cancelled => "cancelled",
        RunState::Uncertain => "uncertain",
    }
}

fn parse_run_state(value: &str) -> Result<RunState, StoreError> {
    match value {
        "running" => Ok(RunState::Running),
        "interrupted" => Ok(RunState::Interrupted),
        "completed" => Ok(RunState::Completed),
        "failed" => Ok(RunState::Failed),
        "cancelled" => Ok(RunState::Cancelled),
        "uncertain" => Ok(RunState::Uncertain),
        _ => Err(StoreError::MalformedRecord),
    }
}

fn attempt_state_text(state: AttemptState) -> &'static str {
    match state {
        AttemptState::Running => "running",
        AttemptState::Completed => "completed",
        AttemptState::Failed => "failed",
        AttemptState::Cancelled => "cancelled",
        AttemptState::Interrupted => "interrupted",
    }
}

fn parse_attempt_state(value: &str) -> Result<AttemptState, StoreError> {
    match value {
        "running" => Ok(AttemptState::Running),
        "completed" => Ok(AttemptState::Completed),
        "failed" => Ok(AttemptState::Failed),
        "cancelled" => Ok(AttemptState::Cancelled),
        "interrupted" => Ok(AttemptState::Interrupted),
        _ => Err(StoreError::MalformedRecord),
    }
}

fn parse_effect_state(value: &str) -> Result<EffectState, StoreError> {
    match value {
        "intent" => Ok(EffectState::Intent),
        "dispatched" => Ok(EffectState::Dispatched),
        "settled" => Ok(EffectState::Settled),
        "unknown" => Ok(EffectState::Unknown),
        _ => Err(StoreError::MalformedRecord),
    }
}

fn canonical_project_root(path: &Path) -> Result<PathBuf, StoreError> {
    let root = fs::canonicalize(path).map_err(|_| StoreError::InvalidStagedWritePath)?;
    if !root.is_dir() {
        return Err(StoreError::InvalidStagedWritePath);
    }
    Ok(root)
}

fn stage_directory(root: &Path, create: bool) -> Result<PathBuf, StoreError> {
    let hull = root.join(".hull");
    let staging = hull.join("staging");
    for directory in [&hull, &staging] {
        match fs::symlink_metadata(directory) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Err(StoreError::InvalidStagedWritePath);
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && create => {
                match fs::create_dir(directory) {
                    Ok(()) => {}
                    Err(create_error)
                        if create_error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(create_error) => return Err(create_error.into()),
                }
                let metadata = fs::symlink_metadata(directory)?;
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err(StoreError::InvalidStagedWritePath);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(StoreError::Io(error));
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(staging)
}

fn stage_path(root: &Path, command_id: CommandId) -> PathBuf {
    root.join(".hull")
        .join("staging")
        .join(format!("{command_id}.stage"))
}

fn backup_path(root: &Path, command_id: CommandId) -> PathBuf {
    root.join(".hull")
        .join("staging")
        .join(format!("{command_id}.backup"))
}

fn checked_target_path(
    root: &Path,
    relative: &ProjectRelativePath,
    create_parent: bool,
) -> Result<PathBuf, StoreError> {
    let mut current = root.to_path_buf();
    let components: Vec<_> = Path::new(relative.as_str()).components().collect();
    if components.is_empty() {
        return Err(StoreError::InvalidStagedWritePath);
    }
    for (index, component) in components.iter().enumerate() {
        let std::path::Component::Normal(name) = component else {
            return Err(StoreError::InvalidStagedWritePath);
        };
        current.push(name);
        let is_target = index + 1 == components.len();
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(StoreError::InvalidStagedWritePath);
            }
            Ok(metadata) if !is_target && !metadata.is_dir() => {
                return Err(StoreError::InvalidStagedWritePath);
            }
            Ok(_) => {}
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound && !is_target && create_parent =>
            {
                match fs::create_dir(&current) {
                    Ok(()) => {}
                    Err(create_error)
                        if create_error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(create_error) => return Err(create_error.into()),
                }
                let metadata = fs::symlink_metadata(&current)?;
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err(StoreError::InvalidStagedWritePath);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(current)
}

fn hash_file_if_present(path: &Path) -> Result<Option<ContentHash>, StoreError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            Err(StoreError::InvalidStagedWritePath)
        }
        Ok(_) => {
            let mut file = File::open(path)?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            Ok(Some(ContentHash::sha256(&bytes)))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn ensure_stage_file(
    root: &Path,
    command_id: CommandId,
    bytes: &[u8],
    new_hash: &ContentHash,
    relative: &ProjectRelativePath,
) -> Result<(), StoreError> {
    let directory = stage_directory(root, true)?;
    let stage = stage_path(root, command_id);
    match hash_file_if_present(&stage)? {
        Some(hash) if &hash == new_hash => return Ok(()),
        Some(_) => return Err(StoreError::StageFileConflict),
        None => {}
    }
    let target = checked_target_path(root, relative, false)?;
    if hash_file_if_present(&target)?.as_ref() == Some(new_hash) {
        return Ok(());
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    let mut file = options.open(&stage)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    File::open(directory)?.sync_all()?;
    Ok(())
}

fn preserve_original(
    root: &Path,
    command_id: CommandId,
    target: &Path,
    expected_hash: &ContentHash,
) -> Result<bool, StoreError> {
    let Some(target_hash) = hash_file_if_present(target)? else {
        return Ok(false);
    };
    if &target_hash != expected_hash {
        return Ok(false);
    }
    let backup = backup_path(root, command_id);
    if let Some(backup_hash) = hash_file_if_present(&backup)? {
        return Ok(&backup_hash == expected_hash);
    }
    let directory = stage_directory(root, false)?;
    let mut source = File::open(target)?;
    let mut bytes = Vec::new();
    source.read_to_end(&mut bytes)?;
    if ContentHash::sha256(&bytes) != *expected_hash {
        return Ok(false);
    }
    let mut destination = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(backup)?;
    destination.write_all(&bytes)?;
    destination.sync_all()?;
    File::open(directory)?.sync_all()?;
    Ok(true)
}

fn staged_write_record(
    command_id: CommandId,
    path: ProjectRelativePath,
    status: FileWriteStatus,
    new_hash: ContentHash,
    observed_hash: Option<ContentHash>,
    conflict_reason: Option<FileWriteConflictReason>,
) -> StagedWriteRecord {
    StagedWriteRecord {
        command_id,
        path,
        status,
        new_hash,
        observed_hash,
        conflict_reason,
    }
}

fn load_staged_write_record(
    transaction: &Transaction<'_>,
    command_id: CommandId,
) -> Result<StagedWriteRecord, StoreError> {
    let (path, new_hash, status, observed_hash, reason): (
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = transaction.query_row(
        "SELECT path,new_hash,status,observed_hash,conflict_reason FROM staged_writes WHERE command_id=?1",
        [command_id.to_string()],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
    )?;
    Ok(staged_write_record(
        command_id,
        ProjectRelativePath::new(path).map_err(|_| StoreError::MalformedRecord)?,
        parse_file_write_status(status.as_deref().ok_or(StoreError::MalformedRecord)?)?,
        ContentHash::new(new_hash).map_err(|_| StoreError::MalformedRecord)?,
        observed_hash
            .map(ContentHash::new)
            .transpose()
            .map_err(|_| StoreError::MalformedRecord)?,
        reason
            .as_deref()
            .map(parse_file_write_conflict_reason)
            .transpose()?,
    ))
}

fn file_write_status_text(status: FileWriteStatus) -> &'static str {
    match status {
        FileWriteStatus::Installed => "installed",
        FileWriteStatus::Conflict => "conflict",
        FileWriteStatus::MissingStage => "missing_stage",
        FileWriteStatus::CorruptStage => "corrupt_stage",
    }
}

fn parse_file_write_status(value: &str) -> Result<FileWriteStatus, StoreError> {
    match value {
        "installed" => Ok(FileWriteStatus::Installed),
        "conflict" => Ok(FileWriteStatus::Conflict),
        "missing_stage" => Ok(FileWriteStatus::MissingStage),
        "corrupt_stage" => Ok(FileWriteStatus::CorruptStage),
        _ => Err(StoreError::MalformedRecord),
    }
}

fn file_write_conflict_reason_text(reason: FileWriteConflictReason) -> &'static str {
    match reason {
        FileWriteConflictReason::TargetChanged => "target_changed",
        FileWriteConflictReason::PostInstallHashMismatch => "post_install_hash_mismatch",
        FileWriteConflictReason::ProjectRootChanged => "project_root_changed",
    }
}

fn parse_file_write_conflict_reason(value: &str) -> Result<FileWriteConflictReason, StoreError> {
    match value {
        "target_changed" => Ok(FileWriteConflictReason::TargetChanged),
        "post_install_hash_mismatch" => Ok(FileWriteConflictReason::PostInstallHashMismatch),
        "project_root_changed" => Ok(FileWriteConflictReason::ProjectRootChanged),
        _ => Err(StoreError::MalformedRecord),
    }
}

fn append_event(
    transaction: &Transaction<'_>,
    scope: &Scope,
    aggregate: AggregateId,
    aggregate_version: u64,
    command_id: CommandId,
    actor: Actor,
    event: DomainEvent,
) -> Result<EventCursor, StoreError> {
    append_event_with_scope(
        transaction,
        JournalScope::Project(scope.clone()),
        aggregate,
        aggregate_version,
        command_id,
        actor,
        event,
    )
}

fn append_event_with_scope(
    transaction: &Transaction<'_>,
    scope: JournalScope,
    aggregate: AggregateId,
    aggregate_version: u64,
    command_id: CommandId,
    actor: Actor,
    event: DomainEvent,
) -> Result<EventCursor, StoreError> {
    let event_id = EventId::new();
    let event = EventEnvelope {
        id: event_id,
        cursor: EventCursor::ZERO,
        schema_version: 1,
        scope,
        aggregate,
        aggregate_version,
        correlation: command_id,
        causation: None,
        actor,
        occurred_at: Timestamp::now(),
        event,
    };
    match &event.scope {
        JournalScope::Project(scope) => append_project_event(transaction, &event, scope.project()),
        JournalScope::OwnerGlobal => append_owner_global_event(transaction, &event),
    }
}

fn append_project_event(
    transaction: &Transaction<'_>,
    event: &EventEnvelope,
    project: ProjectId,
) -> Result<EventCursor, StoreError> {
    if event.scope.project() != Some(project) {
        return Err(StoreError::MalformedRecord);
    }
    append_event_envelope(transaction, event, Some(project))
}

fn append_owner_global_event(
    transaction: &Transaction<'_>,
    event: &EventEnvelope,
) -> Result<EventCursor, StoreError> {
    if event.scope != JournalScope::OwnerGlobal {
        return Err(StoreError::MalformedRecord);
    }
    append_event_envelope(transaction, event, None)
}

fn append_event_envelope(
    transaction: &Transaction<'_>,
    event: &EventEnvelope,
    project: Option<ProjectId>,
) -> Result<EventCursor, StoreError> {
    let event_id = event.id;
    transaction.execute(
        "INSERT INTO events(event_id,project_id,payload) VALUES(?1,?2,?3)",
        params![
            event_id.to_string(),
            project.map(|project| project.to_string()),
            serde_json::to_string(event)?
        ],
    )?;
    let cursor = EventCursor::new(
        u64::try_from(transaction.last_insert_rowid()).map_err(|_| StoreError::MalformedRecord)?,
    );
    let mut event = event.clone();
    event.cursor = cursor;
    transaction.execute(
        "UPDATE events SET payload=?2 WHERE cursor=?1",
        params![
            i64::try_from(cursor.get()).map_err(|_| StoreError::MalformedRecord)?,
            serde_json::to_string(&event)?
        ],
    )?;
    Ok(cursor)
}

fn current_cursor(transaction: &Transaction<'_>) -> Result<EventCursor, StoreError> {
    let cursor: i64 =
        transaction.query_row("SELECT COALESCE(MAX(cursor),0) FROM events", [], |row| {
            row.get(0)
        })?;
    Ok(EventCursor::new(
        u64::try_from(cursor).map_err(|_| StoreError::MalformedRecord)?,
    ))
}

fn validate_fence(transaction: &Transaction<'_>, fence: OwnerFence) -> Result<(), StoreError> {
    validate_fence_at(transaction, fence, chrono::Utc::now())
}

fn validate_fence_at(
    transaction: &Transaction<'_>,
    fence: OwnerFence,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(), StoreError> {
    let current: Option<(i64, String)> = transaction
        .query_row(
            "SELECT generation,expires_at FROM owner_leases WHERE seat_id=?1",
            [fence.seat.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match current {
        Some((generation, expiry))
            if generation == i64::try_from(fence.generation.get()).unwrap_or(i64::MAX)
                && is_unexpired(&expiry, now) =>
        {
            Ok(())
        }
        _ => Err(StoreError::StaleFence),
    }
}

fn has_lifecycle_blockers(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    fence: OwnerFence,
    now: Timestamp,
) -> Result<bool, StoreError> {
    // The caller's own live lease is required to authorize this transition. A claimed wake for
    // the seat, however, is active work and blocks dormancy until it is delivered or expires.
    let now_text = now.as_utc().to_rfc3339();
    let seat_text = seat.to_string();
    let project_text = project.to_string();
    let active_run: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE project_id=?1 AND owner_seat=?2 AND state='running')",
        params![project_text, seat_text],
        |row| row.get(0),
    )?;
    let active_attempt: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM attempts a JOIN runs r ON r.id=a.run_id
         WHERE r.project_id=?1 AND r.owner_seat=?2 AND a.state='running')",
        params![project_text, seat_text],
        |row| row.get(0),
    )?;
    let unsettled_effect: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM effects e JOIN runs r ON r.id=e.run_id
         WHERE r.project_id=?1 AND r.owner_seat=?2 AND e.state IN ('intent','dispatched','unknown'))",
        params![project_text, seat_text],
        |row| row.get(0),
    )?;
    let pending_obligation: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM queue_items q JOIN tasks t ON t.id=q.task_id
         WHERE t.project_id=?1 AND q.owner=?2 AND q.state='pending')",
        params![project_text, seat_text],
        |row| row.get(0),
    )?;
    let pending_wake: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM wake_intents
         WHERE project_id=?1 AND target_seat=?2 AND state='pending' AND stop_reason IS NULL
           AND (next_attempt_at IS NULL OR next_attempt_at<=?3))",
        params![project_text, seat_text, now_text],
        |row| row.get(0),
    )?;
    let active_wake_claim: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM wake_claims
         WHERE seat_id=?1 AND generation=?2 AND expires_at>?3)",
        params![
            seat_text,
            i64::try_from(fence.generation.get()).map_err(|_| StoreError::MalformedRecord)?,
            now_text,
        ],
        |row| row.get(0),
    )?;
    let human_control: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM human_control_state
         WHERE project_id=?1 AND seat_id=?2 AND expires_at>?3)",
        params![project_text, seat_text, now_text],
        |row| row.get(0),
    )?;
    let pending_staged_write: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM staged_writes s JOIN runs r ON r.id=s.run_id
         WHERE s.project_id=?1 AND r.owner_seat=?2 AND s.state='pending')",
        params![project_text, seat_text],
        |row| row.get(0),
    )?;
    Ok(active_run
        || active_attempt
        || unsettled_effect
        || pending_obligation
        || pending_wake
        || active_wake_claim
        || human_control
        || pending_staged_write)
}

fn ensure_no_project_human_control(
    transaction: &Transaction<'_>,
    project: ProjectId,
    now: Timestamp,
) -> Result<(), StoreError> {
    let active: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM human_control_state WHERE project_id=?1 AND expires_at>?2)",
        params![project.to_string(), now.as_utc().to_rfc3339()],
        |row| row.get(0),
    )?;
    if active {
        Err(StoreError::HumanControlActive)
    } else {
        Ok(())
    }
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

fn wake_stop_reason_text(reason: WakeStopReason) -> &'static str {
    match reason {
        WakeStopReason::AttemptsExhausted => "attempts_exhausted",
    }
}

fn parse_wake_stop_reason(value: &str) -> Result<WakeStopReason, StoreError> {
    match value {
        "attempts_exhausted" => Ok(WakeStopReason::AttemptsExhausted),
        _ => Err(StoreError::MalformedRecord),
    }
}

fn parse_seat_lifecycle_state(value: &str) -> Result<SeatLifecycleState, StoreError> {
    match value {
        "awake" => Ok(SeatLifecycleState::Awake),
        "idle_pending" => Ok(SeatLifecycleState::IdlePending),
        "dormant" => Ok(SeatLifecycleState::Dormant),
        _ => Err(StoreError::MalformedRecord),
    }
}

fn wake_failure_text(failure: WakeFailure) -> &'static str {
    match failure {
        WakeFailure::Transient => "transient",
        WakeFailure::TargetUnavailable => "target_unavailable",
        WakeFailure::StaleOwner => "stale_owner",
        WakeFailure::Cancelled => "cancelled",
    }
}

fn parse_wake_failure(value: &str) -> Result<WakeFailure, StoreError> {
    match value {
        "transient" => Ok(WakeFailure::Transient),
        "target_unavailable" => Ok(WakeFailure::TargetUnavailable),
        "stale_owner" => Ok(WakeFailure::StaleOwner),
        "cancelled" => Ok(WakeFailure::Cancelled),
        _ => Err(StoreError::MalformedRecord),
    }
}

fn seat_lifecycle_state_text(state: SeatLifecycleState) -> &'static str {
    match state {
        SeatLifecycleState::Awake => "awake",
        SeatLifecycleState::IdlePending => "idle_pending",
        SeatLifecycleState::Dormant => "dormant",
    }
}

fn parse_timestamp(value: &str) -> Result<Timestamp, StoreError> {
    let parsed =
        chrono::DateTime::parse_from_rfc3339(value).map_err(|_| StoreError::MalformedRecord)?;
    Ok(Timestamp::from_utc(parsed.with_timezone(&chrono::Utc)))
}

fn load_pending_wakes(
    transaction: &Transaction<'_>,
    project: ProjectId,
    due_before: Option<Timestamp>,
    limit: usize,
) -> Result<Vec<WakeIntent>, StoreError> {
    let query_limit =
        i64::try_from(limit.saturating_add(1)).map_err(|_| StoreError::LimitExceeded)?;
    let deadline = due_before.map(|value| value.as_utc().to_rfc3339());
    let mut statement = transaction.prepare(
        "SELECT id,project_id,task_id,target_seat,state,attempts,revision,next_attempt_at,last_failure,stop_reason
         FROM wake_intents WHERE project_id=?1 AND state='pending' AND stop_reason IS NULL
         AND (?2 IS NULL OR next_attempt_at IS NULL OR next_attempt_at<=?2)
         ORDER BY rowid LIMIT ?3",
    )?;
    let rows = statement.query_map(params![project.to_string(), deadline, query_limit], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, i64>(5)?,
            row.get::<_, i64>(6)?,
            row.get::<_, Option<String>>(7)?,
            row.get::<_, Option<String>>(8)?,
            row.get::<_, Option<String>>(9)?,
        ))
    })?;
    let mut wakes = Vec::new();
    for row in rows {
        if wakes.len() == limit {
            return Err(StoreError::LimitExceeded);
        }
        let (
            id,
            project,
            task,
            target,
            state,
            attempts,
            revision,
            next_attempt_at,
            last_failure,
            stop_reason,
        ) = row?;
        wakes.push(WakeIntent {
            id: parse_id(&id)?,
            project: parse_id(&project)?,
            task: parse_id(&task)?,
            target: parse_id(&target)?,
            state: parse_wake_state(&state)?,
            attempts: u32::try_from(attempts).map_err(|_| StoreError::MalformedRecord)?,
            revision: u64::try_from(revision).map_err(|_| StoreError::MalformedRecord)?,
            next_attempt_at: next_attempt_at
                .map(|value| parse_timestamp(&value))
                .transpose()?,
            last_failure: last_failure
                .map(|value| parse_wake_failure(&value))
                .transpose()?,
            stop_reason: stop_reason
                .map(|value| parse_wake_stop_reason(&value))
                .transpose()?,
        });
    }
    Ok(wakes)
}

fn load_pending_staged_writes(
    transaction: &Transaction<'_>,
    project: ProjectId,
    limit: usize,
) -> Result<Vec<PendingStagedWrite>, StoreError> {
    let query_limit =
        i64::try_from(limit.saturating_add(1)).map_err(|_| StoreError::LimitExceeded)?;
    let mut statement = transaction.prepare(
        "SELECT s.command_id,s.project_id,s.root_identity,s.run_id,s.path,s.expected_hash,s.new_hash,r.context_json
         FROM staged_writes s JOIN runs r ON r.id=s.run_id
         WHERE s.project_id=?1 AND s.state='pending' ORDER BY s.rowid LIMIT ?2",
    )?;
    let rows = statement.query_map(params![project.to_string(), query_limit], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, String>(6)?,
            row.get::<_, String>(7)?,
        ))
    })?;
    let mut writes = Vec::new();
    for row in rows {
        if writes.len() == limit {
            return Err(StoreError::LimitExceeded);
        }
        let (command, project, root, run, path, expected, new_hash, context_json) = row?;
        let context: RunContext = serde_json::from_str(&context_json)?;
        writes.push(PendingStagedWrite {
            command_id: parse_id(&command)?,
            project: parse_id(&project)?,
            root_identity: root,
            run: parse_id(&run)?,
            path: ProjectRelativePath::new(path).map_err(|_| StoreError::MalformedRecord)?,
            expected_hash: expected
                .map(ContentHash::new)
                .transpose()
                .map_err(|_| StoreError::MalformedRecord)?,
            new_hash: ContentHash::new(new_hash).map_err(|_| StoreError::MalformedRecord)?,
            owner_fence: context.owner,
        });
    }
    Ok(writes)
}

fn parse_id<T: for<'de> Deserialize<'de>>(value: &str) -> Result<T, StoreError> {
    Ok(serde_json::from_value(serde_json::Value::String(
        value.to_owned(),
    ))?)
}

#[cfg(test)]
mod receipt_preflight_hash_tests {
    use super::*;

    #[test]
    fn preflight_helpers_preserve_existing_writer_hash_encoding() {
        let task = TaskId::new();
        let item = QueueItemId::new();
        let fence = OwnerFence::new(SeatId::new(), Generation::FIRST);
        let artifact = ArtifactRef {
            path: ProjectRelativePath::new("evidence/result.txt").unwrap(),
            content_hash: ContentHash::sha256(b"verified"),
            media_type: Some("text/plain".to_owned()),
        };

        let existing_attach_hash = payload_hash(
            "attach_work_evidence",
            &(task, item, 7_u64, fence, &artifact),
        )
        .unwrap();
        assert_eq!(
            attach_work_evidence_payload_hash(task, item, 7, fence, &artifact).unwrap(),
            existing_attach_hash
        );

        let evidence = vec![artifact];
        let existing_completion_hash = payload_hash(
            "complete_work_with_evidence",
            &(task, item, 7_u64, fence, &evidence),
        )
        .unwrap();
        assert_eq!(
            complete_work_with_evidence_payload_hash(task, item, 7, fence, &evidence).unwrap(),
            existing_completion_hash
        );
    }
}

#[cfg(test)]
mod journal_scope_store_tests {
    use super::*;
    use hull_core::{AwayIntervalId, AwayPolicyEvent, AwayPolicyRevision};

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
