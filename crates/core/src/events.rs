use crate::{
    CommandId, DecisionRequest, DecisionRevision, DecisionSource, MessageId, RunId, SeatId, TaskId,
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
}

/// Durable ownership of the latest Away triage attempt for a decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AwayTriage {
    /// The source question committed, but its post-tool hook has not completed.
    HookPending,
    /// The question is eligible for a future Away triage claim.
    Ready,
    /// No automatic triage is scheduled for this question.
    Manual,
    /// The message and claim were saved atomically; older links are no longer retained.
    Claimed {
        message: MessageId,
        message_fingerprint: [u8; 32],
        initial_message_fingerprint: [u8; 32],
        retry: Option<AwayTriageRetry>,
        retry_payload_hash: Option<[u8; 32]>,
        earlier_attempts: u64,
        unattributed_history: bool,
    },
}

/// Observable state of the latest typed triage message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AwayTriageDelivery {
    Queued,
    Admitted { run: RunId, state: RunState },
    Unknown,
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
    HookPending,
    Ready,
    Manual,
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
