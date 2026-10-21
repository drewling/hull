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
