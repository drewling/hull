use hull_core::{
    Actor, AggregateId, AttemptState, CommandId, DomainEvent, EventCursor, EventEnvelope,
    EvidenceCursor, EvidenceEpisode, EvidenceEpisodeId, EvidenceTrust, JournalScope,
    LearningControls, ModelScope, ModelSource, ModelSourceId, ModelStateRevision, OwnerFence,
    SourceStatus, UserModelChange, UserModelEvent, UserModelId, UserModelProposal,
    UserModelRevision,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};

const MIN_PAGE_LIMIT: usize = 1;
const MAX_PAGE_LIMIT: usize = 100;
const MIN_EVIDENCE_PAGE_BYTES: usize = 1;
const MAX_EVIDENCE_PAGE_BYTES: usize = 1024 * 1024;
const IMPORTED_DECISION_PARSER_VERSION: &str = "decision-jsonl-v1";

const USER_MODEL_SCHEMA_VERSION: i64 = 18;

/// Adds the owner/project-scoped user-model persistence tables after the A1 journal migration.
///
/// # Errors
/// Returns an error if the database is older than the global-journal schema or migration fails.
pub(super) fn migrate(connection: &mut Connection) -> Result<(), super::StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version >= USER_MODEL_SCHEMA_VERSION {
        return Ok(());
    }
    if version != USER_MODEL_SCHEMA_VERSION - 1 {
        return Err(super::StoreError::MalformedRecord);
    }

    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(
        r#"CREATE TABLE user_model_aggregates(
               model_id TEXT PRIMARY KEY,
               scope_json TEXT NOT NULL,
               project_id TEXT REFERENCES projects(id),
               state_revision INTEGER NOT NULL CHECK(state_revision>=0),
               evidence_cursor INTEGER NOT NULL CHECK(evidence_cursor>=0),
               source_set_revision INTEGER NOT NULL CHECK(source_set_revision>=0),
               controls_json TEXT NOT NULL,
               active_revision_id TEXT,
               last_actor_json TEXT,
               CHECK(
                   (project_id IS NULL AND json(scope_json)='"OwnerGlobal"')
                   OR
                   (project_id IS NOT NULL
                       AND json_type(scope_json,'$.Project')='text'
                       AND json_extract(scope_json,'$.Project')=project_id)
               )
           );
           CREATE TABLE user_model_sources(
               model_id TEXT NOT NULL REFERENCES user_model_aggregates(model_id),
               source_id TEXT NOT NULL,
               registered_revision INTEGER NOT NULL CHECK(registered_revision>0),
               source_json TEXT NOT NULL,
               PRIMARY KEY(model_id,source_id)
           );
           CREATE INDEX user_model_sources_by_registration
               ON user_model_sources(model_id,registered_revision,source_id);
           CREATE TABLE user_model_episodes(
               model_id TEXT NOT NULL REFERENCES user_model_aggregates(model_id),
               evidence_cursor INTEGER NOT NULL CHECK(evidence_cursor>0),
               episode_id TEXT NOT NULL,
               source_id TEXT NOT NULL,
               dedup_key TEXT NOT NULL,
               episode_json TEXT NOT NULL,
               PRIMARY KEY(model_id,evidence_cursor),
               UNIQUE(model_id,episode_id),
               UNIQUE(model_id,source_id,dedup_key),
               FOREIGN KEY(model_id,source_id)
                   REFERENCES user_model_sources(model_id,source_id)
           );
           CREATE TABLE user_model_revisions(
               model_id TEXT NOT NULL REFERENCES user_model_aggregates(model_id),
               revision_id TEXT NOT NULL UNIQUE,
               revision_number INTEGER NOT NULL CHECK(revision_number>0),
               previous_revision_id TEXT,
               revision_json TEXT NOT NULL,
               PRIMARY KEY(model_id,revision_id),
               UNIQUE(model_id,revision_number)
           );"#,
    )?;
    transaction.pragma_update(None, "user_version", USER_MODEL_SCHEMA_VERSION)?;
    transaction.commit()?;
    Ok(())
}

/// Coherent current metadata and the active model revision for one owner/model scope.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UserModelSnapshot {
    /// Model identity.
    pub model: UserModelId,
    /// Immutable owner-global or project boundary.
    pub scope: ModelScope,
    /// Compare-and-swap token for model/control/source-set mutations.
    pub state_revision: ModelStateRevision,
    /// Highest committed evidence sequence for this model.
    pub evidence_cursor: EvidenceCursor,
    /// Descriptive registration/removal generation for source paging.
    pub source_set_revision: u64,
    /// Explicit learn/use permissions, false when no state has been initialized.
    pub controls: LearningControls,
    /// Current usable revision, if one is active.
    pub active_revision: Option<UserModelRevision>,
    /// Actor who committed the latest state-changing operation.
    pub last_actor: Option<Actor>,
    /// Same-log high-water cursor observed in the read transaction.
    pub event_cursor: EventCursor,
}

/// Stable evidence-page boundary and continuation position.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EvidencePageCursor {
    /// Model identity.
    pub model: UserModelId,
    /// Model scope.
    pub scope: ModelScope,
    /// Frozen evidence sequence boundary.
    pub high_water: EvidenceCursor,
    /// Last returned evidence sequence, if any.
    pub after: Option<EvidenceCursor>,
}

/// A bounded evidence page from one pinned sequence boundary.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EvidenceEpisodePage {
    /// Returned episodes, in increasing evidence cursor order.
    pub episodes: Vec<EvidenceEpisode>,
    /// Frozen sequence boundary used for this page and its continuation.
    pub high_water: EvidenceCursor,
    /// Cursor for the next page, when more rows remain.
    pub next: Option<EvidencePageCursor>,
    /// Same-log high-water cursor observed in this read transaction.
    pub event_cursor: EventCursor,
}

/// Stable source-registration boundary and continuation position.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModelSourcePageCursor {
    /// Model identity.
    pub model: UserModelId,
    /// Model scope.
    pub scope: ModelScope,
    /// Frozen source-set registration/removal boundary.
    pub high_water_source_set_revision: u64,
    /// Last returned source identity, if any.
    pub after: Option<ModelSourceId>,
}

/// A bounded source page. Source status is current descriptive state, not a historical snapshot.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModelSourcePage {
    /// Sources in stable identity order, including retained removed-source tombstones.
    pub sources: Vec<ModelSource>,
    /// Pinned source-set enumeration boundary.
    pub source_set_revision: u64,
    /// Cursor for the next page, when more rows remain.
    pub next: Option<ModelSourcePageCursor>,
    /// Same-log high-water cursor observed in this read transaction.
    pub event_cursor: EventCursor,
}

/// One evidence write, including its exact expected model state and optional seat fence.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RecordEvidenceInput {
    /// Idempotency command identity.
    pub command_id: CommandId,
    /// Actual initiating actor.
    pub actor: Actor,
    /// Required for a seat actor and forbidden for user/system actors.
    pub fence: Option<OwnerFence>,
    /// Model identity.
    pub model: UserModelId,
    /// Explicit model scope, validated against source and episode.
    pub scope: ModelScope,
    /// Model state observed by the caller.
    pub expected_state: ModelStateRevision,
    /// Active source identity/revision and permissions, used for first registration only.
    pub source: ModelSource,
    /// Provenance-linked evidence episode.
    pub episode: EvidenceEpisode,
}

/// Owner-authored correction of one existing evidence episode.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CorrectUserModelEvidenceInput {
    /// Idempotency command identity.
    pub command_id: CommandId,
    /// Model identity.
    pub model: UserModelId,
    /// Explicit model scope.
    pub scope: ModelScope,
    /// Model state observed before the correction.
    pub expected_state: ModelStateRevision,
    /// The active source containing the episode being corrected.
    pub source: ModelSource,
    /// New owner-authored episode with `supersedes` set to the prior episode.
    pub episode: EvidenceEpisode,
}

/// One source and its selected imported episodes in an atomic adoption batch.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ImportedEvidenceSource {
    /// Pinned source revision and owner permissions.
    pub source: ModelSource,
    /// Validated imported episodes attributed to the source records.
    pub episodes: Vec<EvidenceEpisode>,
}

/// Owner-authorized, replay-safe adoption of one or more imported sources.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AdoptImportedEvidenceInput {
    /// Stable idempotency identity for this exact adoption payload.
    pub command_id: CommandId,
    /// Model identity.
    pub model: UserModelId,
    /// Explicit owner-global or project scope.
    pub scope: ModelScope,
    /// Model state observed before preview selection.
    pub expected_state: ModelStateRevision,
    /// All selected source records and their adopted episodes.
    pub sources: Vec<ImportedEvidenceSource>,
}

/// One complete replacement of the current model revision.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReplaceUserModelInput {
    /// Idempotency command identity.
    pub command_id: CommandId,
    /// Actual initiating actor.
    pub actor: Actor,
    /// Required for a seat actor and forbidden for user/system actors.
    pub fence: Option<OwnerFence>,
    /// Complete validated candidate revision with state/evidence/lineage pins.
    pub revision: UserModelRevision,
}

/// Compare-and-swap update to the explicit learn/use controls.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SetLearningControlsInput {
    /// Idempotency command identity.
    pub command_id: CommandId,
    /// Only the user can change these controls.
    pub actor: Actor,
    /// Model identity.
    pub model: UserModelId,
    /// Explicit owner-global or project scope.
    pub scope: ModelScope,
    /// Model state observed by the caller.
    pub expected_state: ModelStateRevision,
    /// New learn/use values.
    pub controls: LearningControls,
}

/// User-authorized source removal with model-state compare-and-swap.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RemoveModelSourceInput {
    /// Idempotency command identity.
    pub command_id: CommandId,
    /// Only the user can remove a source.
    pub actor: Actor,
    /// Model identity.
    pub model: UserModelId,
    /// Explicit owner-global or project scope.
    pub scope: ModelScope,
    /// Model state observed by the caller.
    pub expected_state: ModelStateRevision,
    /// Source to tombstone.
    pub source: ModelSourceId,
}

fn journal_scope(scope: &ModelScope) -> Result<JournalScope, super::StoreError> {
    match scope {
        ModelScope::OwnerGlobal => Ok(JournalScope::OwnerGlobal),
        ModelScope::Project(project) => hull_core::Scope::new(*project, None, None)
            .map(JournalScope::Project)
            .map_err(|source| {
                super::StoreError::caused(super::StoreError::MalformedRecord, source)
            }),
    }
}

fn valid_page_limit(limit: usize) -> Result<(), super::StoreError> {
    if !(MIN_PAGE_LIMIT..=MAX_PAGE_LIMIT).contains(&limit) {
        return Err(super::StoreError::LimitExceeded);
    }
    Ok(())
}

fn valid_evidence_page_bytes(max_bytes: usize) -> Result<(), super::StoreError> {
    if !(MIN_EVIDENCE_PAGE_BYTES..=MAX_EVIDENCE_PAGE_BYTES).contains(&max_bytes) {
        return Err(super::StoreError::LimitExceeded);
    }
    Ok(())
}

type AggregateRow = (
    String,
    i64,
    i64,
    i64,
    String,
    Option<String>,
    Option<String>,
);

fn load_snapshot(
    transaction: &rusqlite::Transaction<'_>,
    model: UserModelId,
    scope: &ModelScope,
    event_cursor: EventCursor,
) -> Result<UserModelSnapshot, super::StoreError> {
    let row: Option<AggregateRow> = transaction
        .query_row(
            "SELECT scope_json,state_revision,evidence_cursor,source_set_revision,controls_json,active_revision_id,last_actor_json FROM user_model_aggregates WHERE model_id=?1",
            [model.to_string()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .optional()?;
    let Some((stored_scope, state, evidence, source_set, controls, active, last_actor)) = row
    else {
        return Ok(UserModelSnapshot {
            model,
            scope: scope.clone(),
            state_revision: ModelStateRevision::new(0),
            evidence_cursor: EvidenceCursor::new(0),
            source_set_revision: 0,
            controls: LearningControls::default(),
            active_revision: None,
            last_actor: None,
            event_cursor,
        });
    };
    let stored_scope: ModelScope = serde_json::from_str(&stored_scope)?;
    if &stored_scope != scope {
        return Err(super::StoreError::UserModelScopeConflict);
    }
    let active_revision = active
        .map(|revision_id| {
            let json: String = transaction.query_row(
                "SELECT revision_json FROM user_model_revisions WHERE model_id=?1 AND revision_id=?2",
                params![model.to_string(), revision_id],
                |row| row.get(0),
            )?;
            serde_json::from_str(&json).map_err(super::StoreError::from)
        })
        .transpose()?;
    Ok(UserModelSnapshot {
        model,
        scope: stored_scope,
        state_revision: ModelStateRevision::new(u64::try_from(state).map_err(|source| {
            super::StoreError::caused(super::StoreError::MalformedRecord, source)
        })?),
        evidence_cursor: EvidenceCursor::new(u64::try_from(evidence).map_err(|source| {
            super::StoreError::caused(super::StoreError::MalformedRecord, source)
        })?),
        source_set_revision: u64::try_from(source_set).map_err(|source| {
            super::StoreError::caused(super::StoreError::MalformedRecord, source)
        })?,
        controls: serde_json::from_str(&controls)?,
        active_revision,
        last_actor: last_actor
            .map(|actor| serde_json::from_str(&actor))
            .transpose()?,
        event_cursor,
    })
}

pub(super) fn validate_proposal_pins(
    transaction: &Transaction<'_>,
    proposal: &UserModelProposal,
) -> Result<(), super::StoreError> {
    let snapshot = load_snapshot(
        transaction,
        proposal.model,
        &proposal.scope,
        super::current_cursor(transaction)?,
    )?;
    if snapshot.state_revision != proposal.model_state
        || snapshot.evidence_cursor != proposal.evidence_cursor
        || snapshot.source_set_revision != proposal.source_set_revision
        || snapshot.active_revision.as_ref().map(UserModelRevision::id)
            != Some(proposal.model_revision)
        || !snapshot.controls.learn_enabled()
        || !snapshot.controls.use_enabled()
    {
        return Err(super::StoreError::RevisionConflict);
    }

    let mut sources = BTreeSet::new();
    for source_id in &proposal.sources {
        let source_json: Option<String> = transaction
            .query_row(
                "SELECT source_json FROM user_model_sources WHERE model_id=?1 AND source_id=?2",
                params![proposal.model.to_string(), source_id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let source: ModelSource =
            serde_json::from_str(&source_json.ok_or(super::StoreError::RevisionConflict)?)?;
        if source.id() != *source_id
            || source.scope() != &proposal.scope
            || source.status() != SourceStatus::Active
            || !source.permissions().learn()
            || !source.permissions().use_for_model()
            || !sources.insert(*source_id)
        {
            return Err(super::StoreError::RevisionConflict);
        }
    }
    for evidence_id in &proposal.evidence {
        let row: Option<(String, i64)> = transaction
            .query_row(
                "SELECT episode_json,evidence_cursor FROM user_model_episodes WHERE model_id=?1 AND episode_id=?2",
                params![proposal.model.to_string(), evidence_id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((episode_json, cursor)) = row else {
            return Err(super::StoreError::RevisionConflict);
        };
        let episode: EvidenceEpisode = serde_json::from_str(&episode_json)?;
        let cursor = u64::try_from(cursor).map_err(|source| {
            super::StoreError::caused(super::StoreError::MalformedRecord, source)
        })?;
        if episode.id() != *evidence_id
            || !sources.contains(&episode.source())
            || cursor > proposal.evidence_cursor.get()
        {
            return Err(super::StoreError::RevisionConflict);
        }
    }
    Ok(())
}

fn validate_cursor_encoding<T: Serialize>(cursor: &T) -> Result<(), super::StoreError> {
    if serde_json::to_vec(cursor)?.len() > 16 * 1024 {
        return Err(super::StoreError::LimitExceeded);
    }
    Ok(())
}

fn project_id(scope: &ModelScope) -> Option<hull_core::ProjectId> {
    match scope {
        ModelScope::OwnerGlobal => None,
        ModelScope::Project(project) => Some(*project),
    }
}

fn ensure_model(
    transaction: &Transaction<'_>,
    model: UserModelId,
    scope: &ModelScope,
) -> Result<(), super::StoreError> {
    let scope_json = serde_json::to_string(scope)?;
    let project = project_id(scope).map(|project| project.to_string());
    let existing: Option<String> = transaction
        .query_row(
            "SELECT scope_json FROM user_model_aggregates WHERE model_id=?1",
            [model.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(existing) = existing {
        let existing: ModelScope = serde_json::from_str(&existing)?;
        return if existing == *scope {
            Ok(())
        } else {
            Err(super::StoreError::UserModelScopeConflict)
        };
    }
    if let Some(project) = project_id(scope) {
        super::validate_project_exists(transaction, project)?;
    }
    transaction.execute(
        "INSERT INTO user_model_aggregates(model_id,scope_json,project_id,state_revision,evidence_cursor,source_set_revision,controls_json,active_revision_id,last_actor_json) VALUES(?1,?2,?3,0,0,0,?4,NULL,NULL)",
        params![
            model.to_string(),
            scope_json,
            project,
            serde_json::to_string(&LearningControls::default())?
        ],
    )?;
    Ok(())
}

fn require_model(
    transaction: &Transaction<'_>,
    model: UserModelId,
    scope: &ModelScope,
) -> Result<(), super::StoreError> {
    let stored_scope: Option<String> = transaction
        .query_row(
            "SELECT scope_json FROM user_model_aggregates WHERE model_id=?1",
            [model.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(stored_scope) = stored_scope else {
        return Err(super::StoreError::UserModelNotFound);
    };
    let stored_scope: ModelScope = serde_json::from_str(&stored_scope)?;
    if &stored_scope != scope {
        return Err(super::StoreError::UserModelScopeConflict);
    }
    Ok(())
}

fn authorize_actor(
    transaction: &Transaction<'_>,
    actor: Actor,
    fence: Option<OwnerFence>,
    scope: &ModelScope,
) -> Result<(), super::StoreError> {
    match (actor, fence) {
        (Actor::Seat(seat), Some(fence)) if fence.seat == seat => {
            super::validate_fence(transaction, fence)?;
            if let Some(project) = project_id(scope) {
                super::validate_seat_membership(transaction, project, seat)?;
            }
            Ok(())
        }
        (Actor::Seat(_), _) | (Actor::User | Actor::System, Some(_)) => {
            Err(super::StoreError::UserModelNotAuthorized)
        }
        (Actor::User | Actor::System, None) => Ok(()),
    }
}

fn changed_receipt(
    transaction: &Transaction<'_>,
    command_id: CommandId,
    actor: Actor,
    model: UserModelId,
    scope: &ModelScope,
    state_revision: ModelStateRevision,
    change: UserModelEvent,
) -> Result<super::CommitReceipt, super::StoreError> {
    let aggregate_version =
        super::next_aggregate_version(transaction, "user_model", &model.to_string())?;
    let event_cursor = super::append_event_with_scope(
        transaction,
        journal_scope(scope)?,
        AggregateId::UserModel(model),
        aggregate_version,
        command_id,
        actor,
        DomainEvent::UserModelChanged {
            change: UserModelChange {
                command: command_id,
                actor,
                scope: scope.clone(),
                state_revision,
                occurred_at: hull_core::Timestamp::now(),
                event: change,
            },
        },
    )?;
    Ok(super::CommitReceipt {
        command_id,
        first_cursor: Some(event_cursor),
        last_cursor: Some(event_cursor),
        task: None,
        queue_item: None,
    })
}

fn empty_receipt(command_id: CommandId) -> super::CommitReceipt {
    super::CommitReceipt {
        command_id,
        first_cursor: None,
        last_cursor: None,
        task: None,
        queue_item: None,
    }
}

fn record_evidence_hash(
    input: &RecordEvidenceInput,
) -> Result<hull_core::ContentHash, super::StoreError> {
    super::payload_hash("record_user_model_evidence", input)
}

fn correct_evidence_hash(
    input: &CorrectUserModelEvidenceInput,
) -> Result<hull_core::ContentHash, super::StoreError> {
    super::payload_hash("correct_user_model_evidence", input)
}

fn imported_evidence_hash(
    input: &AdoptImportedEvidenceInput,
) -> Result<hull_core::ContentHash, super::StoreError> {
    super::payload_hash("adopt_imported_user_model_evidence", input)
}

fn validate_imported_batch(input: &AdoptImportedEvidenceInput) -> Result<(), super::StoreError> {
    const MAX_SOURCES: usize = 5;
    const MAX_EPISODES: usize = 1_000;
    const MAX_BATCH_BYTES: usize = 10 * 1024 * 1024;
    if input.sources.is_empty() || input.sources.len() > MAX_SOURCES {
        return Err(super::StoreError::LimitExceeded);
    }
    let mut source_ids = BTreeSet::new();
    let mut episode_ids = BTreeSet::new();
    let mut total = 0usize;
    let mut encoded_bytes = 0usize;
    for source_batch in &input.sources {
        let source = &source_batch.source;
        if !source_ids.insert(source.id())
            || source.scope() != &input.scope
            || source.status() != SourceStatus::Active
            || !source.permissions().learn()
            || source.parser_version() != IMPORTED_DECISION_PARSER_VERSION
            || source_batch.episodes.is_empty()
        {
            return Err(super::StoreError::UserModelNotAuthorized);
        }
        for episode in &source_batch.episodes {
            total = total.saturating_add(1);
            encoded_bytes = encoded_bytes.saturating_add(serde_json::to_vec(episode)?.len());
            if total > MAX_EPISODES
                || encoded_bytes > MAX_BATCH_BYTES
                || !episode_ids.insert(episode.id())
                || episode.scope() != &input.scope
                || episode.source() != source.id()
                || episode.source_revision() != source.revision()
                || episode.actor() != Actor::System
                || episode.trust() != EvidenceTrust::ImportedAttributed
                || episode.origin_event().is_some()
            {
                return Err(super::StoreError::UserModelNotAuthorized);
            }
        }
        encoded_bytes = encoded_bytes.saturating_add(serde_json::to_vec(source)?.len());
        if encoded_bytes > MAX_BATCH_BYTES {
            return Err(super::StoreError::LimitExceeded);
        }
    }
    Ok(())
}

fn advance_n(value: u64, count: usize) -> Result<u64, super::StoreError> {
    value
        .checked_add(u64::try_from(count).map_err(|source| {
            super::StoreError::caused(super::StoreError::LimitExceeded, source)
        })?)
        .ok_or(super::StoreError::LimitExceeded)
}

fn same_record_ignoring_timestamp(left: &str, right: &str) -> Result<bool, super::StoreError> {
    let mut left: serde_json::Value = serde_json::from_str(left)?;
    let mut right: serde_json::Value = serde_json::from_str(right)?;
    if let Some(fields) = left.as_object_mut() {
        fields.remove("recorded_at");
    }
    if let Some(fields) = right.as_object_mut() {
        fields.remove("recorded_at");
    }
    Ok(left == right)
}

fn controls_hash(
    input: &SetLearningControlsInput,
) -> Result<hull_core::ContentHash, super::StoreError> {
    super::payload_hash("set_learning_controls", input)
}

fn replacement_hash(
    input: &ReplaceUserModelInput,
) -> Result<hull_core::ContentHash, super::StoreError> {
    super::payload_hash("replace_user_model", input)
}

fn removal_hash(
    input: &RemoveModelSourceInput,
) -> Result<hull_core::ContentHash, super::StoreError> {
    super::payload_hash("remove_model_source", input)
}

fn read_state_controls(
    transaction: &Transaction<'_>,
    model: UserModelId,
) -> Result<
    (
        ModelStateRevision,
        EvidenceCursor,
        u64,
        LearningControls,
        Option<String>,
    ),
    super::StoreError,
> {
    let row: (i64, i64, i64, String, Option<String>) = transaction.query_row(
        "SELECT state_revision,evidence_cursor,source_set_revision,controls_json,active_revision_id FROM user_model_aggregates WHERE model_id=?1",
        [model.to_string()],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
    )?;
    Ok((
        ModelStateRevision::new(u64::try_from(row.0).map_err(|source| {
            super::StoreError::caused(super::StoreError::MalformedRecord, source)
        })?),
        EvidenceCursor::new(u64::try_from(row.1).map_err(|source| {
            super::StoreError::caused(super::StoreError::MalformedRecord, source)
        })?),
        u64::try_from(row.2).map_err(|source| {
            super::StoreError::caused(super::StoreError::MalformedRecord, source)
        })?,
        serde_json::from_str(&row.3)?,
        row.4,
    ))
}

fn advance(value: u64) -> Result<u64, super::StoreError> {
    value.checked_add(1).ok_or(super::StoreError::LimitExceeded)
}

fn model_revision_uses_source(
    transaction: &Transaction<'_>,
    model: UserModelId,
    revision: &UserModelRevision,
    source: ModelSourceId,
) -> Result<bool, super::StoreError> {
    for belief in revision.beliefs() {
        for evidence in belief.supporting().iter().chain(belief.counterexamples()) {
            let row: Option<String> = transaction
                .query_row(
                    "SELECT source_id FROM user_model_episodes WHERE model_id=?1 AND episode_id=?2",
                    params![model.to_string(), evidence.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if row.as_deref() == Some(&source.to_string()) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Removes the forgotten source's evidence and any retained revision lineage that depends on it.
///
/// Revisions are ordered and bounded to the active revision plus its previous revision. If an
/// earlier retained revision depends on the source, later revisions are purged too so none retain
/// a dangling `previous_revision_id`. The returned flag indicates whether the active pointer was
/// among the purged revisions.
fn purge_source_content(
    transaction: &Transaction<'_>,
    model: UserModelId,
    source: ModelSourceId,
    active_revision_id: Option<&str>,
) -> Result<bool, super::StoreError> {
    let revisions = {
        let mut statement = transaction.prepare(
            "SELECT revision_id,revision_json FROM user_model_revisions WHERE model_id=?1 ORDER BY revision_number",
        )?;
        let rows = statement.query_map([model.to_string()], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let mut first_dependent = None;
    for (index, (_, json)) in revisions.iter().enumerate() {
        let revision: UserModelRevision = serde_json::from_str(json)?;
        if model_revision_uses_source(transaction, model, &revision, source)? {
            first_dependent = Some(index);
            break;
        }
    }

    let mut active_was_purged = false;
    if let Some(first_dependent) = first_dependent {
        for (revision_id, _) in revisions.iter().skip(first_dependent) {
            transaction.execute(
                "DELETE FROM user_model_revisions WHERE model_id=?1 AND revision_id=?2",
                params![model.to_string(), revision_id],
            )?;
            active_was_purged |= active_revision_id == Some(revision_id.as_str());
        }
    }
    transaction.execute(
        "DELETE FROM user_model_episodes WHERE model_id=?1 AND source_id=?2",
        params![model.to_string(), source.to_string()],
    )?;
    Ok(active_was_purged)
}

fn validate_revision_evidence(
    transaction: &Transaction<'_>,
    model: UserModelId,
    revision: &UserModelRevision,
) -> Result<(), super::StoreError> {
    for belief in revision.beliefs() {
        for evidence in belief.supporting().iter().chain(belief.counterexamples()) {
            let row: Option<(String, String)> = transaction
                .query_row(
                    "SELECT e.source_id,s.source_json FROM user_model_episodes e JOIN user_model_sources s ON s.model_id=e.model_id AND s.source_id=e.source_id WHERE e.model_id=?1 AND e.episode_id=?2",
                    params![model.to_string(), evidence.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((_, source_json)) = row else {
                return Err(super::StoreError::RevisionConflict);
            };
            let source: ModelSource = serde_json::from_str(&source_json)?;
            if source.status() != SourceStatus::Active || !source.permissions().use_for_model() {
                return Err(super::StoreError::ControlBlocked);
            }
        }
    }
    Ok(())
}

fn validate_evidence_provenance(
    transaction: &Transaction<'_>,
    input: &RecordEvidenceInput,
) -> Result<(), super::StoreError> {
    let Some(origin_event) = input.episode.origin_event() else {
        return Err(super::StoreError::UserModelNotAuthorized);
    };
    let payload: Option<String> = transaction
        .query_row(
            "SELECT payload FROM events WHERE event_id=?1",
            [origin_event.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(payload) = payload else {
        return Err(super::StoreError::UserModelNotAuthorized);
    };
    let envelope: EventEnvelope = serde_json::from_str(&payload)?;
    let scope_matches = match (&input.scope, &envelope.scope) {
        (ModelScope::OwnerGlobal, JournalScope::OwnerGlobal) => true,
        (ModelScope::Project(expected), JournalScope::Project(actual)) => {
            expected == &actual.project()
        }
        _ => false,
    };
    if !scope_matches || envelope.actor != input.actor {
        return Err(super::StoreError::UserModelNotAuthorized);
    }
    match (input.actor, input.episode.trust(), envelope.event) {
        (
            Actor::User,
            EvidenceTrust::ExplicitUser | EvidenceTrust::ObservedUserChoice,
            DomainEvent::DecisionAnswered { snapshot, answer },
        ) if answer.actor == Actor::User && answer.origin == hull_core::AnswerOrigin::Manual => {
            let Some(option) = snapshot
                .request
                .response_options
                .iter()
                .find(|option| option.id == answer.selected_option)
            else {
                return Err(super::StoreError::UserModelNotAuthorized);
            };
            match (&answer.payload, option.response) {
                (
                    hull_core::DecisionResponsePayload::Choose {
                        value: hull_core::DecisionValue::Text(selected),
                    },
                    hull_core::DecisionResponseKind::Choose,
                ) if selected == input.episode.selection_or_correction() => Ok(()),
                _ => Err(super::StoreError::UserModelNotAuthorized),
            }
        }
        (
            Actor::Seat(_),
            EvidenceTrust::AgentInference,
            DomainEvent::AttemptTransitioned {
                run,
                attempt,
                state: AttemptState::Completed,
            },
        ) => {
            let project = project_id(&input.scope).map(|project| project.to_string());
            let completed: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM attempts a JOIN runs r ON r.id=a.run_id WHERE a.run_id=?1 AND a.attempt_id=?2 AND a.state='completed' AND r.state='completed' AND (?3 IS NULL OR r.project_id=?3))",
                params![run.to_string(), attempt.to_string(), project],
                |row| row.get(0),
            )?;
            if completed {
                Ok(())
            } else {
                Err(super::StoreError::UserModelNotAuthorized)
            }
        }
        (
            Actor::System,
            EvidenceTrust::AgentInference,
            DomainEvent::AttemptTransitioned {
                run,
                attempt,
                state: AttemptState::Completed,
            },
        ) => {
            let project = project_id(&input.scope).map(|project| project.to_string());
            let completed: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM attempts a JOIN runs r ON r.id=a.run_id WHERE a.run_id=?1 AND a.attempt_id=?2 AND a.state='completed' AND r.state='completed' AND (?3 IS NULL OR r.project_id=?3))",
                params![run.to_string(), attempt.to_string(), project],
                |row| row.get(0),
            )?;
            if completed {
                Ok(())
            } else {
                Err(super::StoreError::UserModelNotAuthorized)
            }
        }
        _ => Err(super::StoreError::UserModelNotAuthorized),
    }
}

impl super::Store {
    /// Gets or creates the empty aggregate for a caller-resolved, stable model identity.
    ///
    /// This is an idempotent bootstrap operation, not a user choice, so it does not create a
    /// journal event or receipt. Model mutations remain separately authorized and receipted.
    ///
    /// # Errors
    /// Returns an error when the model ID is already bound to another scope, the project is
    /// missing, or the database operation fails.
    pub fn get_or_create_user_model(
        &self,
        model: UserModelId,
        scope: &ModelScope,
    ) -> Result<UserModelSnapshot, super::StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            ensure_model(&transaction, model, scope)?;
            let event_cursor = super::current_cursor(&transaction)?;
            let snapshot = load_snapshot(&transaction, model, scope, event_cursor)?;
            transaction.commit()?;
            Ok(snapshot)
        })
    }

    /// Appends an owner-authored correction without rewriting its superseded evidence.
    ///
    /// # Errors
    /// Returns an error for invalid correction provenance, a missing/removed source or episode,
    /// stale state, disabled learning, or conflicting command replay.
    #[allow(clippy::needless_pass_by_value, clippy::too_many_lines)]
    pub fn correct_user_model_evidence(
        &self,
        input: CorrectUserModelEvidenceInput,
    ) -> Result<super::CommitReceipt, super::StoreError> {
        let payload = correct_evidence_hash(&input)?;
        self.with_connection(|connection| {
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = super::replay_receipt(
                &transaction,
                input.command_id,
                &payload,
            )? {
                transaction.commit()?;
                return Ok(receipt);
            }
            let Some(superseded_id) = input.episode.supersedes() else {
                return Err(super::StoreError::UserModelNotAuthorized);
            };
            if input.episode.actor() != Actor::User
                || input.episode.trust() != EvidenceTrust::ExplicitUser
                || input.episode.origin_event().is_some()
                || input.episode.id() == superseded_id
                || input.episode.scope() != &input.scope
                || input.episode.source() != input.source.id()
                || input.episode.source_revision() != input.source.revision()
                || input.source.scope() != &input.scope
                || input.source.status() != SourceStatus::Active
            {
                return Err(super::StoreError::UserModelNotAuthorized);
            }
            authorize_actor(&transaction, Actor::User, None, &input.scope)?;
            require_model(&transaction, input.model, &input.scope)?;
            let (state, evidence_cursor, source_set, controls, _) =
                read_state_controls(&transaction, input.model)?;
            if state != input.expected_state {
                return Err(super::StoreError::RevisionConflict);
            }
            if !controls.learn_enabled() || !input.source.permissions().learn() {
                return Err(super::StoreError::ControlBlocked);
            }

            let stored_source: Option<String> = transaction
                .query_row(
                    "SELECT source_json FROM user_model_sources WHERE model_id=?1 AND source_id=?2",
                    params![input.model.to_string(), input.source.id().to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(stored_source) = stored_source else {
                return Err(super::StoreError::UserModelNotAuthorized);
            };
            let stored_source_value: ModelSource = serde_json::from_str(&stored_source)?;
            if stored_source_value.status() != SourceStatus::Active
                || stored_source_value.id() != input.source.id()
                || stored_source_value.scope() != input.source.scope()
                || stored_source_value.revision() != input.source.revision()
                || stored_source_value.parser_version() != input.source.parser_version()
                || stored_source_value.permissions() != input.source.permissions()
            {
                return Err(super::StoreError::ControlBlocked);
            }

            let superseded_json: Option<String> = transaction
                .query_row(
                    "SELECT episode_json FROM user_model_episodes WHERE model_id=?1 AND episode_id=?2 AND source_id=?3",
                    params![input.model.to_string(), superseded_id.to_string(), input.source.id().to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(superseded_json) = superseded_json else {
                return Err(super::StoreError::UserModelNotAuthorized);
            };
            let superseded: EvidenceEpisode = serde_json::from_str(&superseded_json)?;
            if superseded.scope() != &input.scope
                || superseded.source() != input.source.id()
                || superseded.source_revision() != input.source.revision()
            {
                return Err(super::StoreError::UserModelNotAuthorized);
            }

            let episode_json = serde_json::to_string(&input.episode)?;
            let existing_dedup: Option<(String, String)> = transaction
                .query_row(
                    "SELECT episode_id,episode_json FROM user_model_episodes WHERE model_id=?1 AND source_id=?2 AND dedup_key=?3",
                    params![input.model.to_string(), input.source.id().to_string(), input.episode.dedup_key()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((episode_id, stored_json)) = existing_dedup {
                if episode_id != input.episode.id().to_string() || stored_json != episode_json {
                    return Err(super::StoreError::CommandPayloadConflict);
                }
                let receipt = empty_receipt(input.command_id);
                super::save_receipt(&transaction, &payload, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }
            let episode_id_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM user_model_episodes WHERE model_id=?1 AND episode_id=?2)",
                params![input.model.to_string(), input.episode.id().to_string()],
                |row| row.get(0),
            )?;
            if episode_id_exists {
                return Err(super::StoreError::CommandPayloadConflict);
            }
            let next_evidence = advance(evidence_cursor.get())?;
            let next_state = advance(state.get())?;
            transaction.execute(
                "INSERT INTO user_model_episodes(model_id,evidence_cursor,episode_id,source_id,dedup_key,episode_json) VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    input.model.to_string(),
                    to_i64(next_evidence)?,
                    input.episode.id().to_string(),
                    input.source.id().to_string(),
                    input.episode.dedup_key(),
                    episode_json
                ],
            )?;
            transaction.execute(
                "UPDATE user_model_aggregates SET state_revision=?2,evidence_cursor=?3,source_set_revision=?4,last_actor_json=?5 WHERE model_id=?1",
                params![
                    input.model.to_string(),
                    to_i64(next_state)?,
                    to_i64(next_evidence)?,
                    to_i64(source_set)?,
                    serde_json::to_string(&Actor::User)?
                ],
            )?;
            let receipt = changed_receipt(
                &transaction,
                input.command_id,
                Actor::User,
                input.model,
                &input.scope,
                ModelStateRevision::new(next_state),
                UserModelEvent::EvidenceCorrected {
                    episode: input.episode.id(),
                    supersedes: superseded_id,
                    source: input.source.id(),
                    cursor: EvidenceCursor::new(next_evidence),
                },
            )?;
            super::save_receipt(&transaction, &payload, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Atomically registers imported sources and records their selected evidence episodes.
    ///
    /// # Errors
    /// Returns an error for invalid provenance, stale state, disabled learning, conflicting
    /// command replay, invalid bounds, or any source/episode mismatch. No partial batch commits.
    #[allow(clippy::needless_pass_by_value, clippy::too_many_lines)]
    pub fn adopt_imported_evidence(
        &self,
        input: AdoptImportedEvidenceInput,
    ) -> Result<super::CommitReceipt, super::StoreError> {
        validate_imported_batch(&input)?;
        let payload = imported_evidence_hash(&input)?;
        self.with_connection(|connection| {
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) =
                super::replay_receipt(&transaction, input.command_id, &payload)?
            {
                transaction.commit()?;
                return Ok(receipt);
            }
            authorize_actor(&transaction, Actor::User, None, &input.scope)?;
            require_model(&transaction, input.model, &input.scope)?;
            let (state, evidence, source_set, controls, _) =
                read_state_controls(&transaction, input.model)?;
            if state != input.expected_state {
                return Err(super::StoreError::RevisionConflict);
            }
            if !controls.learn_enabled() {
                return Err(super::StoreError::ControlBlocked);
            }

            let mut sources_to_register = Vec::new();
            let mut episodes_to_insert = Vec::new();
            for source_batch in &input.sources {
                let source = &source_batch.source;
                let source_json = serde_json::to_string(source)?;
                let existing_source: Option<String> = transaction
                    .query_row(
                        "SELECT source_json FROM user_model_sources WHERE model_id=?1 AND source_id=?2",
                        params![input.model.to_string(), source.id().to_string()],
                        |row| row.get(0),
                    )
                    .optional()?;
                if let Some(existing_json) = existing_source {
                    if !same_record_ignoring_timestamp(&existing_json, &source_json)? {
                        return Err(super::StoreError::CommandPayloadConflict);
                    }
                } else {
                    sources_to_register.push((source, source_json));
                }
                for episode in &source_batch.episodes {
                    let episode_json = serde_json::to_string(episode)?;
                    let existing: Option<(String, String)> = transaction
                        .query_row(
                            "SELECT episode_id,episode_json FROM user_model_episodes WHERE model_id=?1 AND source_id=?2 AND dedup_key=?3",
                            params![input.model.to_string(), source.id().to_string(), episode.dedup_key()],
                            |row| Ok((row.get(0)?, row.get(1)?)),
                        )
                        .optional()?;
                    if let Some((episode_id, stored_json)) = existing {
                        if episode_id != episode.id().to_string()
                            || !same_record_ignoring_timestamp(&stored_json, &episode_json)?
                        {
                            return Err(super::StoreError::CommandPayloadConflict);
                        }
                    } else {
                        let id_exists: bool = transaction.query_row(
                            "SELECT EXISTS(SELECT 1 FROM user_model_episodes WHERE model_id=?1 AND episode_id=?2)",
                            params![input.model.to_string(), episode.id().to_string()],
                            |row| row.get(0),
                        )?;
                        if id_exists {
                            return Err(super::StoreError::CommandPayloadConflict);
                        }
                        episodes_to_insert.push((source, episode, episode_json));
                    }
                }
            }

            if episodes_to_insert.is_empty() {
                let receipt = empty_receipt(input.command_id);
                super::save_receipt(&transaction, &payload, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }

            let next_source_set = advance_n(source_set, sources_to_register.len())?;
            let next_evidence = advance_n(evidence.get(), episodes_to_insert.len())?;
            let next_state = advance(state.get())?;
            for (index, (source, source_json)) in sources_to_register.iter().enumerate() {
                transaction.execute(
                    "INSERT INTO user_model_sources(model_id,source_id,registered_revision,source_json) VALUES(?1,?2,?3,?4)",
                    params![
                        input.model.to_string(),
                        source.id().to_string(),
                        to_i64(source_set + u64::try_from(index + 1).map_err(|source| super::StoreError::caused(super::StoreError::LimitExceeded, source))?)?,
                        source_json,
                    ],
                )?;
            }
            let mut first_cursor = None;
            let mut last_cursor = None;
            for (index, (source, episode, episode_json)) in episodes_to_insert.iter().enumerate() {
                let evidence_cursor = EvidenceCursor::new(
                    evidence.get() + u64::try_from(index + 1).map_err(|source| super::StoreError::caused(super::StoreError::LimitExceeded, source))?,
                );
                transaction.execute(
                    "INSERT INTO user_model_episodes(model_id,evidence_cursor,episode_id,source_id,dedup_key,episode_json) VALUES(?1,?2,?3,?4,?5,?6)",
                    params![
                        input.model.to_string(),
                        to_i64(evidence_cursor.get())?,
                        episode.id().to_string(),
                        source.id().to_string(),
                        episode.dedup_key(),
                        episode_json,
                    ],
                )?;
                let version = super::next_aggregate_version(
                    &transaction,
                    "user_model",
                    &input.model.to_string(),
                )?;
                let event_cursor = super::append_event_with_scope(
                    &transaction,
                    journal_scope(&input.scope)?,
                    AggregateId::UserModel(input.model),
                    version,
                    input.command_id,
                    Actor::User,
                    DomainEvent::UserModelChanged {
                        change: UserModelChange {
                            command: input.command_id,
                            actor: Actor::User,
                            scope: input.scope.clone(),
                            state_revision: ModelStateRevision::new(next_state),
                            occurred_at: hull_core::Timestamp::now(),
                            event: UserModelEvent::EvidenceRecorded {
                                episode: episode.id(),
                                source: source.id(),
                                cursor: evidence_cursor,
                            },
                        },
                    },
                )?;
                first_cursor.get_or_insert(event_cursor);
                last_cursor = Some(event_cursor);
            }
            transaction.execute(
                "UPDATE user_model_aggregates SET state_revision=?2,evidence_cursor=?3,source_set_revision=?4,last_actor_json=?5 WHERE model_id=?1",
                params![
                    input.model.to_string(),
                    to_i64(next_state)?,
                    to_i64(next_evidence)?,
                    to_i64(next_source_set)?,
                    serde_json::to_string(&Actor::User)?,
                ],
            )?;
            let receipt = super::CommitReceipt {
                command_id: input.command_id,
                first_cursor,
                last_cursor,
                task: None,
                queue_item: None,
            };
            super::save_receipt(&transaction, &payload, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Records one provenance-linked episode and its source in the same transaction.
    ///
    /// # Errors
    /// Returns an error for replay conflicts, stale model state, invalid trust/provenance,
    /// unauthorized actors, mismatched source pins, or a disabled learning permission.
    #[allow(clippy::needless_pass_by_value, clippy::too_many_lines)]
    pub fn record_evidence(
        &self,
        input: RecordEvidenceInput,
    ) -> Result<super::CommitReceipt, super::StoreError> {
        let payload = record_evidence_hash(&input)?;
        self.with_connection(|connection| {
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = super::replay_receipt(
                &transaction,
                input.command_id,
                &payload,
            )? {
                transaction.commit()?;
                return Ok(receipt);
            }
            if input.source.scope() != &input.scope
                || input.episode.scope() != &input.scope
                || input.source.id() != input.episode.source()
                || input.source.revision() != input.episode.source_revision()
                || input.episode.actor() != input.actor
                || input.source.status() != SourceStatus::Active
                || input.episode.trust() == EvidenceTrust::ImportedAttributed
            {
                return Err(super::StoreError::UserModelNotAuthorized);
            }
            authorize_actor(&transaction, input.actor, input.fence, &input.scope)?;
            require_model(&transaction, input.model, &input.scope)?;
            let (state, evidence, source_set, controls, _) =
                read_state_controls(&transaction, input.model)?;
            if state != input.expected_state {
                return Err(super::StoreError::RevisionConflict);
            }
            if !controls.learn_enabled() || !input.source.permissions().learn() {
                return Err(super::StoreError::ControlBlocked);
            }
            validate_evidence_provenance(&transaction, &input)?;

            let existing_source: Option<String> = transaction
                .query_row(
                    "SELECT source_json FROM user_model_sources WHERE model_id=?1 AND source_id=?2",
                    params![input.model.to_string(), input.source.id().to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let registering_source = if let Some(existing_json) = existing_source {
                let existing: ModelSource = serde_json::from_str(&existing_json)?;
                if existing.id() != input.source.id()
                    || existing.scope() != input.source.scope()
                    || existing.revision() != input.source.revision()
                    || existing.parser_version() != input.source.parser_version()
                    || existing.permissions() != input.source.permissions()
                    || existing.status() != SourceStatus::Active
                {
                    return Err(super::StoreError::CommandPayloadConflict);
                }
                false
            } else {
                true
            };

            let episode_json = serde_json::to_string(&input.episode)?;
            let existing_dedup: Option<(String, String)> = transaction
                .query_row(
                    "SELECT episode_id,episode_json FROM user_model_episodes WHERE model_id=?1 AND source_id=?2 AND dedup_key=?3",
                    params![input.model.to_string(), input.source.id().to_string(), input.episode.dedup_key()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((episode_id, stored_json)) = existing_dedup {
                if episode_id != input.episode.id().to_string() || stored_json != episode_json {
                    return Err(super::StoreError::CommandPayloadConflict);
                }
                let receipt = empty_receipt(input.command_id);
                super::save_receipt(&transaction, &payload, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }
            let episode_id_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM user_model_episodes WHERE model_id=?1 AND episode_id=?2)",
                params![input.model.to_string(), input.episode.id().to_string()],
                |row| row.get(0),
            )?;
            if episode_id_exists {
                return Err(super::StoreError::CommandPayloadConflict);
            }

            let next_evidence = advance(evidence.get())?;
            let next_source_set = if registering_source {
                advance(source_set)?
            } else {
                source_set
            };
            let next_state = if registering_source {
                advance(state.get())?
            } else {
                state.get()
            };
            if registering_source {
                transaction.execute(
                    "INSERT INTO user_model_sources(model_id,source_id,registered_revision,source_json) VALUES(?1,?2,?3,?4)",
                    params![
                        input.model.to_string(),
                        input.source.id().to_string(),
                        to_i64(next_source_set)?,
                        serde_json::to_string(&input.source)?
                    ],
                )?;
            }
            transaction.execute(
                "INSERT INTO user_model_episodes(model_id,evidence_cursor,episode_id,source_id,dedup_key,episode_json) VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    input.model.to_string(),
                    to_i64(next_evidence)?,
                    input.episode.id().to_string(),
                    input.source.id().to_string(),
                    input.episode.dedup_key(),
                    episode_json
                ],
            )?;
            transaction.execute(
                "UPDATE user_model_aggregates SET state_revision=?2,evidence_cursor=?3,source_set_revision=?4,last_actor_json=?5 WHERE model_id=?1",
                params![
                    input.model.to_string(),
                    to_i64(next_state)?,
                    to_i64(next_evidence)?,
                    to_i64(next_source_set)?,
                    serde_json::to_string(&input.actor)?
                ],
            )?;
            let receipt = changed_receipt(
                &transaction,
                input.command_id,
                input.actor,
                input.model,
                &input.scope,
                ModelStateRevision::new(next_state),
                UserModelEvent::EvidenceRecorded {
                    episode: input.episode.id(),
                    source: input.source.id(),
                    cursor: EvidenceCursor::new(next_evidence),
                },
            )?;
            super::save_receipt(&transaction, &payload, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Changes the explicit learn/use controls using user-only state compare-and-swap.
    ///
    /// # Errors
    /// Returns an error for non-user actors, changed-payload replay, stale state, or invalid scope.
    #[allow(clippy::needless_pass_by_value)]
    pub fn set_learning_controls(
        &self,
        input: SetLearningControlsInput,
    ) -> Result<super::CommitReceipt, super::StoreError> {
        let payload = controls_hash(&input)?;
        self.with_connection(|connection| {
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = super::replay_receipt(
                &transaction,
                input.command_id,
                &payload,
            )? {
                transaction.commit()?;
                return Ok(receipt);
            }
            if input.actor != Actor::User {
                return Err(super::StoreError::UserModelNotAuthorized);
            }
            if input.expected_state.get() == 0 {
                ensure_model(&transaction, input.model, &input.scope)?;
            } else {
                require_model(&transaction, input.model, &input.scope)?;
            }
            let (state, _, _, controls, _) = read_state_controls(&transaction, input.model)?;
            if state != input.expected_state {
                return Err(super::StoreError::RevisionConflict);
            }
            if controls == input.controls {
                let receipt = empty_receipt(input.command_id);
                super::save_receipt(&transaction, &payload, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }
            let next_state = advance(state.get())?;
            transaction.execute(
                "UPDATE user_model_aggregates SET state_revision=?2,controls_json=?3,last_actor_json=?4 WHERE model_id=?1",
                params![
                    input.model.to_string(),
                    to_i64(next_state)?,
                    serde_json::to_string(&input.controls)?,
                    serde_json::to_string(&input.actor)?
                ],
            )?;
            let receipt = changed_receipt(
                &transaction,
                input.command_id,
                input.actor,
                input.model,
                &input.scope,
                ModelStateRevision::new(next_state),
                UserModelEvent::LearningControlsChanged {
                    controls: input.controls,
                },
            )?;
            super::save_receipt(&transaction, &payload, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Persists a validated model revision against exact state, evidence, and lineage pins.
    ///
    /// # Errors
    /// Returns an error for replay conflicts, stale pins, invalid generation provenance,
    /// unauthorized actors, missing evidence, or disabled model-use permissions.
    #[allow(clippy::needless_pass_by_value, clippy::too_many_lines)]
    pub fn replace_user_model(
        &self,
        input: ReplaceUserModelInput,
    ) -> Result<super::CommitReceipt, super::StoreError> {
        let payload = replacement_hash(&input)?;
        self.with_connection(|connection| {
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = super::replay_receipt(
                &transaction,
                input.command_id,
                &payload,
            )? {
                transaction.commit()?;
                return Ok(receipt);
            }
            let revision = &input.revision;
            let model = revision.model();
            let scope = revision.scope();
            authorize_actor(&transaction, input.actor, input.fence, scope)?;
            require_model(&transaction, model, scope)?;
            let (state, evidence_cursor, _, controls, _) =
                read_state_controls(&transaction, model)?;
            if revision.expected_state() != state {
                return Err(super::StoreError::RevisionConflict);
            }
            if revision.evidence_cursor() != evidence_cursor
                || !controls.use_enabled()
                || !controls.learn_enabled()
            {
                return Err(super::StoreError::RevisionConflict);
            }
            // A removed source can invalidate the currently usable revision without erasing
            // committed lineage. Continue from the latest retained revision, not the active
            // pointer, which intentionally becomes NULL on invalidation.
            let latest_revision: Option<UserModelRevision> = transaction
                .query_row(
                    "SELECT revision_json FROM user_model_revisions WHERE model_id=?1 ORDER BY revision_number DESC LIMIT 1",
                    [model.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
                .map(|json| serde_json::from_str(&json).map_err(super::StoreError::from))
                .transpose()?;
            let expected_previous = latest_revision.as_ref().map(UserModelRevision::id);
            let expected_number = latest_revision
                .as_ref()
                .map_or(1, |previous| previous.revision().get().saturating_add(1));
            if revision.previous() != expected_previous
                || revision.revision().get() != expected_number
                || revision.policy_revision() == 0
            {
                return Err(super::StoreError::RevisionConflict);
            }
            validate_revision_evidence(&transaction, model, revision)?;
            let project = project_id(scope).map(|project| project.to_string());
            let generation_valid: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM runs r JOIN attempts a ON a.run_id=r.id WHERE r.id=?1 AND a.attempt_id=?2 AND r.state='completed' AND a.state='completed' AND (?3 IS NULL OR r.project_id=?3))",
                params![revision.generation_run().to_string(), revision.generation_attempt().to_string(), project],
                |row| row.get(0),
            )?;
            if !generation_valid {
                return Err(super::StoreError::UserModelNotAuthorized);
            }
            let next_state = advance(state.get())?;
            let revision_json = serde_json::to_string(revision)?;
            transaction.execute(
                "INSERT INTO user_model_revisions(model_id,revision_id,revision_number,previous_revision_id,revision_json) VALUES(?1,?2,?3,?4,?5)",
                params![
                    model.to_string(),
                    revision.id().to_string(),
                    to_i64(revision.revision().get())?,
                    revision.previous().map(|previous| previous.to_string()),
                    revision_json
                ],
            )?;
            transaction.execute(
                "UPDATE user_model_aggregates SET state_revision=?2,active_revision_id=?3,last_actor_json=?4 WHERE model_id=?1",
                params![
                    model.to_string(),
                    to_i64(next_state)?,
                    revision.id().to_string(),
                    serde_json::to_string(&input.actor)?
                ],
            )?;
            transaction.execute(
                "DELETE FROM user_model_revisions WHERE model_id=?1 AND revision_id NOT IN (?2,?3)",
                params![
                    model.to_string(),
                    revision.id().to_string(),
                    revision.previous().map(|previous| previous.to_string()).unwrap_or_default()
                ],
            )?;
            let receipt = changed_receipt(
                &transaction,
                input.command_id,
                input.actor,
                model,
                scope,
                ModelStateRevision::new(next_state),
                UserModelEvent::ModelReplaced {
                    model,
                    revision: revision.id(),
                    previous: revision.previous(),
                    evidence_cursor,
                },
            )?;
            super::save_receipt(&transaction, &payload, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Removes a source and atomically purges its evidence and dependent retained revisions.
    ///
    /// # Errors
    /// Returns an error for a non-user actor, changed-payload replay, stale state, or bad scope.
    #[allow(clippy::needless_pass_by_value)]
    pub fn remove_model_source(
        &self,
        input: RemoveModelSourceInput,
    ) -> Result<super::CommitReceipt, super::StoreError> {
        let payload = removal_hash(&input)?;
        self.with_connection(|connection| {
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = super::replay_receipt(
                &transaction,
                input.command_id,
                &payload,
            )? {
                transaction.commit()?;
                return Ok(receipt);
            }
            if input.actor != Actor::User {
                return Err(super::StoreError::UserModelNotAuthorized);
            }
            require_model(&transaction, input.model, &input.scope)?;
            let (state, _, source_set, _, active_revision_id) =
                read_state_controls(&transaction, input.model)?;
            if state != input.expected_state {
                return Err(super::StoreError::RevisionConflict);
            }
            let stored_source: Option<String> = transaction
                .query_row(
                    "SELECT source_json FROM user_model_sources WHERE model_id=?1 AND source_id=?2",
                    params![input.model.to_string(), input.source.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(stored_source) = stored_source else {
                let receipt = empty_receipt(input.command_id);
                super::save_receipt(&transaction, &payload, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            };
            let source: ModelSource = serde_json::from_str(&stored_source)?;
            if source.status() == SourceStatus::Removed {
                let receipt = empty_receipt(input.command_id);
                super::save_receipt(&transaction, &payload, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }
            let removed = ModelSource::new(
                source.id(),
                source.scope().clone(),
                source.revision().clone(),
                source.parser_version().to_owned(),
                source.permissions().clone(),
                SourceStatus::Removed,
                source.recorded_at(),
            )
            .map_err(|source| super::StoreError::caused(super::StoreError::MalformedRecord, source))?;
            let invalidate = purge_source_content(
                &transaction,
                input.model,
                input.source,
                active_revision_id.as_deref(),
            )?;
            transaction.execute(
                "UPDATE user_model_sources SET source_json=?3 WHERE model_id=?1 AND source_id=?2",
                params![input.model.to_string(), input.source.to_string(), serde_json::to_string(&removed)?],
            )?;
            let next_state = advance(state.get())?;
            let next_source_set = advance(source_set)?;
            transaction.execute(
                "UPDATE user_model_aggregates SET state_revision=?2,source_set_revision=?3,active_revision_id=CASE WHEN ?4 THEN NULL ELSE active_revision_id END,last_actor_json=?5 WHERE model_id=?1",
                params![
                    input.model.to_string(),
                    to_i64(next_state)?,
                    to_i64(next_source_set)?,
                    invalidate,
                    serde_json::to_string(&input.actor)?
                ],
            )?;
            let receipt = changed_receipt(
                &transaction,
                input.command_id,
                input.actor,
                input.model,
                &input.scope,
                ModelStateRevision::new(next_state),
                UserModelEvent::ModelSourceRemoved { source: input.source },
            )?;
            super::save_receipt(&transaction, &payload, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Reads one coherent snapshot, including the actual same-log high-water cursor.
    ///
    /// # Errors
    /// Returns an error for malformed persisted values or a model ID already bound to another scope.
    #[allow(clippy::needless_pass_by_value)]
    pub fn user_model_snapshot(
        &self,
        model: UserModelId,
        scope: ModelScope,
    ) -> Result<UserModelSnapshot, super::StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let event_cursor = super::current_cursor(&transaction)?;
            let snapshot = load_snapshot(&transaction, model, &scope, event_cursor)?;
            transaction.commit()?;
            Ok(snapshot)
        })
    }

    /// Reads a bounded evidence page against a fixed per-model evidence high-water.
    ///
    /// # Errors
    /// Returns `LimitExceeded` for invalid limits, oversized cursors, or a first episode that
    /// cannot fit the requested byte budget. Invalid query-bound cursors are rejected.
    #[allow(clippy::needless_pass_by_value, clippy::too_many_lines)]
    pub fn evidence_page(
        &self,
        model: UserModelId,
        scope: ModelScope,
        cursor: Option<EvidencePageCursor>,
        limit: usize,
        max_bytes: usize,
    ) -> Result<EvidenceEpisodePage, super::StoreError> {
        valid_page_limit(limit)?;
        valid_evidence_page_bytes(max_bytes)?;
        if let Some(cursor) = &cursor {
            validate_cursor_encoding(cursor)?;
            if cursor.model != model || cursor.scope != scope {
                return Err(super::StoreError::InvalidUserModelCursor);
            }
        }
        self.with_connection(|connection| {
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Deferred)?;
            let event_cursor = super::current_cursor(&transaction)?;
            let snapshot = load_snapshot(&transaction, model, &scope, event_cursor)?;
            let high_water = cursor
                .as_ref()
                .map_or(snapshot.evidence_cursor, |cursor| cursor.high_water);
            let after = cursor.as_ref().and_then(|cursor| cursor.after);
            if high_water > snapshot.evidence_cursor
                || after.is_some_and(|after| after > high_water)
            {
                return Err(super::StoreError::InvalidUserModelCursor);
            }
            if let Some(after) = after {
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM user_model_episodes WHERE model_id=?1 AND evidence_cursor=?2 AND evidence_cursor<=?3)",
                    params![model.to_string(), to_i64(after.get())?, to_i64(high_water.get())?],
                    |row| row.get(0),
                )?;
                if !exists {
                    return Err(super::StoreError::InvalidUserModelCursor);
                }
            }
            let query_limit = i64::try_from(limit.saturating_add(1))
                .map_err(|source| super::StoreError::caused(super::StoreError::LimitExceeded, source))?;
            let mut statement = transaction.prepare(
                "SELECT evidence_cursor,episode_json FROM user_model_episodes WHERE model_id=?1 AND evidence_cursor>?2 AND evidence_cursor<=?3 ORDER BY evidence_cursor LIMIT ?4",
            )?;
            let rows = statement.query_map(
                params![
                    model.to_string(),
                    to_i64(after.map_or(0, EvidenceCursor::get))?,
                    to_i64(high_water.get())?,
                    query_limit
                ],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )?;
            let mut candidates = Vec::new();
            for row in rows {
                let (sequence, json) = row?;
                candidates.push((
                    EvidenceCursor::new(
                        u64::try_from(sequence).map_err(|source| super::StoreError::caused(super::StoreError::MalformedRecord, source))?,
                    ),
                    serde_json::from_str::<EvidenceEpisode>(&json)?,
                ));
            }
            drop(statement);

            let mut episodes = Vec::new();
            let mut next = None;
            for (index, (sequence, episode)) in candidates.iter().enumerate() {
                if episodes.len() == limit {
                    next = Some(EvidencePageCursor {
                        model,
                        scope: scope.clone(),
                        high_water,
                        after: episodes.last().map(|(sequence, _)| *sequence),
                    });
                    break;
                }
                episodes.push((*sequence, episode.clone()));
                let candidate_next = (index + 1 < candidates.len()).then_some(EvidencePageCursor {
                    model,
                    scope: scope.clone(),
                    high_water,
                    after: Some(*sequence),
                });
                let page = EvidenceEpisodePage {
                    episodes: episodes.iter().map(|(_, episode)| episode.clone()).collect(),
                    high_water,
                    next: candidate_next.clone(),
                    event_cursor,
                };
                if serde_json::to_vec(&page)?.len() > max_bytes {
                    episodes.pop();
                    if episodes.is_empty() {
                        return Err(super::StoreError::LimitExceeded);
                    }
                    next = Some(EvidencePageCursor {
                        model,
                        scope: scope.clone(),
                        high_water,
                        after: episodes.last().map(|(sequence, _)| *sequence),
                    });
                    break;
                }
                next = candidate_next;
            }
            let has_more = next.is_some() || candidates.len() > episodes.len();
            if has_more && next.is_none() {
                next = Some(EvidencePageCursor {
                    model,
                    scope: scope.clone(),
                    high_water,
                    after: episodes.last().map(|(sequence, _)| *sequence),
                });
            }
            let page = EvidenceEpisodePage {
                episodes: episodes.into_iter().map(|(_, episode)| episode).collect(),
                high_water,
                next,
                event_cursor,
            };
            if serde_json::to_vec(&page)?.len() > max_bytes {
                return Err(super::StoreError::LimitExceeded);
            }
            transaction.commit()?;
            Ok(page)
        })
    }

    /// Reads only the requested evidence identities through the model's unique identity index.
    ///
    /// Removed or forgotten episodes are omitted. The result follows the caller's ID order.
    ///
    /// # Errors
    /// Returns `LimitExceeded` for an empty or oversized ID list, rejects duplicate IDs, and
    /// returns an error for a model bound to a different scope or malformed stored evidence.
    #[allow(clippy::needless_pass_by_value)]
    pub fn evidence_by_ids(
        &self,
        model: UserModelId,
        scope: ModelScope,
        ids: Vec<EvidenceEpisodeId>,
    ) -> Result<Vec<EvidenceEpisode>, super::StoreError> {
        if ids.is_empty() || ids.len() > 32 {
            return Err(super::StoreError::LimitExceeded);
        }
        let unique: BTreeSet<_> = ids.iter().copied().collect();
        if unique.len() != ids.len() {
            return Err(super::StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Deferred)?;
            let event_cursor = super::current_cursor(&transaction)?;
            let _snapshot = load_snapshot(&transaction, model, &scope, event_cursor)?;
            let mut values = Vec::with_capacity(ids.len() + 1);
            values.push(model.to_string());
            values.extend(ids.iter().map(ToString::to_string));
            let placeholders = (2..=values.len())
                .map(|index| format!("?{index}"))
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!(
                "SELECT episode_id,episode_json FROM user_model_episodes WHERE model_id=?1 AND episode_id IN ({placeholders})"
            );
            let mut statement = transaction.prepare(&sql)?;
            let rows = statement.query_map(rusqlite::params_from_iter(values.iter()), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            let mut found = HashMap::with_capacity(ids.len());
            for row in rows {
                let (id, json) = row?;
                let episode: EvidenceEpisode = serde_json::from_str(&json)?;
                found.insert(id, episode);
            }
            drop(statement);
            transaction.commit()?;
            Ok(ids
                .iter()
                .filter_map(|id| found.remove(&id.to_string()))
                .collect())
        })
    }

    /// Reads a bounded identity-stable source page at a pinned registration boundary.
    ///
    /// # Errors
    /// Returns `LimitExceeded` for an invalid page limit/cursor size and rejects cursors whose
    /// model, scope, high-water, or after-member does not match this query.
    #[allow(clippy::needless_pass_by_value)]
    pub fn model_sources_page(
        &self,
        model: UserModelId,
        scope: ModelScope,
        cursor: Option<ModelSourcePageCursor>,
        limit: usize,
    ) -> Result<ModelSourcePage, super::StoreError> {
        valid_page_limit(limit)?;
        if let Some(cursor) = &cursor {
            validate_cursor_encoding(cursor)?;
            if cursor.model != model || cursor.scope != scope {
                return Err(super::StoreError::InvalidUserModelCursor);
            }
        }
        self.with_connection(|connection| {
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Deferred)?;
            let event_cursor = super::current_cursor(&transaction)?;
            let snapshot = load_snapshot(&transaction, model, &scope, event_cursor)?;
            let high_water = cursor
                .as_ref()
                .map_or(snapshot.source_set_revision, |cursor| {
                    cursor.high_water_source_set_revision
                });
            let after = cursor.as_ref().and_then(|cursor| cursor.after);
            if high_water > snapshot.source_set_revision {
                return Err(super::StoreError::InvalidUserModelCursor);
            }
            if let Some(after) = after {
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM user_model_sources WHERE model_id=?1 AND source_id=?2 AND registered_revision<=?3)",
                    params![model.to_string(), after.to_string(), to_i64(high_water)?],
                    |row| row.get(0),
                )?;
                if !exists {
                    return Err(super::StoreError::InvalidUserModelCursor);
                }
            }
            let query_limit = i64::try_from(limit.saturating_add(1))
                .map_err(|source| super::StoreError::caused(super::StoreError::LimitExceeded, source))?;
            let mut statement = transaction.prepare(
                "SELECT source_json FROM user_model_sources WHERE model_id=?1 AND registered_revision<=?2 AND (?3 IS NULL OR source_id>?3) ORDER BY source_id LIMIT ?4",
            )?;
            let rows = statement.query_map(
                params![
                    model.to_string(),
                    to_i64(high_water)?,
                    after.map(|source| source.to_string()),
                    query_limit
                ],
                |row| row.get::<_, String>(0),
            )?;
            let mut sources = Vec::new();
            for row in rows {
                sources.push(serde_json::from_str::<ModelSource>(&row?)?);
            }
            drop(statement);
            let has_more = sources.len() > limit;
            sources.truncate(limit);
            let next = if has_more {
                sources.last().map(|source| ModelSourcePageCursor {
                    model,
                    scope: scope.clone(),
                    high_water_source_set_revision: high_water,
                    after: Some(source.id()),
                })
            } else {
                None
            };
            let page = ModelSourcePage {
                sources,
                source_set_revision: high_water,
                next,
                event_cursor,
            };
            transaction.commit()?;
            Ok(page)
        })
    }
}

fn to_i64(value: u64) -> Result<i64, super::StoreError> {
    i64::try_from(value)
        .map_err(|source| super::StoreError::caused(super::StoreError::LimitExceeded, source))
}
