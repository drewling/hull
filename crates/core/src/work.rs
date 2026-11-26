use crate::{
    Actor, ArtifactRef, AttemptId, ContentHash, ProjectId, RunId, Scope, SeatId, SourceRevision,
    TaskId, Timestamp, ViewError, WakeId, WorkExecutionInputPin,
};
use serde::{Deserialize, Serialize};

/// Maximum number of due wake intents returned by one bounded query.
pub const MAX_DUE_WAKE_PAGE_SIZE: usize = 500;

/// Number of completed results displayed per Project Home page.
pub const PROJECT_COMPLETED_WORK_PAGE_SIZE: usize = 5;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateWorkInput {
    pub task: TaskId,
    pub scope: Scope,
    pub title: String,
    pub outcome: String,
    pub done_condition: String,
    pub owner: SeatId,
    pub source_revision: Option<SourceRevision>,
}

/// A lead-authored task whose intent and initial wake are committed together.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateProjectLeadWorkInput {
    pub work: CreateWorkInput,
    pub execution_input: ArtifactRef,
    pub run: RunId,
    pub owner: SeatId,
    pub wake: WakeId,
}

/// Failure reported when a durable wake cannot be delivered.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeFailure {
    Transient,
    TargetUnavailable,
    StaleOwner,
    Cancelled,
}

/// Why a durable continuation cannot be dispatched.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeStopReason {
    AttemptsExhausted,
    SourceInterrupted,
}

/// A durable continuation awaiting delivery.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WakeIntent {
    pub id: WakeId,
    pub target: WakeTarget,
    pub decision: Option<crate::DecisionId>,
    pub state: WakeState,
    pub attempts: u32,
    pub revision: u64,
    pub next_attempt_at: Option<Timestamp>,
    pub last_failure: Option<WakeFailure>,
    pub stop_reason: Option<WakeStopReason>,
    pub continuation_context: Option<String>,
}

/// Delivery state of a durable continuation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeState {
    Pending,
    Delivered,
    Stopped,
}

/// One stable-key page of due wake intents.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DueWakePage {
    pub wakes: Vec<WakeIntent>,
    /// Resume after this wake to read the next page, or `None` when the scan is complete.
    pub next_cursor: Option<WakeId>,
}

/// Explicit scope and seat for a durable continuation wake.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WakeTarget {
    Host {
        source_run: RunId,
        seat: SeatId,
    },
    Project {
        project: ProjectId,
        task: TaskId,
        seat: SeatId,
    },
    ProjectChat {
        project: ProjectId,
        source_run: RunId,
        seat: SeatId,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Pending,
    Completed,
    Cancelled,
}

/// One bounded active-work entry; a recorded run is not a live execution claim.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectActiveWorkListItem {
    pub task: TaskId,
    pub title: String,
    pub title_truncated: bool,
    pub owner: Option<SeatId>,
    pub state: TaskState,
    pub recorded_running: bool,
}

/// A live keyset page of active work in one project.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectActiveWorkListPage {
    pub project: ProjectId,
    pub items: Vec<ProjectActiveWorkListItem>,
    pub next_after: Option<TaskId>,
}

/// Authoritative task metadata for project work lists.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectWorkItem {
    pub task: TaskId,
    pub title: String,
    pub owner: Option<SeatId>,
    pub state: TaskState,
}

/// A live keyset page and total count from one coherent read.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectWorkPage {
    pub items: Vec<ProjectWorkItem>,
    pub next_after: Option<TaskId>,
    pub total_count: u64,
    pub pending_count: u64,
}

pub const PROJECT_COMPLETED_WORK_PREVIEW_CHARACTER_LIMIT: usize = 256;
pub const WORK_OUTCOME_TEXT_PAGE_BYTES: usize = 8 * 1024;
pub const WORK_OUTCOME_EVIDENCE_PAGE_SIZE: usize = 8;
pub const WORK_EVIDENCE_ARTIFACT_CHUNK_SIZE_BYTES: u32 = 64 * 1024;

/// Bounded Project Home row. Full outcome content is read through WorkOutcomePage.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectCompletedWorkItem {
    pub task: TaskId,
    pub task_revision: u64,
    pub title: String,
    pub title_truncated: bool,
    pub accepted_at: Option<Timestamp>,
    pub outcome_revision: Option<u64>,
    pub result_preview: Option<String>,
    pub result_preview_has_more: bool,
}

/// A revision-bound checkpoint for explicitly fetching a complete task title.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectTaskTitleCursor {
    pub project: ProjectId,
    pub task: TaskId,
    pub task_revision: u64,
    /// UTF-8 byte offset into the task title.
    pub byte_offset: u64,
}

/// One bounded UTF-8-safe page of a task title.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectTaskTitlePage {
    pub project: ProjectId,
    pub task: TaskId,
    pub task_revision: u64,
    pub byte_offset: u64,
    pub title: String,
    pub total_title_bytes: u64,
    pub has_more: bool,
    pub next_cursor: Option<ProjectTaskTitleCursor>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkEvidenceRecord {
    pub task: TaskId,
    pub artifact: ArtifactRef,
    pub actor: Actor,
    pub attached_at: Timestamp,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkOutcomeRecord {
    pub revision: u64,
    pub result: String,
    pub actor: Actor,
    pub declared_at: Timestamp,
    pub source_task: TaskId,
    pub evidence: Vec<ArtifactRef>,
    pub current: bool,
}

/// Which canonical declaration is returned by a work outcome page.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkOutcomeKind {
    Completion,
    Cancellation,
}

/// A revision-bound checkpoint for bounded outcome text and evidence reads.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkOutcomeCursor {
    pub project: ProjectId,
    pub task: TaskId,
    pub kind: WorkOutcomeKind,
    pub outcome_revision: u64,
    /// UTF-8 byte offset into the canonical result or cancellation reason.
    pub text_offset: u64,
    /// Zero-based index into the declaration's evidence references.
    pub evidence_offset: u64,
}

/// One bounded page of the canonical completion or cancellation declaration.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkOutcomePage {
    pub project: ProjectId,
    pub task: TaskId,
    pub source_task: TaskId,
    pub kind: WorkOutcomeKind,
    pub outcome_revision: u64,
    pub text: String,
    pub text_offset: u64,
    pub total_text_bytes: u64,
    pub text_has_more: bool,
    pub evidence: Vec<ArtifactRef>,
    pub evidence_offset: u64,
    pub total_evidence: u64,
    pub evidence_has_more: bool,
    pub next_cursor: Option<WorkOutcomeCursor>,
}

/// Absolute canonical reference selection for a bounded Project Home artifact read.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkEvidenceArtifactSelection {
    pub project: ProjectId,
    pub task: TaskId,
    pub outcome_revision: u64,
    pub evidence_index: u64,
}

/// Continuation for one selected work-evidence artifact.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkEvidenceArtifactCursor {
    pub version: u8,
    pub selection: WorkEvidenceArtifactSelection,
    pub byte_offset: u64,
    pub artifact_content_hash: ContentHash,
    pub merkle_root: ContentHash,
}

/// One bounded page of a proof-verified work-evidence artifact.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkEvidenceArtifactPage {
    pub selection: WorkEvidenceArtifactSelection,
    pub byte_offset: u64,
    pub total_bytes: u64,
    pub bytes: Vec<u8>,
    pub next_cursor: Option<WorkEvidenceArtifactCursor>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkEvidenceArtifactUnavailableReason {
    MissingIntegrityCommitment,
    UnsupportedCommitmentVersion,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum WorkEvidenceArtifactRead {
    Page(WorkEvidenceArtifactPage),
    Unavailable(WorkEvidenceArtifactUnavailableReason),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkCancellationRecord {
    pub revision: u64,
    pub reason: String,
    pub actor: Actor,
    pub declared_at: Timestamp,
    pub source_task: TaskId,
    pub source_run: RunId,
    pub source_attempt: AttemptId,
    pub evidence: Vec<ArtifactRef>,
    /// Whether this persisted declaration still governs the work. Evidence attachment may advance
    /// the work revision without superseding cancellation.
    pub current: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkSnapshot {
    pub task: TaskId,
    pub scope: Scope,
    pub title: String,
    pub accepted_at: Option<Timestamp>,
    pub outcome: Option<String>,
    pub done_condition: Option<String>,
    pub execution_input: Option<WorkExecutionInputPin>,
    pub owner: SeatId,
    pub state: TaskState,
    pub blocked_reason: Option<String>,
    pub evidence: Vec<WorkEvidenceRecord>,
    pub completion: Option<WorkOutcomeRecord>,
    pub cancellation: Option<WorkCancellationRecord>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PendingWorkObligations {
    pub count: usize,
    pub owner_seat_ids: Vec<SeatId>,
}

/// Task metadata and pending-obligation facts from one coherent Store read.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectActiveWorkCandidate {
    pub task: TaskId,
    pub title: String,
    /// Absent when the task has no persisted `WorkSnapshot` intent. Do not infer project-only scope.
    pub scope: Option<Scope>,
    /// Persisted cancellation declaration read with the rest of this page.
    pub cancellation: Option<WorkCancellationRecord>,
    pub pending_obligations: Result<PendingWorkObligations, ViewError>,
}

/// Complete candidate set from one SQLite read transaction.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectActiveWorkPage {
    pub project: ProjectId,
    pub items: Vec<ProjectActiveWorkCandidate>,
    pub has_more: bool,
}
