use super::{
    AttemptId, BTreeSet, Deserialize, EvidenceEpisodeId, MAX_BELIEF_TEXT_BYTES, MAX_BELIEFS,
    MAX_CONDITION_BYTES, MAX_EVIDENCE_REFS, MAX_MODEL_BYTES, ModelScope, RunId,
    SUPPORTED_COUNTING_REVISION, SUPPORTED_SCHEMA_VERSION, Serialize, Timestamp, UserModelId,
    UserModelRevisionId, UserModelValueError, fmt, has_duplicates, validate_serialized_size,
    validate_text,
};

/// The five fixed dimensions of the model.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub enum ModelDimension {
    /// Relative priorities.
    Priorities,
    /// Tradeoffs between goals.
    Tradeoffs,
    /// Risk posture.
    Risk,
    /// Aesthetic and interaction taste.
    Taste,
    /// Communication preferences.
    Communication,
}

const ALL_DIMENSIONS: [ModelDimension; 5] = [
    ModelDimension::Priorities,
    ModelDimension::Tradeoffs,
    ModelDimension::Risk,
    ModelDimension::Taste,
    ModelDimension::Communication,
];

/// Evidence support status for a conditional belief.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum BeliefUncertainty {
    /// Explicitly supported by one or more episodes.
    Supported,
    /// Tentative but still linked to supporting evidence.
    Tentative,
}

/// Constructor fields for one conditional belief.
#[derive(Clone, Eq, PartialEq)]
pub struct ConditionalBeliefInput {
    /// Dimension represented.
    pub dimension: ModelDimension,
    /// Condition under which the belief applies.
    pub condition: String,
    /// Belief text.
    pub belief: String,
    /// Supporting evidence IDs.
    pub supporting: Vec<EvidenceEpisodeId>,
    /// Counterexample evidence IDs.
    pub counterexamples: Vec<EvidenceEpisodeId>,
    /// Support uncertainty.
    pub uncertainty: BeliefUncertainty,
}

/// A validated conditional statement linked to evidence.
#[derive(Clone, Eq, PartialEq, Serialize)]
pub struct ConditionalBelief {
    dimension: ModelDimension,
    condition: String,
    belief: String,
    supporting: Vec<EvidenceEpisodeId>,
    counterexamples: Vec<EvidenceEpisodeId>,
    uncertainty: BeliefUncertainty,
}

impl ConditionalBelief {
    /// Validates and creates one conditional belief.
    ///
    /// # Errors
    /// Returns an error for empty/oversized text, excessive references, duplicate references, or missing support.
    pub fn new(input: ConditionalBeliefInput) -> Result<Self, UserModelValueError> {
        validate_text(&input.condition, MAX_CONDITION_BYTES, false)?;
        validate_text(&input.belief, MAX_BELIEF_TEXT_BYTES, false)?;
        if input.supporting.is_empty()
            || input.supporting.len() > MAX_EVIDENCE_REFS
            || input.counterexamples.len() > MAX_EVIDENCE_REFS
            || has_duplicates(&input.supporting)
            || has_duplicates(&input.counterexamples)
            || input
                .supporting
                .iter()
                .any(|id| input.counterexamples.contains(id))
        {
            return Err(UserModelValueError::InvalidCollection);
        }
        Ok(Self {
            dimension: input.dimension,
            condition: input.condition,
            belief: input.belief,
            supporting: input.supporting,
            counterexamples: input.counterexamples,
            uncertainty: input.uncertainty,
        })
    }

    /// Returns the represented dimension.
    #[must_use]
    pub const fn dimension(&self) -> ModelDimension {
        self.dimension
    }
    /// Returns the uncertainty classification.
    #[must_use]
    pub const fn uncertainty(&self) -> BeliefUncertainty {
        self.uncertainty
    }
    /// Returns the condition text.
    #[must_use]
    pub fn condition(&self) -> &str {
        &self.condition
    }
    /// Returns the belief text.
    #[must_use]
    pub fn belief(&self) -> &str {
        &self.belief
    }
    /// Returns supporting evidence IDs.
    #[must_use]
    pub fn supporting(&self) -> &[EvidenceEpisodeId] {
        &self.supporting
    }
    /// Returns counterexample evidence IDs.
    #[must_use]
    pub fn counterexamples(&self) -> &[EvidenceEpisodeId] {
        &self.counterexamples
    }
}

impl fmt::Debug for ConditionalBelief {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ConditionalBelief")
            .field("dimension", &self.dimension)
            .field("condition", &"[REDACTED]")
            .field("belief", &"[REDACTED]")
            .field("support_count", &self.supporting.len())
            .field("counterexample_count", &self.counterexamples.len())
            .field("uncertainty", &self.uncertainty)
            .finish()
    }
}

impl<'de> Deserialize<'de> for ConditionalBelief {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Repr {
            dimension: ModelDimension,
            condition: String,
            belief: String,
            supporting: Vec<EvidenceEpisodeId>,
            counterexamples: Vec<EvidenceEpisodeId>,
            uncertainty: BeliefUncertainty,
        }
        let value = Repr::deserialize(deserializer)?;
        Self::new(ConditionalBeliefInput {
            dimension: value.dimension,
            condition: value.condition,
            belief: value.belief,
            supporting: value.supporting,
            counterexamples: value.counterexamples,
            uncertainty: value.uncertainty,
        })
        .map_err(serde::de::Error::custom)
    }
}

/// A positive model revision number.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct ModelRevision(u64);

impl ModelRevision {
    /// Creates a positive model revision.
    ///
    /// # Errors
    /// Returns [`UserModelValueError::InvalidRevision`] for zero.
    pub fn new(value: u64) -> Result<Self, UserModelValueError> {
        if value == 0 {
            Err(UserModelValueError::InvalidRevision)
        } else {
            Ok(Self(value))
        }
    }
    /// Returns the revision number.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl<'de> Deserialize<'de> for ModelRevision {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Self::new(u64::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

macro_rules! checked_counter {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(
            Clone,
            Copy,
            Debug,
            Default,
            Eq,
            Hash,
            Ord,
            PartialEq,
            PartialOrd,
            Serialize,
            Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(u64);
        impl $name {
            /// Creates a counter from its persisted value.
            #[must_use]
            pub const fn new(value: u64) -> Self {
                Self(value)
            }
            /// Returns the counter value.
            #[must_use]
            pub const fn get(self) -> u64 {
                self.0
            }
            /// Returns the next counter, or `None` on overflow.
            #[must_use]
            pub fn next(self) -> Option<Self> {
                self.0.checked_add(1).map(Self)
            }
        }
    };
}

checked_counter!(
    ModelStateRevision,
    "Monotonic state revision for user-model mutations."
);
checked_counter!(EvidenceCursor, "Monotonic evidence-ingestion cursor.");

/// An immutable candidate model revision.
#[derive(Clone, Eq, PartialEq)]
pub struct UserModelRevisionInput {
    /// Model aggregate identity.
    pub model: UserModelId,
    /// Revision identity.
    pub id: UserModelRevisionId,
    /// Positive revision number.
    pub revision: ModelRevision,
    /// Optional preceding revision identity.
    pub previous: Option<UserModelRevisionId>,
    /// Model scope.
    pub scope: ModelScope,
    /// State revision observed by the generator.
    pub expected_state: ModelStateRevision,
    /// Evidence cursor observed by the generator.
    pub evidence_cursor: EvidenceCursor,
    /// Learning-policy revision pin.
    pub policy_revision: u64,
    /// Conditional beliefs in this revision.
    pub beliefs: Vec<ConditionalBelief>,
    /// Dimensions explicitly marked insufficient.
    pub insufficient_dimensions: Vec<ModelDimension>,
    /// Run that generated the candidate.
    pub generation_run: RunId,
    /// Attempt that generated the candidate.
    pub generation_attempt: AttemptId,
    /// Supported schema version.
    pub schema_version: u32,
    /// Supported counting revision.
    pub counting_revision: u32,
    /// Candidate commit timestamp.
    pub committed_at: Timestamp,
}

/// A validated, size-bounded complete model revision.
#[derive(Clone, Eq, PartialEq, Serialize)]
pub struct UserModelRevision {
    model: UserModelId,
    id: UserModelRevisionId,
    revision: ModelRevision,
    previous: Option<UserModelRevisionId>,
    scope: ModelScope,
    expected_state: ModelStateRevision,
    evidence_cursor: EvidenceCursor,
    policy_revision: u64,
    beliefs: Vec<ConditionalBelief>,
    insufficient_dimensions: Vec<ModelDimension>,
    generation_run: RunId,
    generation_attempt: AttemptId,
    schema_version: u32,
    counting_revision: u32,
    committed_at: Timestamp,
}

impl UserModelRevision {
    /// Validates provenance, exact dimension coverage, version pins, and aggregate size.
    ///
    /// # Errors
    /// Returns an error for unsupported versions, malformed dimensions, duplicates, or a serialized value over 16 KiB.
    pub fn new(input: UserModelRevisionInput) -> Result<Self, UserModelValueError> {
        if input.schema_version != SUPPORTED_SCHEMA_VERSION
            || input.counting_revision != SUPPORTED_COUNTING_REVISION
        {
            return Err(UserModelValueError::UnsupportedRevision);
        }
        if input.previous == Some(input.id) {
            return Err(UserModelValueError::InvalidLineage);
        }
        if input.beliefs.len() > MAX_BELIEFS
            || input.insufficient_dimensions.len() > ALL_DIMENSIONS.len()
        {
            return Err(UserModelValueError::InvalidCollection);
        }
        let mut represented = BTreeSet::new();
        for belief in &input.beliefs {
            represented.insert(belief.dimension);
        }
        let mut insufficient = BTreeSet::new();
        for dimension in &input.insufficient_dimensions {
            if !insufficient.insert(*dimension) || represented.contains(dimension) {
                return Err(UserModelValueError::InvalidDimensions);
            }
            represented.insert(*dimension);
        }
        if represented.len() != ALL_DIMENSIONS.len()
            || ALL_DIMENSIONS
                .iter()
                .any(|dimension| !represented.contains(dimension))
        {
            return Err(UserModelValueError::InvalidDimensions);
        }
        let value = Self {
            model: input.model,
            id: input.id,
            revision: input.revision,
            previous: input.previous,
            scope: input.scope,
            expected_state: input.expected_state,
            evidence_cursor: input.evidence_cursor,
            policy_revision: input.policy_revision,
            beliefs: input.beliefs,
            insufficient_dimensions: input.insufficient_dimensions,
            generation_run: input.generation_run,
            generation_attempt: input.generation_attempt,
            schema_version: input.schema_version,
            counting_revision: input.counting_revision,
            committed_at: input.committed_at,
        };
        validate_serialized_size(&value, MAX_MODEL_BYTES)?;
        Ok(value)
    }

    /// Returns the model identity.
    #[must_use]
    pub const fn model(&self) -> UserModelId {
        self.model
    }
    /// Returns the revision identity.
    #[must_use]
    pub const fn id(&self) -> UserModelRevisionId {
        self.id
    }
    /// Returns the positive revision number.
    #[must_use]
    pub const fn revision(&self) -> ModelRevision {
        self.revision
    }
    /// Returns the prior revision identity.
    #[must_use]
    pub const fn previous(&self) -> Option<UserModelRevisionId> {
        self.previous
    }
    /// Returns the model scope.
    #[must_use]
    pub const fn scope(&self) -> &ModelScope {
        &self.scope
    }
    /// Returns the observed state revision.
    #[must_use]
    pub const fn expected_state(&self) -> ModelStateRevision {
        self.expected_state
    }
    /// Returns the observed evidence cursor.
    #[must_use]
    pub const fn evidence_cursor(&self) -> EvidenceCursor {
        self.evidence_cursor
    }
    /// Returns the conditional beliefs.
    #[must_use]
    pub fn beliefs(&self) -> &[ConditionalBelief] {
        &self.beliefs
    }
    /// Returns dimensions explicitly marked insufficient.
    #[must_use]
    pub fn insufficient_dimensions(&self) -> &[ModelDimension] {
        &self.insufficient_dimensions
    }
    /// Returns the pinned learning policy revision.
    #[must_use]
    pub const fn policy_revision(&self) -> u64 {
        self.policy_revision
    }
    /// Returns the generating run.
    #[must_use]
    pub const fn generation_run(&self) -> RunId {
        self.generation_run
    }
    /// Returns the generating attempt.
    #[must_use]
    pub const fn generation_attempt(&self) -> AttemptId {
        self.generation_attempt
    }
    /// Returns the model schema version.
    #[must_use]
    pub const fn schema_version(&self) -> u32 {
        self.schema_version
    }
    /// Returns the evidence-counting revision.
    #[must_use]
    pub const fn counting_revision(&self) -> u32 {
        self.counting_revision
    }
    /// Returns the commit timestamp.
    #[must_use]
    pub const fn committed_at(&self) -> Timestamp {
        self.committed_at
    }
}

impl fmt::Debug for UserModelRevision {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UserModelRevision")
            .field("model", &self.model)
            .field("id", &self.id)
            .field("revision", &self.revision)
            .field("scope", &self.scope)
            .field("belief_count", &self.beliefs.len())
            .field("insufficient_dimensions", &self.insufficient_dimensions)
            .field("content", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl<'de> Deserialize<'de> for UserModelRevision {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Repr {
            model: UserModelId,
            id: UserModelRevisionId,
            revision: ModelRevision,
            previous: Option<UserModelRevisionId>,
            scope: ModelScope,
            expected_state: ModelStateRevision,
            evidence_cursor: EvidenceCursor,
            policy_revision: u64,
            beliefs: Vec<ConditionalBelief>,
            insufficient_dimensions: Vec<ModelDimension>,
            generation_run: RunId,
            generation_attempt: AttemptId,
            schema_version: u32,
            counting_revision: u32,
            committed_at: Timestamp,
        }
        let value = Repr::deserialize(deserializer)?;
        Self::new(UserModelRevisionInput {
            model: value.model,
            id: value.id,
            revision: value.revision,
            previous: value.previous,
            scope: value.scope,
            expected_state: value.expected_state,
            evidence_cursor: value.evidence_cursor,
            policy_revision: value.policy_revision,
            beliefs: value.beliefs,
            insufficient_dimensions: value.insufficient_dimensions,
            generation_run: value.generation_run,
            generation_attempt: value.generation_attempt,
            schema_version: value.schema_version,
            counting_revision: value.counting_revision,
            committed_at: value.committed_at,
        })
        .map_err(serde::de::Error::custom)
    }
}
