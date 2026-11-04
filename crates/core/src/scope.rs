use crate::{MissionId, ProjectId, SliceId, TaskId};
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct Scope {
    project: ProjectId,
    mission: Option<MissionId>,
    slice: Option<SliceId>,
}

#[derive(Deserialize)]
struct ScopeRepr {
    project: ProjectId,
    mission: Option<MissionId>,
    slice: Option<SliceId>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ScopeError {
    #[error("a slice requires a mission")]
    SliceWithoutMission,
}

impl Scope {
    /// Creates project-scoped work, optionally narrowed to a mission and slice.
    ///
    /// # Errors
    ///
    /// Returns [`ScopeError::SliceWithoutMission`] if a slice is present without its mission.
    pub fn new(
        project: ProjectId,
        mission: Option<MissionId>,
        slice: Option<SliceId>,
    ) -> Result<Self, ScopeError> {
        if slice.is_some() && mission.is_none() {
            return Err(ScopeError::SliceWithoutMission);
        }
        Ok(Self {
            project,
            mission,
            slice,
        })
    }

    #[must_use]
    pub const fn project(&self) -> ProjectId {
        self.project
    }

    #[must_use]
    pub const fn mission(&self) -> Option<MissionId> {
        self.mission
    }

    #[must_use]
    pub const fn slice(&self) -> Option<SliceId> {
        self.slice
    }
}

impl<'de> Deserialize<'de> for Scope {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let repr = ScopeRepr::deserialize(deserializer)?;
        Self::new(repr.project, repr.mission, repr.slice).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TaskContext {
    id: TaskId,
    scope: Scope,
}

impl TaskContext {
    #[must_use]
    pub const fn new(id: TaskId, scope: Scope) -> Self {
        Self { id, scope }
    }

    #[must_use]
    pub const fn id(&self) -> TaskId {
        self.id
    }

    #[must_use]
    pub const fn scope(&self) -> &Scope {
        &self.scope
    }
}
