pub use crate::ids::{DecisionId, DecisionOptionId, OccurrenceId, RoutineId};

use serde::{Deserialize, Serialize};

crate::ids::revision!(DecisionRevision);
crate::ids::revision!(RoutineRevision);

pub mod decision;
pub mod occurrence;
pub mod routine;
pub mod work_execution;
pub mod work_handoff;

pub use decision::{
    AnswerOrigin, BlockedWorkContext, BlockedWorkItem, DecisionAnswer, DecisionConstraint,
    DecisionError, DecisionHopState, DecisionOption, DecisionOrigin, DecisionQuestionKind,
    DecisionRequest, DecisionResponseKind, DecisionResponsePayload, DecisionRouteHop,
    DecisionState, DecisionUrgency, DecisionValue, PinnedProposal, ReviewLink,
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
pub use work_handoff::{
    MAX_HANDOFF_CONTEXT_BYTES, MAX_HANDOFF_EVIDENCE_REFS, MAX_HANDOFF_FIELD_BYTES,
    WorkHandoffContext, WorkHandoffContextError,
};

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
