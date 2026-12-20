use crate::{
    CommandId, DecisionRequest, DecisionRevision, DecisionSource, MessageId, SeatId, TaskId,
};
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
    /// Superseded IDs whose pending rows could not be safely removed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ambiguous_triage_messages: Vec<MessageId>,
}

/// Durable ownership of the latest Away triage attempt for a decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AwayTriage {
    /// The question is eligible for a future Away triage claim.
    Ready,
    /// The message and claim were saved atomically; older links are no longer retained.
    Claimed {
        message: MessageId,
        message_fingerprint: [u8; 32],
        retry: Option<AwayTriageRetry>,
        retry_payload_hash: Option<[u8; 32]>,
    },
}

/// The most recent explicit retry, retained to recognize its exact resubmission.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AwayTriageRetry {
    pub command: CommandId,
    pub expected_revision: DecisionRevision,
    pub expected: AwayTriageExpectation,
}

/// The state the user saw before choosing a fresh triage attempt.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AwayTriageExpectation {
    Unattributed,
    Claimed { message: MessageId },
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
    pub fn from_str(value: &str) -> Option<Self> {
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

#[cfg(test)]
mod tests {
    use super::RunState;

    #[test]
    fn run_state_text_round_trips_every_persisted_state() {
        for state in [
            RunState::Running,
            RunState::Interrupted,
            RunState::Completed,
            RunState::Failed,
            RunState::Cancelled,
        ] {
            assert_eq!(RunState::from_str(state.as_str()), Some(state));
        }
        assert_eq!(RunState::from_str("unknown"), None);
    }
}
