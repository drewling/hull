use crate::{DecisionRequest, DecisionSource, SeatId, TaskId};
use serde::{Deserialize, Serialize};

/// Immutable work version captured when a decision asks to resolve a blocker.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DecisionBlockerPin {
    pub task: TaskId,
    pub owner: SeatId,
}

/// Current decision projection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionSnapshot {
    pub request: DecisionRequest,
    pub blocker_pin: Option<DecisionBlockerPin>,
    /// Exact durable tool proposal, when created through the run-bound tool path.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<DecisionSource>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum Actor {
    System,
    User,
    Seat(crate::SeatId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Running,
    Interrupted,
    Completed,
    Failed,
    Cancelled,
}
