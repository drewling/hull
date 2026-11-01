pub use crate::ids::{DecisionId, DecisionOptionId, OccurrenceId, RoutineId};

use serde::{Deserialize, Serialize};

macro_rules! positive_revision {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
        #[serde(transparent)]
        pub struct $name(std::num::NonZeroU64);

        impl $name {
            pub const FIRST: Self = Self(std::num::NonZeroU64::MIN);

            /// Creates a revision from a positive integer.
            ///
            /// # Errors
            ///
            /// Returns [`InvalidWorkflowRevision`] when `value` is zero.
            pub fn new(value: u64) -> Result<Self, InvalidWorkflowRevision> {
                std::num::NonZeroU64::new(value)
                    .map(Self)
                    .ok_or(InvalidWorkflowRevision)
            }

            #[must_use]
            pub const fn get(self) -> u64 {
                self.0.get()
            }

            #[must_use]
            pub fn next(self) -> Option<Self> {
                self.get()
                    .checked_add(1)
                    .and_then(std::num::NonZeroU64::new)
                    .map(Self)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                let value = u64::deserialize(deserializer)?;
                Self::new(value).map_err(serde::de::Error::custom)
            }
        }
    };
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("workflow revision must be greater than zero")]
pub struct InvalidWorkflowRevision;

positive_revision!(DecisionRevision);
positive_revision!(RoutineRevision);

pub mod decision;
pub mod occurrence;
pub mod routine;
pub mod work_execution;
pub mod work_handoff;

pub use decision::{
    AnswerOrigin, BlockedWorkContext, BlockedWorkItem, DecisionAnswer, DecisionConstraint,
    DecisionError, DecisionHopState, DecisionOption, DecisionOrigin, DecisionQuestionKind,
    DecisionRequest, DecisionResponseKind, DecisionResponsePayload, DecisionRouteHop,
    DecisionState, DecisionUrgency, DecisionValue, PinnedAction, PinnedProposal, ReviewLink,
};
pub use occurrence::{
    HoldReason, NominalRange, NominalScheduledOccurrenceKey, Occurrence, OccurrenceDisposition,
    OccurrenceError, OccurrenceFailureReason, OccurrenceKey, OccurrenceResolution,
    OccurrenceResolutionError, OccurrenceTiming, SkipReason,
};
pub use routine::{
    IANA_TZDATA_REVISION, MissedRunPolicy, NextDue, PausedRange, PinnedRoutineWork, Recurrence,
    RoutineDefinition, RoutineError, ValidatedZone,
};
pub use work_execution::{WorkExecutionInputPin, WorkExecutionInputV1};
pub use work_handoff::{
    MAX_HANDOFF_CONTEXT_BYTES, MAX_HANDOFF_EVIDENCE_REFS, MAX_HANDOFF_FIELD_BYTES,
    WorkHandoffContext, WorkHandoffContextError,
};

#[cfg(test)]
mod tests {
    use super::{DecisionRevision, InvalidWorkflowRevision, RoutineRevision};

    #[test]
    fn workflow_revisions_reject_zero_and_checked_increment_reports_exhaustion() {
        assert_eq!(DecisionRevision::new(0), Err(InvalidWorkflowRevision));
        assert_eq!(RoutineRevision::FIRST.get(), 1);
        assert_eq!(DecisionRevision::new(u64::MAX).unwrap().next(), None);
        assert_eq!(RoutineRevision::new(1).unwrap().next().unwrap().get(), 2);
    }

    #[test]
    fn workflow_revision_deserialization_rejects_zero() {
        assert!(serde_json::from_str::<DecisionRevision>("0").is_err());
        assert_eq!(
            serde_json::from_str::<RoutineRevision>("1").unwrap().get(),
            1
        );
    }
}
