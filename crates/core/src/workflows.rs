pub use crate::ids::{DecisionId, DecisionOptionId, OccurrenceId, RoutineId};

use serde::{Deserialize, Serialize};

crate::ids::revision!(DecisionRevision);
crate::ids::revision!(RoutineRevision);

pub mod decision;
pub mod occurrence;
pub mod routine;
pub mod work_execution;

pub use decision::{
    AnswerOrigin, BlockedWorkContext, BlockedWorkItem, DecisionAnswer, DecisionConstraint,
    DecisionError, DecisionHopState, DecisionOption, DecisionOrigin, DecisionQuestionKind,
    DecisionRequest, DecisionResponseKind, DecisionResponsePayload, DecisionRouteHop,
    DecisionScope, DecisionSource, DecisionState, DecisionUrgency, DecisionValue, PinnedProposal,
    ReviewLink,
};
pub use occurrence::{
    HoldReason, NominalRange, NominalScheduledOccurrenceKey, Occurrence, OccurrenceDisposition,
    OccurrenceError, OccurrenceFailureReason, OccurrenceKey, OccurrenceResolution,
    OccurrenceResolutionError, OccurrenceTiming, SkipReason,
};
pub use routine::{
    MissedRunPolicy, NextDue, PausedRange, PinnedRoutineWork, Recurrence, RoutineDefinition,
    RoutineError, ValidatedZone,
};
pub use work_execution::{WorkExecutionInputPin, WorkExecutionInputV1};

/// A request to create a decision for its owner.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateDecisionInput {
    pub actor: crate::Actor,
    pub owner: crate::SeatId,
    pub request: DecisionRequest,
}

/// A request to advance a decision to its next holder.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AdvanceDecisionRouteInput {
    pub decision: DecisionId,
    pub expected_revision: DecisionRevision,
    pub actor: crate::Actor,
    pub owner: Option<crate::SeatId>,
    pub user_override_reason: Option<String>,
}

/// A user or seat answer and the wake to create after it is recorded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnswerDecisionInput {
    pub answer: DecisionAnswer,
    pub owner: Option<crate::SeatId>,
    pub continuation_wake: Option<crate::WakeId>,
}

#[cfg(test)]
mod tests {
    use super::{DecisionRevision, RoutineRevision};

    #[test]
    fn workflow_revision_deserialization_rejects_zero() {
        assert!(serde_json::from_str::<DecisionRevision>("0").is_err());
        assert_eq!(
            serde_json::from_str::<RoutineRevision>("1").unwrap().get(),
            1
        );
    }
}
