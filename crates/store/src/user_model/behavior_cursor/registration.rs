use super::super::{
    RegisterModelSourceInput, advance, authorize_actor, changed_receipt, empty_receipt,
    ensure_model, read_state_controls, require_model, to_i64,
};
use crate::{Store, StoreError, replay_receipt, save_receipt};
use hull_core::{
    Actor, ContentHash, EventCursor, ModelScope, ModelSource, ModelStateRevision, SourceStatus,
    UserModelEvent,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

impl Store {
    /// Registers or explicitly reactivates a project learning source before answers are committed.
    ///
    /// The cursor boundary is captured in this transaction before the caller appends an answer.
    /// Replaying a receipt never resets an existing cursor. Removed sources get a fresh cursor.
    ///
    /// # Errors
    /// Returns an error for an invalid actor, scope, source, stale model state, or missing schema.
    pub fn register_model_source(
        &self,
        input: RegisterModelSourceInput,
    ) -> Result<crate::CommitReceipt, StoreError> {
        let payload = crate::payload_hash("register_model_source", &input)?;
        self.with_connection(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            register_model_source_in_transaction(transaction, &input, &payload)
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ExistingRegistration {
    Missing,
    ActiveSame,
    Removed,
}

fn register_model_source_in_transaction(
    transaction: rusqlite::Transaction<'_>,
    input: &RegisterModelSourceInput,
    payload: &ContentHash,
) -> Result<crate::CommitReceipt, StoreError> {
    if let Some(receipt) = replay_receipt(&transaction, input.command_id, payload)? {
        transaction.commit()?;
        return Ok(receipt);
    }
    if let Some(answer_command) = input.before_answer {
        let answer_already_committed: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM receipts WHERE command_id=?1)",
            [answer_command.to_string()],
            |row| row.get(0),
        )?;
        if answer_already_committed {
            let receipt = empty_receipt(input.command_id);
            save_receipt(&transaction, payload, &receipt)?;
            transaction.commit()?;
            return Ok(receipt);
        }
    }
    let (project, state, source_set) = validate_registration(&transaction, input)?;
    let existing = existing_registration(&transaction, project, input)?;
    if existing == ExistingRegistration::ActiveSame {
        let receipt = empty_receipt(input.command_id);
        save_receipt(&transaction, payload, &receipt)?;
        transaction.commit()?;
        return Ok(receipt);
    }
    let head: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(cursor),0) FROM events WHERE project_id=?1",
        [project.to_string()],
        |row| row.get(0),
    )?;
    let head = EventCursor::new(
        u64::try_from(head)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
    );
    let next_state = advance(state)?;
    let next_source_set = advance(source_set)?;
    persist_source_registration(
        &transaction,
        project,
        input,
        head,
        next_source_set,
        existing == ExistingRegistration::Removed,
    )?;
    transaction.execute(
        "UPDATE user_model_aggregates SET state_revision=?2,source_set_revision=?3,last_actor_json=?4 WHERE model_id=?1",
        params![
            input.model.to_string(),
            to_i64(next_state)?,
            to_i64(next_source_set)?,
            serde_json::to_string(&input.actor)?,
        ],
    )?;
    let receipt = changed_receipt(
        &transaction,
        input.command_id,
        input.actor,
        input.model,
        &input.scope,
        ModelStateRevision::new(next_state),
        UserModelEvent::ModelSourceRegistered {
            source: input.source.id(),
        },
    )?;
    save_receipt(&transaction, payload, &receipt)?;
    transaction.commit()?;
    Ok(receipt)
}

fn validate_registration(
    transaction: &rusqlite::Transaction<'_>,
    input: &RegisterModelSourceInput,
) -> Result<(hull_core::ProjectId, u64, u64), StoreError> {
    let ModelScope::Project(project) = &input.scope else {
        return Err(StoreError::UserModelNotAuthorized);
    };
    let project = *project;
    if input.actor != Actor::User
        || input.source.status() != SourceStatus::Active
        || input.source.scope() != &ModelScope::Project(project)
    {
        return Err(StoreError::UserModelNotAuthorized);
    }
    authorize_actor(transaction, input.actor, None, &input.scope)?;
    if input.expected_state.get() == 0 {
        ensure_model(transaction, input.model, &input.scope)?;
    } else {
        require_model(transaction, input.model, &input.scope)?;
    }
    let (state, _, source_set, _, _) = read_state_controls(transaction, input.model)?;
    if state != input.expected_state {
        return Err(StoreError::RevisionConflict);
    }
    Ok((project, state.get(), source_set))
}

fn existing_registration(
    transaction: &rusqlite::Transaction<'_>,
    project: hull_core::ProjectId,
    input: &RegisterModelSourceInput,
) -> Result<ExistingRegistration, StoreError> {
    let stored: Option<String> = transaction
        .query_row(
            "SELECT source_json FROM user_model_sources WHERE model_id=?1 AND source_id=?2",
            params![input.model.to_string(), input.source.id().to_string()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(stored) = stored else {
        return Ok(ExistingRegistration::Missing);
    };
    let stored_source: ModelSource = serde_json::from_str(&stored)?;
    match stored_source.status() {
        SourceStatus::Active if same_registration(&stored_source, &input.source) => {
            let cursor_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM user_behavior_cursors WHERE project_id=?1 AND model_id=?2 AND source_id=?3)",
                params![project.to_string(), input.model.to_string(), input.source.id().to_string()],
                |row| row.get(0),
            )?;
            if !cursor_exists {
                return Err(StoreError::UserBehaviorCursorMissing);
            }
            Ok(ExistingRegistration::ActiveSame)
        }
        SourceStatus::Removed if input.reactivate_removed => Ok(ExistingRegistration::Removed),
        SourceStatus::Removed | SourceStatus::Active => Err(StoreError::ControlBlocked),
    }
}

fn persist_source_registration(
    transaction: &rusqlite::Transaction<'_>,
    project: hull_core::ProjectId,
    input: &RegisterModelSourceInput,
    head: EventCursor,
    source_set_revision: u64,
    reactivating: bool,
) -> Result<(), StoreError> {
    let source_json = serde_json::to_string(&input.source)?;
    if reactivating {
        transaction.execute(
            "UPDATE user_model_sources SET source_json=?3,registered_revision=?4 WHERE model_id=?1 AND source_id=?2",
            params![
                input.model.to_string(),
                input.source.id().to_string(),
                source_json,
                to_i64(source_set_revision)?,
            ],
        )?;
        transaction.execute(
            "INSERT INTO user_behavior_cursors(project_id,model_id,source_id,checkpoint_cursor,enable_cursor,checkpoint_revision,control_revision) VALUES(?1,?2,?3,?4,?4,0,?5) ON CONFLICT(project_id,model_id,source_id) DO UPDATE SET checkpoint_cursor=excluded.checkpoint_cursor,enable_cursor=excluded.enable_cursor,checkpoint_revision=0,control_revision=MAX(user_behavior_cursors.control_revision+1,excluded.control_revision)",
            params![
                project.to_string(),
                input.model.to_string(),
                input.source.id().to_string(),
                to_i64(head.get())?,
                to_i64(source_set_revision)?,
            ],
        )?;
    } else {
        transaction.execute(
            "INSERT INTO user_model_sources(model_id,source_id,registered_revision,source_json) VALUES(?1,?2,?3,?4)",
            params![
                input.model.to_string(),
                input.source.id().to_string(),
                to_i64(source_set_revision)?,
                source_json,
            ],
        )?;
        transaction.execute(
            "INSERT INTO user_behavior_cursors(project_id,model_id,source_id,checkpoint_cursor,enable_cursor,checkpoint_revision,control_revision) VALUES(?1,?2,?3,?4,?4,0,?5)",
            params![
                project.to_string(),
                input.model.to_string(),
                input.source.id().to_string(),
                to_i64(head.get())?,
                to_i64(source_set_revision)?,
            ],
        )?;
    }
    Ok(())
}

fn same_registration(stored: &ModelSource, requested: &ModelSource) -> bool {
    stored.id() == requested.id()
        && stored.scope() == requested.scope()
        && stored.revision() == requested.revision()
        && stored.parser_version() == requested.parser_version()
        && stored.permissions() == requested.permissions()
        && stored.status() == requested.status()
}
