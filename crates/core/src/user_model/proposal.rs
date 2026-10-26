use super::{
    AttemptId, CommandId, DecisionId, DecisionOptionId, DecisionResponsePayload, DecisionRevision,
    Deserialize, EvidenceCursor, EvidenceEpisodeId, MAX_MODEL_BYTES, MAX_PROPOSAL_BASIS_BYTES,
    MAX_PROPOSAL_EVIDENCE, MAX_PROPOSAL_SOURCES, ModelScope, ModelSourceId, ModelStateRevision,
    ProjectId, RunId, Serialize, SourceRevision, Timestamp, UserModelId, UserModelProposalId,
    UserModelRevisionId, UserModelValueError, has_duplicates, validate_serialized_size,
    validate_text,
};

/// Owner controls for model learning and use, disabled by default.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct LearningControls {
    learn_enabled: bool,
    use_enabled: bool,
}

/// Revision number for one immutable model-generated proposal record.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct ModelProposalRevision(u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("model proposal revision must be greater than zero")]
pub struct InvalidModelProposalRevision;

impl ModelProposalRevision {
    /// Creates a positive proposal revision.
    ///
    /// # Errors
    /// Returns [`InvalidModelProposalRevision`] when the value is zero.
    pub fn new(value: u64) -> Result<Self, InvalidModelProposalRevision> {
        if value == 0 {
            return Err(InvalidModelProposalRevision);
        }
        Ok(Self(value))
    }

    /// Returns the positive revision number.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl<'de> Deserialize<'de> for ModelProposalRevision {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Self::new(u64::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

/// Stable identity and revision supplied when a user accepts a specific suggestion.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModelProposalPin {
    /// Proposal identity.
    pub id: UserModelProposalId,
    /// Immutable proposal revision.
    pub revision: ModelProposalRevision,
}

/// Confidence disclosure for a proposal. No calibration is claimed before evaluation exists.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelProposalConfidence {
    /// The suggestion has not been evaluated on an authorized holdout set.
    Unevaluated,
}

/// Model-generated content that can be reviewed and accepted manually.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ModelProposalContent {
    /// A typed answer suggestion with a short, attributable basis.
    Suggested(ModelProposalAnswer),
    /// The model declined to suggest an answer.
    Abstained { reason: String },
}

/// A typed response and bounded evidence basis for one manual suggestion.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModelProposalAnswer {
    /// Selected response option.
    pub option: DecisionOptionId,
    /// Proposed response payload. Store admission restricts this consumer to safe choices.
    pub payload: DecisionResponsePayload,
    /// Short explanation grounded in the cited evidence, not hidden reasoning.
    pub basis: String,
    /// Evidence episodes cited by the generated basis.
    pub evidence: Vec<EvidenceEpisodeId>,
}

/// Durable review state for one proposal identity.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ModelProposalStatus {
    /// Available for explicit human review, subject to current pin validation.
    Proposed,
    /// A human accepted the exact proposed option and payload.
    Accepted { at: Timestamp },
    /// A human explicitly rejected the proposal.
    Rejected { at: Timestamp },
    /// Its captured review deadline passed.
    Expired { at: Timestamp },
    /// A relevant decision or model pin changed. Read-time invalidation is not persisted.
    Invalidated { reason: String, at: Timestamp },
    /// A newer explicit proposal superseded this one.
    Superseded {
        by: UserModelProposalId,
        at: Timestamp,
    },
}

/// Immutable provenance pins and review content for one model-generated proposal.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UserModelProposal {
    /// Stable proposal identity.
    pub id: UserModelProposalId,
    /// Proposal revision, currently one for each new identity.
    pub revision: ModelProposalRevision,
    /// Explicitly superseded proposal identity, when present.
    pub supersedes: Option<UserModelProposalId>,
    /// Runtime command used for provider generation.
    pub generation_command: CommandId,
    /// Decision and request revision used as generation input.
    pub decision: DecisionId,
    /// Pinned open decision revision.
    pub request_revision: DecisionRevision,
    /// User model and scope used for generation.
    pub model: UserModelId,
    /// Immutable model boundary.
    pub scope: ModelScope,
    /// Model aggregate state used for generation.
    pub model_state: ModelStateRevision,
    /// Active model revision used for generation.
    pub model_revision: UserModelRevisionId,
    /// Evidence high-water mark used for generation.
    pub evidence_cursor: EvidenceCursor,
    /// Source-set revision used for generation.
    pub source_set_revision: u64,
    /// Exact source boundary disclosed to the provider.
    pub sources: Vec<ModelSourceId>,
    /// Exact evidence boundary disclosed to the provider.
    pub evidence: Vec<EvidenceEpisodeId>,
    /// Provider run and attempt used for generation.
    pub generation_run: RunId,
    /// Provider attempt used for generation.
    pub generation_attempt: AttemptId,
    /// Actual configured route used for disclosure.
    pub route: String,
    /// Route configuration revision observed by Runtime.
    pub route_source: SourceRevision,
    /// Generation completion time.
    pub created_at: Timestamp,
    /// Captured review deadline, included in the durable command payload hash.
    pub expires_at: Timestamp,
    /// Current review lifecycle state.
    #[serde(default = "proposal_status_proposed")]
    pub status: ModelProposalStatus,
    /// Confidence disclosure, always Unevaluated until an accepted evaluation exists.
    pub confidence: ModelProposalConfidence,
    /// Answer suggestion or explicit abstention.
    pub content: ModelProposalContent,
}

/// Immutable generation inputs known before contacting a provider.
///
/// Store persists this key with the proposal event so Runtime can return a committed result before
/// dispatching a duplicate provider request. Changed command inputs remain a payload conflict.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModelProposalReplayKey {
    pub proposal_id: UserModelProposalId,
    pub proposal_command: CommandId,
    pub generation_command: CommandId,
    pub decision: DecisionId,
    pub project: ProjectId,
    pub request_revision: DecisionRevision,
    pub expected_proposal: Option<ModelProposalPin>,
    pub model: UserModelId,
    pub scope: ModelScope,
    pub model_state: ModelStateRevision,
    pub model_revision: UserModelRevisionId,
    pub evidence_cursor: EvidenceCursor,
    pub source_set_revision: u64,
    pub sources: Vec<ModelSourceId>,
    pub evidence: Vec<EvidenceEpisodeId>,
    pub generation_run: RunId,
    pub generation_attempt: AttemptId,
    pub route: String,
    pub route_source: SourceRevision,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
}

/// Inputs validated when Runtime creates a durable proposal record.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModelProposalInput {
    /// Stable proposal identity allocated before generation.
    pub id: UserModelProposalId,
    /// Immutable proposal revision.
    pub revision: ModelProposalRevision,
    /// Prior proposal explicitly superseded by this request.
    pub supersedes: Option<UserModelProposalId>,
    /// Runtime generation command identity.
    pub generation_command: CommandId,
    /// Decision request pins and model evidence provenance.
    pub decision: DecisionId,
    pub request_revision: DecisionRevision,
    pub model: UserModelId,
    pub scope: ModelScope,
    pub model_state: ModelStateRevision,
    pub model_revision: UserModelRevisionId,
    pub evidence_cursor: EvidenceCursor,
    pub source_set_revision: u64,
    pub sources: Vec<ModelSourceId>,
    pub evidence: Vec<EvidenceEpisodeId>,
    pub generation_run: RunId,
    pub generation_attempt: AttemptId,
    pub route: String,
    pub route_source: SourceRevision,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
    pub confidence: ModelProposalConfidence,
    pub content: ModelProposalContent,
}

impl UserModelProposal {
    /// Creates a bounded, structurally valid proposal while preserving all generation pins.
    ///
    /// # Errors
    /// Returns an error for empty/oversized text, duplicate or excessive pins, or evidence citations
    /// that are not part of the disclosed evidence boundary.
    pub fn new(input: ModelProposalInput) -> Result<Self, UserModelValueError> {
        validate_text(&input.route, 128, false)?;
        if input.sources.is_empty()
            || input.sources.len() > MAX_PROPOSAL_SOURCES
            || has_duplicates(&input.sources)
            || input.evidence.is_empty()
            || input.evidence.len() > MAX_PROPOSAL_EVIDENCE
            || has_duplicates(&input.evidence)
        {
            return Err(UserModelValueError::InvalidCollection);
        }
        if let ModelProposalContent::Suggested(answer) = &input.content {
            validate_text(&answer.basis, MAX_PROPOSAL_BASIS_BYTES, false)?;
            if answer.evidence.is_empty()
                || answer.evidence.len() > MAX_PROPOSAL_EVIDENCE
                || has_duplicates(&answer.evidence)
                || answer
                    .evidence
                    .iter()
                    .any(|episode| !input.evidence.contains(episode))
            {
                return Err(UserModelValueError::InvalidCollection);
            }
        } else if let ModelProposalContent::Abstained { reason } = &input.content {
            validate_text(reason, MAX_PROPOSAL_BASIS_BYTES, false)?;
        }
        let value = Self {
            id: input.id,
            revision: input.revision,
            supersedes: input.supersedes,
            generation_command: input.generation_command,
            decision: input.decision,
            request_revision: input.request_revision,
            model: input.model,
            scope: input.scope,
            model_state: input.model_state,
            model_revision: input.model_revision,
            evidence_cursor: input.evidence_cursor,
            source_set_revision: input.source_set_revision,
            sources: input.sources,
            evidence: input.evidence,
            generation_run: input.generation_run,
            generation_attempt: input.generation_attempt,
            route: input.route,
            route_source: input.route_source,
            created_at: input.created_at,
            expires_at: input.expires_at,
            status: ModelProposalStatus::Proposed,
            confidence: input.confidence,
            content: input.content,
        };
        validate_serialized_size(&value, MAX_MODEL_BYTES)?;
        Ok(value)
    }

    /// Returns the identity and revision used to accept this exact proposal.
    #[must_use]
    pub const fn pin(&self) -> ModelProposalPin {
        ModelProposalPin {
            id: self.id,
            revision: self.revision,
        }
    }
}

fn proposal_status_proposed() -> ModelProposalStatus {
    ModelProposalStatus::Proposed
}

impl LearningControls {
    /// Creates the two explicit controls. No self-answer control exists in this value.
    #[must_use]
    pub const fn new(learn_enabled: bool, use_enabled: bool) -> Self {
        Self {
            learn_enabled,
            use_enabled,
        }
    }
    /// Returns whether learning is enabled.
    #[must_use]
    pub const fn learn_enabled(self) -> bool {
        self.learn_enabled
    }
    /// Returns whether model use is enabled.
    #[must_use]
    pub const fn use_enabled(self) -> bool {
        self.use_enabled
    }
}
