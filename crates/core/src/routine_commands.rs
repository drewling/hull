use crate::{
    NextDue, Occurrence, OccurrenceId, ProjectId, RoutineDefinition, RoutineId, RoutineRevision,
    RunId, SeatId, TaskId, Timestamp,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateRoutineInput {
    /// Frozen scheduler evaluation time so exact retries derive the same projection.
    pub scheduled_at: Timestamp,
    pub definition: RoutineDefinition,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EditRoutineInput {
    pub routine: RoutineId,
    pub expected_revision: RoutineRevision,
    /// A skip or scheduled admission can advance the due time without an edit.
    pub expected_due: Option<NextDue>,
    /// Frozen scheduler evaluation time so exact retries derive the same projection.
    pub scheduled_at: Timestamp,
    pub definition: RoutineDefinition,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SetRoutinePausedInput {
    pub routine: RoutineId,
    pub paused_at: Timestamp,
    pub paused: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DeleteRoutineInput {
    pub routine: RoutineId,
    pub deleted_at: Timestamp,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DeleteOwnRoutineInput {
    pub project: ProjectId,
    pub seat: SeatId,
    pub run: RunId,
    pub routine: RoutineId,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineListItem {
    pub definition: RoutineDefinition,
    pub deleted_at: Option<Timestamp>,
    pub last_run: Option<RoutineLastRun>,
    /// A queued or running attempt prevents Run now (any attempt for intervals, manual otherwise).
    pub run_now_busy: bool,
    /// A scheduled occurrence for this exact routine revision.
    pub has_scheduled_occurrence: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutineLastRunState {
    Ok,
    Failed,
    Interrupted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineLastRun {
    pub project: ProjectId,
    pub routine: RoutineId,
    pub occurrence: OccurrenceId,
    /// The seat whose chat holds the run's conversation.
    pub seat: SeatId,
    pub task: TaskId,
    /// Whether this run's task has a declared completion result.
    pub has_declared_result: bool,
    pub state: RoutineLastRunState,
    pub at: Timestamp,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineListPage {
    pub routines: Vec<RoutineListItem>,
    pub next_offset: Option<usize>,
}

/// Stable cursor page of live routine definitions for scheduler evaluation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineSchedulerPage {
    pub routines: Vec<RoutineListItem>,
    pub next_after: Option<RoutineId>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AdmitScheduledOccurrenceInput {
    pub expected_due: NextDue,
    pub following_due: Option<NextDue>,
    /// The run to start, or `None` when the due times only advance the schedule.
    pub occurrence: Option<Occurrence>,
}
