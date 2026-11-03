//! Validated Core values for the owner-controlled user model.
//!
//! This module contains value validation only. Persistence, source authorization, and
//! provenance verification belong to later Store/Runtime seams.

use crate::{
    Actor, AttemptId, CommandId, DecisionId, DecisionOptionId, DecisionResponsePayload,
    DecisionRevision, EventId, EvidenceEpisodeId, ModelSourceId, ProjectId, RunId, SourceRevision,
    Timestamp, UserModelId, UserModelProposalId, UserModelRevisionId,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fmt};

const MAX_EPISODE_BYTES: usize = 64 * 1024;
const MAX_MODEL_BYTES: usize = 16 * 1024;
const MAX_OPTIONS: usize = 16;
const MAX_OPTION_BYTES: usize = 1024;
const MAX_EPISODE_TEXT_BYTES: usize = 4096;
const MAX_BELIEFS: usize = 64;
const MAX_BELIEF_TEXT_BYTES: usize = 1024;
const MAX_CONDITION_BYTES: usize = 512;
const MAX_EVIDENCE_REFS: usize = 32;
const SUPPORTED_SCHEMA_VERSION: u32 = 1;
const SUPPORTED_COUNTING_REVISION: u32 = 1;
const MAX_PROPOSAL_BASIS_BYTES: usize = 2048;
const MAX_PROPOSAL_SOURCES: usize = 100;
const MAX_PROPOSAL_EVIDENCE: usize = 32;

/// A model's owner-global or project-specific boundary.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ModelScope {
    /// Applies to the owner rather than a fabricated project.
    OwnerGlobal,
    /// Applies only to this project.
    Project(ProjectId),
}

/// Errors from validated user-model values.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum UserModelValueError {
    /// A required text field is empty or exceeds its UTF-8 byte limit.
    #[error("text is empty or exceeds its byte limit")]
    InvalidText,
    /// A collection exceeds its declared bound or contains duplicates.
    #[error("collection is invalid or exceeds its bound")]
    InvalidCollection,
    /// The actor and evidence trust claim are incompatible.
    #[error("actor is incompatible with evidence trust")]
    InvalidTrust,
    /// A value links to itself as its prior or superseded value.
    #[error("value cannot refer to itself as prior evidence or revision")]
    InvalidLineage,
    /// The model has missing dimensions or conflicting/duplicate insufficient slots.
    #[error("model dimensions have missing or conflicting coverage")]
    InvalidDimensions,
    /// The model schema or counting revision is unsupported.
    #[error("unsupported user-model schema or counting revision")]
    UnsupportedRevision,
    /// A revision number must be positive.
    #[error("model revision must be positive")]
    InvalidRevision,
    /// The canonical serialized value exceeds its aggregate byte limit.
    #[error("serialized value exceeds its byte limit")]
    TooLarge,
}

mod belief_revision;
mod events;
mod evidence;
mod proposal;
mod source;

pub use belief_revision::{
    BeliefUncertainty, ConditionalBelief, ConditionalBeliefInput, EvidenceCursor, ModelDimension,
    ModelRevision, ModelStateRevision, UserModelRevision, UserModelRevisionInput,
};
pub use events::{UserModelChange, UserModelEvent};
pub use evidence::{EvidenceEpisode, EvidenceEpisodeInput, EvidenceTrust};
pub use proposal::{
    InvalidModelProposalRevision, LearningControls, ModelProposalAnswer, ModelProposalConfidence,
    ModelProposalContent, ModelProposalInput, ModelProposalPin, ModelProposalReplayKey,
    ModelProposalRevision, ModelProposalStatus, UserModelProposal,
};
pub use source::{ModelSource, SourcePermissions, SourceStatus};

fn validate_text(
    value: &str,
    max_bytes: usize,
    allow_empty: bool,
) -> Result<(), UserModelValueError> {
    if (!allow_empty && value.is_empty()) || value.len() > max_bytes {
        return Err(UserModelValueError::InvalidText);
    }
    Ok(())
}

fn has_duplicates<T: Ord + Copy>(values: &[T]) -> bool {
    let mut seen = BTreeSet::new();
    values.iter().any(|value| !seen.insert(*value))
}

fn validate_serialized_size<T: Serialize>(
    value: &T,
    max_bytes: usize,
) -> Result<(), UserModelValueError> {
    let bytes = serde_json::to_vec(value).map_err(|_| UserModelValueError::TooLarge)?;
    if bytes.len() > max_bytes {
        Err(UserModelValueError::TooLarge)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BeliefUncertainty, ConditionalBelief, ConditionalBeliefInput, EvidenceCursor,
        EvidenceEpisode, EvidenceEpisodeInput, EvidenceTrust, LearningControls, ModelDimension,
        ModelRevision, ModelScope, ModelSource, ModelSourceId, ModelStateRevision,
        SourcePermissions, SourceStatus, UserModelId, UserModelRevision, UserModelRevisionInput,
    };
    use crate::{Actor, AttemptId, EventId, RunId, SourceRevision, Timestamp};

    fn permissions() -> SourcePermissions {
        SourcePermissions::new(true, true)
    }

    fn episode_input() -> EvidenceEpisodeInput {
        EvidenceEpisodeInput {
            id: crate::EvidenceEpisodeId::new(),
            source: ModelSourceId::new(),
            source_revision: SourceRevision::new(
                crate::ProjectRelativePath::new("notes/source.md").unwrap(),
                crate::ContentHash::sha256(b"source"),
            ),
            origin_event: Some(EventId::new()),
            dedup_key: "event-1".to_owned(),
            scope: ModelScope::OwnerGlobal,
            actor: Actor::User,
            trust: EvidenceTrust::ExplicitUser,
            situation: "Choose a retry policy".to_owned(),
            options: vec!["retry".to_owned(), "stop".to_owned()],
            selection_or_correction: "stop".to_owned(),
            rationale: Some("The operation is irreversible".to_owned()),
            supersedes: None,
            occurred_at: Some(Timestamp::now()),
            recorded_at: Timestamp::now(),
        }
    }

    fn belief(dimension: ModelDimension) -> ConditionalBelief {
        ConditionalBelief::new(ConditionalBeliefInput {
            dimension,
            condition: "when the effect is irreversible".to_owned(),
            belief: "prefer asking before proceeding".to_owned(),
            supporting: vec![crate::EvidenceEpisodeId::new()],
            counterexamples: Vec::new(),
            uncertainty: BeliefUncertainty::Tentative,
        })
        .unwrap()
    }

    fn revision_input() -> UserModelRevisionInput {
        let dimensions = [
            ModelDimension::Priorities,
            ModelDimension::Tradeoffs,
            ModelDimension::Risk,
            ModelDimension::Taste,
            ModelDimension::Communication,
        ];
        UserModelRevisionInput {
            model: UserModelId::new(),
            id: crate::UserModelRevisionId::new(),
            revision: ModelRevision::new(1).unwrap(),
            previous: None,
            scope: ModelScope::OwnerGlobal,
            expected_state: ModelStateRevision::new(0),
            evidence_cursor: EvidenceCursor::new(0),
            policy_revision: 1,
            beliefs: dimensions.into_iter().map(belief).collect(),
            insufficient_dimensions: Vec::new(),
            generation_run: RunId::new(),
            generation_attempt: AttemptId::new(),
            schema_version: 1,
            counting_revision: 1,
            committed_at: Timestamp::now(),
        }
    }

    #[test]
    fn revision_and_cursor_types_are_distinct_and_checked() {
        assert!(ModelRevision::new(0).is_err());
        assert!(ModelRevision::new(1).is_ok());
        assert_eq!(ModelStateRevision::new(u64::MAX).next(), None);
        assert_eq!(EvidenceCursor::new(u64::MAX).next(), None);
        assert_eq!(
            serde_json::to_value(ModelStateRevision::new(7)).unwrap(),
            serde_json::json!(7_u64)
        );
        assert_eq!(
            serde_json::from_value::<ModelStateRevision>(serde_json::json!(7)).unwrap(),
            ModelStateRevision::new(7)
        );
        assert_eq!(
            serde_json::from_value::<EvidenceCursor>(serde_json::json!(7)).unwrap(),
            EvidenceCursor::new(7)
        );
        assert_eq!(
            ModelStateRevision::new(7).next(),
            Some(ModelStateRevision::new(8))
        );
        assert_eq!(EvidenceCursor::new(7).next(), Some(EvidenceCursor::new(8)));
    }

    #[test]
    fn source_permissions_ignore_legacy_route_disclosure_allowlists() {
        let legacy = serde_json::json!({
            "learn": true,
            "use_for_model": false,
            "disclose_to": ["route-a"]
        });
        let permissions = serde_json::from_value::<SourcePermissions>(legacy).unwrap();
        assert!(permissions.learn());
        assert!(!permissions.use_for_model());
        assert_eq!(
            serde_json::to_value(permissions).unwrap(),
            serde_json::json!({ "learn": true, "use_for_model": false })
        );
    }

    #[test]
    fn evidence_trust_actor_and_serialized_input_are_validated() {
        let mut input = episode_input();
        input.actor = Actor::Seat(crate::SeatId::new());
        assert!(EvidenceEpisode::new(input).is_err());
        let mut input = episode_input();
        input.trust = EvidenceTrust::AgentInference;
        assert!(EvidenceEpisode::new(input).is_err());
        let mut input = episode_input();
        input.trust = EvidenceTrust::ImportedAttributed;
        assert!(EvidenceEpisode::new(input).is_err());
        let episode = EvidenceEpisode::new(episode_input()).unwrap();
        let mut encoded = serde_json::to_value(episode).unwrap();
        encoded["situation"] = serde_json::Value::String(String::new());
        assert!(serde_json::from_value::<EvidenceEpisode>(encoded).is_err());
    }

    #[test]
    fn imported_attributed_episodes_remain_readable() {
        let mut input = episode_input();
        input.actor = Actor::System;
        input.trust = EvidenceTrust::ImportedAttributed;
        input.origin_event = None;
        let episode = EvidenceEpisode::new_imported_attributed(input).unwrap();

        let encoded = serde_json::to_value(&episode).unwrap();
        assert_eq!(encoded["trust"], "ImportedAttributed");
        assert_eq!(
            serde_json::from_value::<EvidenceEpisode>(encoded).unwrap(),
            episode
        );
    }

    #[test]
    fn episode_text_options_and_self_supersession_are_bounded() {
        let mut input = episode_input();
        input.options = (0..17).map(|index| format!("option-{index}")).collect();
        assert!(EvidenceEpisode::new(input).is_err());

        let mut input = episode_input();
        input.options = vec!["x".repeat(1025)];
        assert!(EvidenceEpisode::new(input).is_err());

        let mut input = episode_input();
        input.supersedes = Some(input.id);
        assert!(EvidenceEpisode::new(input).is_err());
    }

    #[test]
    fn evidence_field_and_model_serialized_size_caps_are_enforced() {
        let mut episode = episode_input();
        episode.situation = "x".repeat(4096);
        assert!(EvidenceEpisode::new(episode.clone()).is_ok());
        episode.situation = "x".repeat(4097);
        assert!(EvidenceEpisode::new(episode).is_err());
        let mut revision = revision_input();
        revision.beliefs = [
            ModelDimension::Priorities,
            ModelDimension::Tradeoffs,
            ModelDimension::Risk,
            ModelDimension::Taste,
            ModelDimension::Communication,
        ]
        .into_iter()
        .map(|dimension| {
            ConditionalBelief::new(ConditionalBeliefInput {
                dimension,
                condition: "x".repeat(512),
                belief: "y".repeat(1024),
                supporting: (0..32).map(|_| crate::EvidenceEpisodeId::new()).collect(),
                counterexamples: (0..32).map(|_| crate::EvidenceEpisodeId::new()).collect(),
                uncertainty: BeliefUncertainty::Supported,
            })
            .unwrap()
        })
        .collect();
        assert!(UserModelRevision::new(revision).is_err());
    }

    #[test]
    fn model_revision_covers_each_dimension_and_deserialize_validates() {
        let mut input = revision_input();
        input.insufficient_dimensions.push(ModelDimension::Risk);
        assert!(UserModelRevision::new(input).is_err());
        let mut input = revision_input();
        input.beliefs.pop();
        assert!(UserModelRevision::new(input).is_err());

        let mut input = revision_input();
        input
            .beliefs
            .retain(|belief| belief.dimension() != ModelDimension::Risk);
        input.insufficient_dimensions.push(ModelDimension::Risk);
        assert!(UserModelRevision::new(input).is_ok());

        let mut input = revision_input();
        input
            .beliefs
            .retain(|belief| belief.dimension() != ModelDimension::Risk);
        input
            .insufficient_dimensions
            .extend([ModelDimension::Risk, ModelDimension::Risk]);
        assert!(UserModelRevision::new(input).is_err());

        let mut input = revision_input();
        input.beliefs.push(input.beliefs[2].clone());
        assert!(UserModelRevision::new(input).is_ok());

        let mut input = revision_input();
        let repeated = input.beliefs[2].clone();
        input
            .beliefs
            .extend(std::iter::repeat_n(repeated.clone(), 59));
        assert!(UserModelRevision::new(input.clone()).is_ok());
        input.beliefs.push(repeated);
        assert!(UserModelRevision::new(input).is_err());

        let revision = UserModelRevision::new(revision_input()).unwrap();
        let mut encoded = serde_json::to_value(revision).unwrap();
        encoded["beliefs"][0]["condition"] = serde_json::Value::String(String::new());
        assert!(serde_json::from_value::<UserModelRevision>(encoded).is_err());

        let mut input = revision_input();
        input.schema_version = 2;
        assert!(UserModelRevision::new(input).is_err());
        let mut input = revision_input();
        input.counting_revision = 0;
        assert!(UserModelRevision::new(input).is_err());
        let mut input = revision_input();
        input.previous = Some(input.id);
        assert!(UserModelRevision::new(input).is_err());
    }

    #[test]
    fn content_debug_is_redacted_and_controls_default_disabled() {
        let episode = EvidenceEpisode::new(episode_input()).unwrap();
        let debug = format!("{episode:?}");
        assert!(!debug.contains("Choose a retry policy"));
        assert!(!debug.contains("The operation is irreversible"));
        let source = ModelSource::new(
            ModelSourceId::new(),
            ModelScope::OwnerGlobal,
            SourceRevision::new(
                crate::ProjectRelativePath::new("private/source.md").unwrap(),
                crate::ContentHash::sha256(b"private"),
            ),
            "markdown-v1".to_owned(),
            permissions(),
            SourceStatus::Active,
            Timestamp::now(),
        )
        .unwrap();
        let source_debug = format!("{source:?}");
        assert!(!source_debug.contains("markdown-v1"));
        assert!(!source_debug.contains("private/source.md"));
        let mut encoded = serde_json::to_value(source).unwrap();
        encoded["parser_version"] = serde_json::Value::String(String::new());
        assert!(serde_json::from_value::<ModelSource>(encoded).is_err());

        let revision = UserModelRevision::new(revision_input()).unwrap();
        let revision_debug = format!("{revision:?}");
        assert!(!revision_debug.contains("prefer asking before proceeding"));
        assert!(!revision_debug.contains("when the effect is irreversible"));
        assert!(!LearningControls::default().learn_enabled());
        assert!(!LearningControls::default().use_enabled());
    }
}
