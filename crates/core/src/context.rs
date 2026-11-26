use crate::{AttemptId, ProjectId, RunId, RunState, SeatId, TaskId};
use serde::{Deserialize, Serialize};

/// A run to admit. It starts at attempt 1 on the given route and model.
#[derive(Clone, Debug)]
pub struct NewRun {
    pub id: RunId,
    pub target: RunTarget,
    pub seat: SeatId,
    pub route_id: String,
    pub model: String,
}

/// What a run works on. Host is the project-free Hull lead: no project and no task.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunTarget {
    Project { project: ProjectId, task: TaskId },
    Host,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RunContext {
    pub run: RunId,
    pub owner: SeatId,
    pub target: RunTarget,
}

/// A durable run and its current execution state.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    pub context: RunContext,
    pub state: RunState,
    pub attempt: AttemptId,
    pub route_id: String,
    pub model: String,
    pub error: Option<String>,
    pub source_task_id: Option<TaskId>,
}

impl RunContext {
    #[must_use]
    pub const fn project(&self) -> Option<ProjectId> {
        match self.target {
            RunTarget::Project { project, .. } => Some(project),
            RunTarget::Host => None,
        }
    }

    #[must_use]
    pub const fn task(&self) -> Option<TaskId> {
        match self.target {
            RunTarget::Project { task, .. } => Some(task),
            RunTarget::Host => None,
        }
    }
}
