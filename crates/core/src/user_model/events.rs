use super::{
    Actor, CommandId, Deserialize, EvidenceCursor, EvidenceEpisodeId, LearningControls, ModelScope,
    ModelSourceId, ModelStateRevision, Serialize, Timestamp, UserModelId, UserModelRevisionId,
};

/// Typed, notify-only user-model event payload.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum UserModelEvent {
    /// A provenance episode was recorded.
    EvidenceRecorded {
        episode: EvidenceEpisodeId,
        source: ModelSourceId,
        cursor: EvidenceCursor,
    },
    /// The owner corrected an earlier evidence episode.
    EvidenceCorrected {
        episode: EvidenceEpisodeId,
        supersedes: EvidenceEpisodeId,
        source: ModelSourceId,
        cursor: EvidenceCursor,
    },
    /// A source was registered or explicitly reactivated.
    ModelSourceRegistered { source: ModelSourceId },
    /// A complete model revision replaced the prior revision.
    ModelReplaced {
        model: UserModelId,
        revision: UserModelRevisionId,
        previous: Option<UserModelRevisionId>,
        evidence_cursor: EvidenceCursor,
    },
    /// The learn/use controls changed.
    LearningControlsChanged { controls: LearningControls },
    /// A source was removed.
    ModelSourceRemoved { source: ModelSourceId },
}

/// A typed notification and audit link for one user-model change.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UserModelChange {
    /// Idempotency command identity.
    pub command: CommandId,
    /// Actual initiating actor.
    pub actor: Actor,
    /// Owner-global or project scope.
    pub scope: ModelScope,
    /// Resulting state revision.
    pub state_revision: ModelStateRevision,
    /// Change time.
    pub occurred_at: Timestamp,
    /// Notify-only payload.
    pub event: UserModelEvent,
}
