use crate::{
    Actor, ArtifactRef, AttemptId, ProjectId, RunId, Scope, SeatId, SourceRevision, TaskId,
    Timestamp, ViewError, WakeId, WorkExecutionInputPin,
};
use serde::{Deserialize, Serialize};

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

/// Why a durable continuation cannot be dispatched.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeStopReason {
    AttemptsExhausted,
    SourceInterrupted,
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
    pub work_order: u64,
    pub work_order_revision: u64,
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
    pub work_order: u64,
    pub work_order_revision: u64,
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
    pub work_order: u64,
    pub work_order_revision: u64,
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
