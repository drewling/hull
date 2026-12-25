use crate::{DecisionRequest, DecisionSource, MessageId, SeatId, TaskId};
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
    /// Missing on older decisions whose earlier Away handling cannot be attributed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub away_triage: Option<AwayTriage>,
    /// IDs an earlier Hull superseded without removing their pending rows; those rows stay
    /// undelivered. Nothing adds to the list now.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ambiguous_triage_messages: Vec<MessageId>,
}

/// Durable ownership of the latest Away triage attempt for a decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AwayTriage {
    /// The question is eligible for a future Away triage claim.
    Ready,
    /// The message and claim were saved atomically. A claimed question is never claimed again.
    Claimed {
        message: MessageId,
        message_fingerprint: [u8; 32],
    },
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

impl RunState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Interrupted => "interrupted",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "running" => Some(Self::Running),
            "interrupted" => Some(Self::Interrupted),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}
