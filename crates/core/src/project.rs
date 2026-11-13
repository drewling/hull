use crate::{
    Actor, CommandId, EventCursor, MissionId, PodId, ProjectId, Scope, SeatId, SliceId, Timestamp,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Whether project creation inserted a record or found the existing canonical root.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectCreationOutcome {
    Created(ProjectId),
    AlreadyExists(ProjectId),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectRecord {
    pub id: ProjectId,
    pub name: String,
    pub root: PathBuf,
    pub created_at: Timestamp,
}

/// One persisted project in the user-visible project list.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectListItem {
    pub id: ProjectId,
    pub name: String,
    pub root: PathBuf,
    pub created_at: Timestamp,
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

/// One bounded project-list page and the durable journal high-water observed with it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectListSnapshot {
    pub page: ProjectListPage,
    pub cursor: EventCursor,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatRecord {
    pub id: SeatId,
    pub project: ProjectId,
    pub name: String,
    pub role: String,
    pub created_at: Timestamp,
    pub pod: Option<PodId>,
}

/// A named project-local team pod.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PodRecord {
    pub id: PodId,
    pub project: ProjectId,
    pub name: String,
    pub created_at: Timestamp,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectRoster {
    pub project: ProjectRecord,
    pub pods: Vec<PodRecord>,
    pub seats: Vec<SeatRecord>,
    pub cursor: EventCursor,
    pub has_more: bool,
}

/// Continuation after the last seat of the previous page.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectSeatCursor {
    pub project: ProjectId,
    pub created_at: String,
    pub seat: SeatId,
}

/// One page of the project roster.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectSeatPage {
    pub seats: Vec<SeatRecord>,
    pub next_cursor: Option<ProjectSeatCursor>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateMissionInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub mission: MissionId,
    pub name: String,
    pub goal: Option<String>,
    pub done_condition: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateSliceInput {
    pub command_id: CommandId,
    pub parent: Scope,
    pub slice: SliceId,
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreatePodInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub pod: PodId,
    pub name: String,
    pub actor: Actor,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RenamePodInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub pod: PodId,
    pub name: String,
    pub actor: Actor,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RenameSeatInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub name: String,
    pub actor: Actor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SetSeatPodInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub pod: Option<PodId>,
    pub actor: Actor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectLeadState {
    Uninitialized,
    Designated,
    Revoked,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectLeadDesignation {
    pub state: ProjectLeadState,
    /// Present only while the designation is active.
    pub seat: Option<SeatId>,
}

/// Project-list and Inbox invalidations found while advancing through the shared event journal.
///
/// Keep `high_water` fixed when continuing a catch-up sequence with `has_more`. Once caught up,
/// `next_cursor` advances through that high-water even if no scanned events affected these views.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectListChangePage {
    pub changed_projects: Vec<ProjectId>,
    pub changed_decision_projects: Vec<ProjectId>,
    pub changed_seat_name_projects: Vec<ProjectId>,
    pub next_cursor: EventCursor,
    pub high_water: EventCursor,
    pub has_more: bool,
}

/// One mission and its slices for the project sidebar.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectMission {
    pub id: MissionId,
    pub name: String,
    pub goal: Option<String>,
    pub done_condition: Option<String>,
    /// Open decisions routed to the user in this mission or any of its slices.
    pub needs_you_count: u64,
    pub slices: Vec<ProjectSlice>,
}

/// One slice in a project sidebar mission row.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectSlice {
    pub id: SliceId,
    pub name: String,
    /// Open decisions routed to the user in this exact slice scope.
    pub needs_you_count: u64,
}

/// Coherent, restart-safe mission tree and its project event cursor.
/// Mission order and slice order follow durable insertion order; mission counts include slices.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectMissionSnapshot {
    pub project: ProjectId,
    pub cursor: EventCursor,
    pub missions: Vec<ProjectMission>,
}
