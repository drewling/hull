use crate::{Actor, MissionId, PodId, ProjectId, Scope, SeatId, SliceId, Timestamp};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Maximum role instructions accepted for a seat.
pub const MAX_SEAT_ROLE_PROMPT_BYTES: usize = 1_048_576;

/// Approved symbols for agent-created seats, in the same order as the bundled assets.
pub const SEAT_ICON_NAMES: [&str; 64] = [
    "code-xml",
    "terminal",
    "braces",
    "binary",
    "hammer",
    "wrench",
    "package",
    "workflow",
    "eye",
    "scan-eye",
    "search",
    "scan-search",
    "git-compare",
    "git-pull-request",
    "shield-check",
    "bug",
    "telescope",
    "compass",
    "microscope",
    "flask-conical",
    "book-open",
    "library",
    "file-search",
    "lightbulb",
    "palette",
    "paintbrush",
    "pen-tool",
    "pencil",
    "ruler",
    "layout-dashboard",
    "monitor",
    "accessibility",
    "target",
    "flag",
    "clipboard-list",
    "list-checks",
    "list-todo",
    "calendar-clock",
    "route",
    "git-branch",
    "database",
    "server",
    "cloud",
    "network",
    "chart-column",
    "chart-pie",
    "chart-no-axes-combined",
    "files",
    "users",
    "user-round",
    "bot",
    "brain-circuit",
    "messages-square",
    "message-circle",
    "inbox",
    "send",
    "settings",
    "cog",
    "shield",
    "lock-keyhole",
    "key-round",
    "timer",
    "bell",
    "zap",
];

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
    /// Folders added beside the root, in order.
    pub added_folders: Vec<crate::ProjectFolder>,
}

/// One persisted project in the user-visible project list.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectListItem {
    pub id: ProjectId,
    pub name: String,
    pub root: PathBuf,
    pub created_at: Timestamp,
    pub order: u64,
    pub running: bool,
    /// Archived projects remain visible at the end of the list and can be restored.
    pub archived_at: Option<Timestamp>,
    /// Folders added beside the root, in order.
    pub added_folders: Vec<crate::ProjectFolder>,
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
    /// Each seat's saved route, absent when it uses the host default, and whether it has
    /// standing instructions (a non-blank role prompt), and when its latest run last worked.
    pub seats: Vec<(
        SeatRecord,
        Option<crate::SeatModelRoute>,
        bool,
        Option<String>,
    )>,
    pub next_cursor: Option<ProjectSeatCursor>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateMissionInput {
    pub project: ProjectId,
    pub mission: MissionId,
    pub name: String,
    pub goal: Option<String>,
    pub done_condition: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateSliceInput {
    pub parent: Scope,
    pub slice: SliceId,
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateSeatInput {
    pub project: ProjectId,
    pub seat: SeatId,
    pub name: String,
    pub role: String,
    pub icon: Option<String>,
    pub role_prompt: Option<String>,
    pub actor: Actor,
    pub initial_model: Option<crate::SeatModelRoute>,
    /// The seat's own Git worktree, when it works apart from the project's shared checkout.
    pub checkout: Option<std::path::PathBuf>,
    /// A brief held for the seat's first assignment; creating the seat runs no work.
    pub first_brief: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreatePodInput {
    pub project: ProjectId,
    pub pod: PodId,
    pub name: String,
    pub actor: Actor,
}

/// A team object an agent may remove or retire by ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TeamObject {
    Pod(PodId),
    Mission(MissionId),
    Slice(SliceId),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RenamePodInput {
    pub project: ProjectId,
    pub pod: PodId,
    pub name: String,
    pub actor: Actor,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RenameSeatInput {
    pub project: ProjectId,
    pub seat: SeatId,
    pub name: String,
    pub actor: Actor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SetSeatPodInput {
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
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectLeadDesignation {
    pub state: ProjectLeadState,
    /// Present only while the designation is active.
    pub seat: Option<SeatId>,
}

/// The lead designation and whether provisioning created it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectLeadProvision {
    pub designation: ProjectLeadDesignation,
    /// True when a new seat and designation were created.
    pub created: bool,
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
    /// What Project home lists under the mission. Agents read the work tools instead.
    #[serde(skip)]
    pub tasks: Vec<ProjectMissionTask>,
}

impl ProjectMission {
    /// Every task is done and nothing in it waits on the user.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.needs_you_count == 0
            && !self.tasks.is_empty()
            && self
                .tasks
                .iter()
                .all(|task| task.state == MissionTaskState::Done)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MissionTaskState {
    NotStarted,
    Working,
    WaitingOnYou,
    Failed,
    Done,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectMissionTask {
    pub id: crate::TaskId,
    pub title: String,
    pub owner: Option<SeatId>,
    pub owner_name: Option<String>,
    pub state: MissionTaskState,
    /// When its last run or result was recorded.
    pub moved_at: Option<crate::Timestamp>,
    /// The finished result its row opens, cleared from Delivered or not.
    pub result: Option<crate::ProjectCompletedWorkItem>,
}

/// One slice in a project sidebar mission row.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectSlice {
    pub id: SliceId,
    pub name: String,
    /// Open decisions routed to the user in this exact slice scope.
    pub needs_you_count: u64,
}

/// Coherent, restart-safe mission tree.
/// Mission order and slice order follow durable insertion order; mission counts include slices.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectMissionSnapshot {
    pub project: ProjectId,
    pub missions: Vec<ProjectMission>,
}
