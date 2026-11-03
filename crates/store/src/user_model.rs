use super::{
    CommitReceipt, StoreError, append_event_with_scope, current_cursor, next_aggregate_version,
    replay_receipt, save_receipt,
};
use hull_core::{
    Actor, AggregateId, AttemptState, CommandId, DomainEvent, EventCursor, EventEnvelope,
    EvidenceCursor, EvidenceEpisode, EvidenceTrust, JournalScope, LearningControls, ModelScope,
    ModelSource, ModelSourceId, ModelStateRevision, OwnerFence, ProjectId, SourceStatus,
    UserModelChange, UserModelEvent, UserModelId, UserModelProposal, UserModelRevision,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

mod behavior_cursor;
mod commands;
mod queries;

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

/// Explicit registration of a project-scoped learning source before eligible answers are committed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RegisterModelSourceInput {
    /// Idempotency command identity.
    pub command_id: CommandId,
    /// Only the user can establish source eligibility.
    pub actor: Actor,
    /// Model identity.
    pub model: UserModelId,
    /// Project scope for the source and journal cursor.
    pub scope: ModelScope,
    /// Model state observed before registration.
    pub expected_state: ModelStateRevision,
    /// When present, registration is skipped if this answer command already committed.
    pub before_answer: Option<CommandId>,
    /// Whether a tombstoned source may be explicitly reactivated by this command.
    pub reactivate_removed: bool,
    /// Active source to create or explicitly reactivate.
    pub source: ModelSource,
}

/// Persisted checkpoint and eligibility fence for one project/model/source consumer.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UserBehaviorCursor {
    /// Project journal being consumed.
    pub project: ProjectId,
    /// Model identity.
    pub model: UserModelId,
    /// Registered source identity.
    pub source: ModelSourceId,
    /// Exclusive journal position through which processing completed.
    pub checkpoint_cursor: EventCursor,
    /// Exclusive boundary before which answers are not eligible for learning.
    pub enable_cursor: EventCursor,
    /// Compare-and-swap version for checkpoint writers.
    pub checkpoint_revision: u64,
    /// Changes whenever source/model learning eligibility changes.
    pub control_revision: u64,
}

/// CAS update for a single source's exclusive project-journal checkpoint.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AdvanceUserBehaviorCursorInput {
    /// Project/model/source cursor identity.
    pub project: ProjectId,
    /// Model identity.
    pub model: UserModelId,
    /// Source identity.
    pub source: ModelSourceId,
    /// Checkpoint revision read by the worker.
    pub expected_checkpoint_revision: u64,
    /// Eligibility revision read by the worker.
    pub expected_control_revision: u64,
    /// New exclusive project-journal position.
    pub checkpoint_cursor: EventCursor,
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
    const MAX_EPISODES: usize = 1_000;
    // Each imported source must carry at least one episode, so the episode bound also caps files.
    const MAX_SOURCES: usize = MAX_EPISODES;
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

fn to_i64(value: u64) -> Result<i64, super::StoreError> {
    i64::try_from(value)
        .map_err(|source| super::StoreError::caused(super::StoreError::LimitExceeded, source))
}
