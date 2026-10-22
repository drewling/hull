use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

macro_rules! workflow_id {
    ($($name:ident),+ $(,)?) => {$ (
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            #[allow(clippy::new_without_default)]
            #[must_use]
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }

            #[must_use]
            pub const fn from_uuid(value: Uuid) -> Self {
                Self(value)
            }

            #[must_use]
            pub const fn as_uuid(self) -> Uuid {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(formatter)
            }
        }
    )+ };
}

workflow_id!(DecisionId, DecisionOptionId, RoutineId, OccurrenceId);

macro_rules! positive_revision {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
        #[serde(transparent)]
        pub struct $name(std::num::NonZeroU64);

        impl $name {
            pub const FIRST: Self = Self(std::num::NonZeroU64::MIN);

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

pub use decision::{
    AnswerOrigin, BlockedWorkContext, BlockedWorkItem, DecisionAnswer, DecisionConstraint,
    DecisionError, DecisionHopState, DecisionOption, DecisionOrigin, DecisionQuestionKind,
    DecisionRequest, DecisionResponseKind, DecisionResponsePayload, DecisionRouteHop,
    DecisionState, DecisionUrgency, DecisionValue, PinnedAction, PinnedProposal,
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
