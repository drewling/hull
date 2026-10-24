//! Validated Core values for the owner-controlled user model.
//!
//! This module contains value validation only. Persistence, source authorization,
//! provenance verification, and provider disclosure belong to later Store/Runtime seams.

use crate::{
    Actor, AttemptId, CommandId, DecisionId, DecisionOptionId, DecisionResponsePayload,
    DecisionRevision, EventId, EvidenceEpisodeId, ModelSourceId, ProjectId, RunId, SourceRevision,
    Timestamp, UserModelId, UserModelProposalId, UserModelRevisionId,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fmt};

const MAX_EPISODE_BYTES: usize = 64 * 1024;
const MAX_MODEL_BYTES: usize = 16 * 1024;
const MAX_DISCLOSURE_ROUTES: usize = 16;
const MAX_ROUTE_ID_BYTES: usize = 128;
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

/// Learning and use permission for one local source.
#[derive(Clone, Eq, PartialEq, Serialize)]
pub struct SourcePermissions {
    learn: bool,
    use_for_model: bool,
    disclose_to: Vec<String>,
}

impl SourcePermissions {
    /// Creates permissions with sorted, unique, bounded configured route IDs.
    ///
    /// # Errors
    /// Returns an error for empty/oversized IDs, unsorted or duplicate routes, or more than 16 routes.
    pub fn new(
        learn: bool,
        use_for_model: bool,
        disclose_to: Vec<String>,
    ) -> Result<Self, UserModelValueError> {
        if disclose_to.len() > MAX_DISCLOSURE_ROUTES
            || disclose_to
                .iter()
                .any(|route| route.is_empty() || route.len() > MAX_ROUTE_ID_BYTES)
            || disclose_to.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(UserModelValueError::InvalidCollection);
        }
        Ok(Self {
            learn,
            use_for_model,
            disclose_to,
        })
    }

    /// Returns whether learning from this source is enabled.
    #[must_use]
    pub const fn learn(&self) -> bool {
        self.learn
    }

    /// Returns whether this source may be used for the model.
    #[must_use]
    pub const fn use_for_model(&self) -> bool {
        self.use_for_model
    }

    /// Returns configured route identities, never credentials.
    #[must_use]
    pub fn disclose_to(&self) -> &[String] {
        &self.disclose_to
    }
}

impl fmt::Debug for SourcePermissions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SourcePermissions")
            .field("learn", &self.learn)
            .field("use_for_model", &self.use_for_model)
            .field("disclose_to", &"[REDACTED]")
            .finish()
    }
}

impl<'de> Deserialize<'de> for SourcePermissions {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Repr {
            learn: bool,
            use_for_model: bool,
            disclose_to: Vec<String>,
        }
        let repr = Repr::deserialize(deserializer)?;
        Self::new(repr.learn, repr.use_for_model, repr.disclose_to)
            .map_err(serde::de::Error::custom)
    }
}

/// Lifecycle state for a local model source.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum SourceStatus {
    /// Source is available subject to its permissions.
    Active,
    /// Source was removed and must no longer contribute new evidence.
    Removed,
}

/// A pinned local source revision and its model permissions.
#[derive(Clone, Eq, PartialEq, Serialize)]
pub struct ModelSource {
    id: ModelSourceId,
    scope: ModelScope,
    revision: SourceRevision,
    parser_version: String,
    permissions: SourcePermissions,
    status: SourceStatus,
    recorded_at: Timestamp,
}

impl ModelSource {
    /// Creates a source pin after validating its parser version.
    ///
    /// # Errors
    /// Returns an error when `parser_version` is empty or longer than 128 UTF-8 bytes.
    pub fn new(
        id: ModelSourceId,
        scope: ModelScope,
        revision: SourceRevision,
        parser_version: String,
        permissions: SourcePermissions,
        status: SourceStatus,
        recorded_at: Timestamp,
    ) -> Result<Self, UserModelValueError> {
        validate_text(&parser_version, 128, false)?;
        Ok(Self {
            id,
            scope,
            revision,
            parser_version,
            permissions,
            status,
            recorded_at,
        })
    }

    /// Returns the source identity.
    #[must_use]
    pub const fn id(&self) -> ModelSourceId {
        self.id
    }
    /// Returns the source scope.
    #[must_use]
    pub const fn scope(&self) -> &ModelScope {
        &self.scope
    }
    /// Returns the pinned path and content hash.
    #[must_use]
    pub const fn revision(&self) -> &SourceRevision {
        &self.revision
    }
    /// Returns the parser version pin.
    #[must_use]
    pub fn parser_version(&self) -> &str {
        &self.parser_version
    }
    /// Returns source permissions.
    #[must_use]
    pub const fn permissions(&self) -> &SourcePermissions {
        &self.permissions
    }
    /// Returns the lifecycle status.
    #[must_use]
    pub const fn status(&self) -> SourceStatus {
        self.status
    }
    /// Returns the source registration/update timestamp.
    #[must_use]
    pub const fn recorded_at(&self) -> Timestamp {
        self.recorded_at
    }
}

impl fmt::Debug for ModelSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ModelSource")
            .field("id", &self.id)
            .field("scope", &self.scope)
            .field("revision", &"[REDACTED]")
            .field("parser_version", &"[REDACTED]")
            .field("permissions", &self.permissions)
            .field("status", &self.status)
            .field("recorded_at", &self.recorded_at)
            .finish()
    }
}

impl<'de> Deserialize<'de> for ModelSource {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Repr {
            id: ModelSourceId,
            scope: ModelScope,
            revision: SourceRevision,
            parser_version: String,
            permissions: SourcePermissions,
            status: SourceStatus,
            recorded_at: Timestamp,
        }
        let value = Repr::deserialize(deserializer)?;
        Self::new(
            value.id,
            value.scope,
            value.revision,
            value.parser_version,
            value.permissions,
            value.status,
            value.recorded_at,
        )
        .map_err(serde::de::Error::custom)
    }
}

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
        SourcePermissions::new(true, true, vec!["route-a".to_owned()]).unwrap()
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
    fn source_permissions_require_sorted_unique_bounded_route_ids() {
        assert!(SourcePermissions::new(true, true, vec!["z".to_owned(), "a".to_owned()]).is_err());
        assert!(SourcePermissions::new(true, true, vec!["a".to_owned(), "a".to_owned()]).is_err());
        assert!(SourcePermissions::new(true, true, vec![String::new()]).is_err());
        assert!(SourcePermissions::new(true, true, vec!["x".repeat(129)]).is_err());
        assert!(SourcePermissions::new(true, true, vec!["x".repeat(128)]).is_ok());
        let sixteen = (0..16).map(|i| format!("route-{i:02}")).collect();
        assert!(SourcePermissions::new(true, true, sixteen).is_ok());
        let seventeen = (0..17).map(|i| format!("route-{i:02}")).collect();
        assert!(SourcePermissions::new(true, true, seventeen).is_err());

        let mut encoded = serde_json::to_value(permissions()).unwrap();
        encoded["disclose_to"] = serde_json::json!(["route-z", "route-a"]);
        assert!(serde_json::from_value::<SourcePermissions>(encoded).is_err());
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
