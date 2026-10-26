use super::{
    Actor, Deserialize, EventId, EvidenceEpisodeId, MAX_EPISODE_BYTES, MAX_EPISODE_TEXT_BYTES,
    MAX_OPTION_BYTES, MAX_OPTIONS, ModelScope, ModelSourceId, Serialize, SourceRevision, Timestamp,
    UserModelValueError, fmt, validate_serialized_size, validate_text,
};

/// Provenance classification for a recorded evidence episode.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum EvidenceTrust {
    /// Explicitly stated by the user.
    ExplicitUser,
    /// A choice or correction directly observed from the user.
    ObservedUserChoice,
    /// Imported with attribution by a later validated import seam.
    ImportedAttributed,
    /// Inferred by an agent rather than asserted by the user.
    AgentInference,
}

/// Constructor fields for a bounded evidence episode.
#[derive(Clone, Eq, PartialEq)]
pub struct EvidenceEpisodeInput {
    /// New opaque episode identity.
    pub id: EvidenceEpisodeId,
    /// Pinned source identity.
    pub source: ModelSourceId,
    /// Immutable source path/hash revision.
    pub source_revision: SourceRevision,
    /// Optional originating event identity.
    pub origin_event: Option<EventId>,
    /// Stable source-local deduplication key.
    pub dedup_key: String,
    /// Model scope for this evidence.
    pub scope: ModelScope,
    /// Actor associated with the claimed trust.
    pub actor: Actor,
    /// Evidence provenance class.
    pub trust: EvidenceTrust,
    /// Situation that elicited the choice.
    pub situation: String,
    /// Bounded alternatives, if any.
    pub options: Vec<String>,
    /// User choice or correction.
    pub selection_or_correction: String,
    /// Optional rationale.
    pub rationale: Option<String>,
    /// Optional earlier episode superseded by this one.
    pub supersedes: Option<EvidenceEpisodeId>,
    /// Optional time of the observed choice.
    pub occurred_at: Option<Timestamp>,
    /// Time this episode was recorded.
    pub recorded_at: Timestamp,
}

/// A bounded, provenance-linked record of one user choice or correction.
#[derive(Clone, Eq, PartialEq, Serialize)]
pub struct EvidenceEpisode {
    id: EvidenceEpisodeId,
    source: ModelSourceId,
    source_revision: SourceRevision,
    origin_event: Option<EventId>,
    dedup_key: String,
    scope: ModelScope,
    actor: Actor,
    trust: EvidenceTrust,
    situation: String,
    options: Vec<String>,
    selection_or_correction: String,
    rationale: Option<String>,
    supersedes: Option<EvidenceEpisodeId>,
    occurred_at: Option<Timestamp>,
    recorded_at: Timestamp,
}

impl EvidenceEpisode {
    /// Validates and creates an evidence episode.
    ///
    /// # Errors
    /// Returns an error for invalid bounds, a self-supersession, unsupported imported trust, or incompatible actor/trust.
    pub fn new(input: EvidenceEpisodeInput) -> Result<Self, UserModelValueError> {
        Self::new_with_import(input, false)
    }

    /// Creates an imported episode attributed to the import record, not to the adopting owner.
    ///
    /// The adopting user's action is recorded separately by the Store command event.
    ///
    /// # Errors
    /// Returns an error unless the episode uses `System` as its recording actor and
    /// `ImportedAttributed` as its trust, or when any normal episode validation fails.
    pub fn new_imported_attributed(
        input: EvidenceEpisodeInput,
    ) -> Result<Self, UserModelValueError> {
        if input.actor != Actor::System || input.trust != EvidenceTrust::ImportedAttributed {
            return Err(UserModelValueError::InvalidTrust);
        }
        Self::new_with_import(input, true)
    }

    fn new_with_import(
        input: EvidenceEpisodeInput,
        allow_imported: bool,
    ) -> Result<Self, UserModelValueError> {
        if input.actor == Actor::User && input.trust == EvidenceTrust::AgentInference
            || input.actor != Actor::User
                && matches!(
                    input.trust,
                    EvidenceTrust::ExplicitUser | EvidenceTrust::ObservedUserChoice
                )
            || (input.trust == EvidenceTrust::ImportedAttributed && !allow_imported)
        {
            return Err(UserModelValueError::InvalidTrust);
        }
        if input.supersedes == Some(input.id) {
            return Err(UserModelValueError::InvalidLineage);
        }
        validate_text(&input.dedup_key, 128, false)?;
        validate_text(&input.situation, MAX_EPISODE_TEXT_BYTES, false)?;
        validate_text(
            &input.selection_or_correction,
            MAX_EPISODE_TEXT_BYTES,
            false,
        )?;
        if input.options.len() > MAX_OPTIONS {
            return Err(UserModelValueError::InvalidCollection);
        }
        for option in &input.options {
            validate_text(option, MAX_OPTION_BYTES, false)?;
        }
        if let Some(rationale) = &input.rationale {
            validate_text(rationale, MAX_EPISODE_TEXT_BYTES, true)?;
        }
        let value = Self {
            id: input.id,
            source: input.source,
            source_revision: input.source_revision,
            origin_event: input.origin_event,
            dedup_key: input.dedup_key,
            scope: input.scope,
            actor: input.actor,
            trust: input.trust,
            situation: input.situation,
            options: input.options,
            selection_or_correction: input.selection_or_correction,
            rationale: input.rationale,
            supersedes: input.supersedes,
            occurred_at: input.occurred_at,
            recorded_at: input.recorded_at,
        };
        validate_serialized_size(&value, MAX_EPISODE_BYTES)?;
        Ok(value)
    }

    /// Returns the episode ID.
    #[must_use]
    pub const fn id(&self) -> EvidenceEpisodeId {
        self.id
    }
    /// Returns the source ID.
    #[must_use]
    pub const fn source(&self) -> ModelSourceId {
        self.source
    }
    /// Returns the immutable source revision.
    #[must_use]
    pub const fn source_revision(&self) -> &SourceRevision {
        &self.source_revision
    }
    /// Returns the optional originating event.
    #[must_use]
    pub const fn origin_event(&self) -> Option<EventId> {
        self.origin_event
    }
    /// Returns the scope.
    #[must_use]
    pub const fn scope(&self) -> &ModelScope {
        &self.scope
    }
    /// Returns the actor.
    #[must_use]
    pub const fn actor(&self) -> Actor {
        self.actor
    }
    /// Returns the trust classification.
    #[must_use]
    pub const fn trust(&self) -> EvidenceTrust {
        self.trust
    }
    /// Returns the recorded timestamp.
    #[must_use]
    pub const fn recorded_at(&self) -> Timestamp {
        self.recorded_at
    }
    /// Returns the source-local deduplication key.
    #[must_use]
    pub fn dedup_key(&self) -> &str {
        &self.dedup_key
    }
    /// Returns the recorded situation.
    #[must_use]
    pub fn situation(&self) -> &str {
        &self.situation
    }
    /// Returns the available options.
    #[must_use]
    pub fn options(&self) -> &[String] {
        &self.options
    }
    /// Returns the user's selection or correction.
    #[must_use]
    pub fn selection_or_correction(&self) -> &str {
        &self.selection_or_correction
    }
    /// Returns the optional rationale.
    #[must_use]
    pub fn rationale(&self) -> Option<&str> {
        self.rationale.as_deref()
    }
    /// Returns the optional superseded episode.
    #[must_use]
    pub const fn supersedes(&self) -> Option<EvidenceEpisodeId> {
        self.supersedes
    }
    /// Returns the optional observed timestamp.
    #[must_use]
    pub const fn occurred_at(&self) -> Option<Timestamp> {
        self.occurred_at
    }
}

impl fmt::Debug for EvidenceEpisode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EvidenceEpisode")
            .field("id", &self.id)
            .field("source", &self.source)
            .field("scope", &self.scope)
            .field("actor", &self.actor)
            .field("trust", &self.trust)
            .field("content", &"[REDACTED]")
            .field("recorded_at", &self.recorded_at)
            .finish_non_exhaustive()
    }
}

impl<'de> Deserialize<'de> for EvidenceEpisode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Repr {
            id: EvidenceEpisodeId,
            source: ModelSourceId,
            source_revision: SourceRevision,
            origin_event: Option<EventId>,
            dedup_key: String,
            scope: ModelScope,
            actor: Actor,
            trust: EvidenceTrust,
            situation: String,
            options: Vec<String>,
            selection_or_correction: String,
            rationale: Option<String>,
            supersedes: Option<EvidenceEpisodeId>,
            occurred_at: Option<Timestamp>,
            recorded_at: Timestamp,
        }
        let value = Repr::deserialize(deserializer)?;
        let input = EvidenceEpisodeInput {
            id: value.id,
            source: value.source,
            source_revision: value.source_revision,
            origin_event: value.origin_event,
            dedup_key: value.dedup_key,
            scope: value.scope,
            actor: value.actor,
            trust: value.trust,
            situation: value.situation,
            options: value.options,
            selection_or_correction: value.selection_or_correction,
            rationale: value.rationale,
            supersedes: value.supersedes,
            occurred_at: value.occurred_at,
            recorded_at: value.recorded_at,
        };
        if input.trust == EvidenceTrust::ImportedAttributed {
            Self::new_imported_attributed(input)
        } else {
            Self::new(input)
        }
        .map_err(serde::de::Error::custom)
    }
}
