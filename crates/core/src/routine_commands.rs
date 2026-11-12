use crate::{
    CommandId, NextDue, Occurrence, OccurrenceId, ProjectId, RoutineDefinition, RoutineId,
    RoutineRevision, RunId, SeatId, TaskId, Timestamp,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateRoutineInput {
    pub command_id: CommandId,
    /// Frozen scheduler evaluation time so exact retries derive the same projection.
    pub scheduled_at: Timestamp,
    pub definition: RoutineDefinition,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EditRoutineInput {
    pub command_id: CommandId,
    pub routine: RoutineId,
    pub expected_revision: RoutineRevision,
    /// Frozen scheduler evaluation time so exact retries derive the same projection.
    pub scheduled_at: Timestamp,
    pub definition: RoutineDefinition,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SetRoutinePausedInput {
    pub command_id: CommandId,
    pub routine: RoutineId,
    pub expected_revision: RoutineRevision,
    pub paused_at: Timestamp,
    pub paused: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DeleteRoutineInput {
    pub command_id: CommandId,
    pub routine: RoutineId,
    pub expected_revision: RoutineRevision,
    pub deleted_at: Timestamp,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DeleteOwnRoutineInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub run: RunId,
    pub routine: RoutineId,
    pub expected_revision: RoutineRevision,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineListItem {
    pub definition: RoutineDefinition,
    pub deleted_at: Option<Timestamp>,
    pub last_run: Option<RoutineLastRun>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutineLastRunState {
    Ok,
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineLastRun {
    pub project: ProjectId,
    pub routine: RoutineId,
    pub occurrence: OccurrenceId,
    pub task: TaskId,
    pub run: RunId,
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
pub struct RunRoutineNowInput {
    pub command_id: CommandId,
    pub routine: RoutineId,
    pub expected_revision: RoutineRevision,
    pub requested_at: Timestamp,
    pub occurrence: Occurrence,
    pub title: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AdmitScheduledOccurrenceInput {
    pub command_id: CommandId,
    pub routine: RoutineId,
    pub expected_revision: RoutineRevision,
    pub expected_due: NextDue,
    pub following_due: Option<NextDue>,
    pub scheduled_at: Timestamp,
    pub occurrence: Occurrence,
    /// Bounded missed-key history committed with the admitted or catch-up anchor occurrence.
    pub history: Vec<ScheduledOccurrenceHistory>,
}

/// One frozen history row attached to a scheduled admission transaction.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ScheduledOccurrenceHistory {
    pub command_id: CommandId,
    pub occurrence: Occurrence,
}
