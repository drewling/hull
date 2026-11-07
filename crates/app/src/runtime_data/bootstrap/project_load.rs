use hull_core::{CommandId, ProjectId, Scope, SeatViewSnapshot};
use hull_runtime::{ProjectListPage, ProjectListSnapshot, RuntimeError};
use std::sync::Arc;
use tokio::task::JoinError;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectSelection {
    project: ProjectId,
    scope: Option<Scope>,
    request_id: CommandId,
}

impl ProjectSelection {
    pub const fn new(project: ProjectId, request_id: CommandId) -> Self {
        Self {
            project,
            scope: None,
            request_id,
        }
    }

    pub const fn new_with_scope(
        project: ProjectId,
        scope: Option<Scope>,
        request_id: CommandId,
    ) -> Self {
        Self {
            project,
            scope,
            request_id,
        }
    }

    pub const fn project(self) -> ProjectId {
        self.project
    }
}

#[derive(Default)]
pub struct ProjectSelectionEpoch {
    current: Option<ProjectSelection>,
}

impl ProjectSelectionEpoch {
    pub fn select(&mut self, project: ProjectId) -> ProjectSelection {
        self.select_with_scope(project, None)
    }

    pub fn select_with_scope(
        &mut self,
        project: ProjectId,
        scope: Option<Scope>,
    ) -> ProjectSelection {
        let selection = ProjectSelection::new_with_scope(project, scope, CommandId::new());
        self.current = Some(selection);
        selection
    }

    pub fn is_current(&self, selection: ProjectSelection) -> bool {
        self.current == Some(selection)
    }
}

#[derive(Clone, Debug)]
pub enum ProjectLoadError {
    Busy,
    Runtime(Arc<RuntimeError>),
    ExecutorStopped,
    TaskFailed(Arc<JoinError>),
}

impl PartialEq for ProjectLoadError {
    fn eq(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (Self::Busy, Self::Busy)
                | (Self::Runtime(_), Self::Runtime(_))
                | (Self::ExecutorStopped, Self::ExecutorStopped)
                | (Self::TaskFailed(_), Self::TaskFailed(_))
        )
    }
}

impl Eq for ProjectLoadError {}

impl std::fmt::Display for ProjectLoadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy => formatter.write_str("project data is busy"),
            Self::Runtime(_) => formatter.write_str("project data operation failed"),
            Self::ExecutorStopped => formatter.write_str("project data executor stopped"),
            Self::TaskFailed(_) => formatter.write_str("project data task failed"),
        }
    }
}

impl std::error::Error for ProjectLoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Runtime(error) => Some(error.as_ref()),
            Self::TaskFailed(error) => Some(error.as_ref()),
            Self::Busy | Self::ExecutorStopped => None,
        }
    }
}

impl From<RuntimeError> for ProjectLoadError {
    fn from(error: RuntimeError) -> Self {
        Self::Runtime(Arc::new(error))
    }
}

pub struct ProjectLoadOutcome {
    pub selection: ProjectSelection,
    pub result: Result<SeatViewSnapshot, ProjectLoadError>,
}

pub struct ProjectListLoadOutcome {
    #[cfg(test)]
    pub offset: usize,
    pub result: Result<ProjectListPage, ProjectLoadError>,
}

pub struct ProjectListSnapshotLoadOutcome {
    pub offset: usize,
    pub result: Result<ProjectListSnapshot, ProjectLoadError>,
}

#[derive(Debug)]
pub enum ProjectCommandError {
    ExecutorStopped,
    Runtime(RuntimeError),
}

impl std::fmt::Display for ProjectCommandError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ExecutorStopped => formatter.write_str("project command executor stopped"),
            Self::Runtime(error) => write!(formatter, "project command failed: {error}"),
        }
    }
}

impl std::error::Error for ProjectCommandError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Runtime(error) => Some(error),
            Self::ExecutorStopped => None,
        }
    }
}
