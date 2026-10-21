use crate::RunId;
use crate::{Scope, SourceRevision, TaskId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RunContext {
    pub run: RunId,
    pub task: TaskId,
    pub scope: Scope,
    pub owner: OwnerFence,
    pub sources: Vec<SourceRevision>,
}

impl RunContext {
    #[must_use]
    pub const fn new(
        run: RunId,
        task: TaskId,
        scope: Scope,
        owner: OwnerFence,
        sources: Vec<SourceRevision>,
    ) -> Self {
        Self {
            run,
            task,
            scope,
            owner,
            sources,
        }
    }
}

/// Provider-neutral identity for the approved route used by one persisted attempt.
///
/// `source_revision` pins the configuration source used to resolve the route. The credential
/// field is an opaque reference only and must never contain credential material.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AttemptRouteSnapshot {
    pub provider: String,
    pub route: String,
    pub model: String,
    pub source_revision: SourceRevision,
    pub credential_ref: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OwnerFence {
    pub seat: crate::SeatId,
    pub generation: crate::Generation,
}

impl OwnerFence {
    #[must_use]
    pub const fn new(seat: crate::SeatId, generation: crate::Generation) -> Self {
        Self { seat, generation }
    }
}
