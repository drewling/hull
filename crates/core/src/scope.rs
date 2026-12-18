use crate::{MissionId, ProjectId, SliceId};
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

    /// Includes work directly in this scope and all its descendants.
    #[must_use]
    pub fn contains(self, other: Self) -> bool {
        self.project == other.project
            && (self.mission.is_none() || self.mission == other.mission)
            && (self.slice.is_none() || self.slice == other.slice)
    }

    /// Project-wide scope with no mission or slice.
    #[must_use]
    pub const fn of_project(project: ProjectId) -> Self {
        Self {
            project,
            mission: None,
            slice: None,
        }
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
