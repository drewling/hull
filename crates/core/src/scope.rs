use crate::{MissionId, ProjectId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Scope {
    project: ProjectId,
    mission: Option<MissionId>,
}

impl Scope {
    /// Creates project-scoped work, optionally narrowed to a mission.
    #[must_use]
    pub const fn new(project: ProjectId, mission: Option<MissionId>) -> Self {
        Self { project, mission }
    }

    /// Includes work directly in this scope and all its descendants.
    #[must_use]
    pub fn contains(self, other: Self) -> bool {
        self.project == other.project && (self.mission.is_none() || self.mission == other.mission)
    }

    /// Project-wide scope with no mission.
    #[must_use]
    pub const fn of_project(project: ProjectId) -> Self {
        Self::new(project, None)
    }

    #[must_use]
    pub const fn project(&self) -> ProjectId {
        self.project
    }

    #[must_use]
    pub const fn mission(&self) -> Option<MissionId> {
        self.mission
    }
}
