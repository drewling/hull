use super::{
    AdvanceUserBehaviorCursorInput, RegisterModelSourceInput, UserBehaviorCursor, advance,
    authorize_actor, changed_receipt, empty_receipt, ensure_model, read_state_controls,
    require_model, to_i64,
};
use crate::{Store, StoreError, replay_receipt, save_receipt};
use hull_core::{
    Actor, EventCursor, ModelScope, ModelSource, ModelStateRevision, SourceStatus, UserModelEvent,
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
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &payload)? {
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
                    save_receipt(&transaction, &payload, &receipt)?;
                    transaction.commit()?;
                    return Ok(receipt);
                }
            }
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
            authorize_actor(&transaction, input.actor, None, &input.scope)?;
            if input.expected_state.get() == 0 {
                ensure_model(&transaction, input.model, &input.scope)?;
            } else {
                require_model(&transaction, input.model, &input.scope)?;
            }
            let (state, _, source_set, _, _) = read_state_controls(&transaction, input.model)?;
            if state != input.expected_state {
                return Err(StoreError::RevisionConflict);
            }
            let stored: Option<String> = transaction
                .query_row(
                    "SELECT source_json FROM user_model_sources WHERE model_id=?1 AND source_id=?2",
                    params![input.model.to_string(), input.source.id().to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(stored) = stored {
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
                        let receipt = empty_receipt(input.command_id);
                        save_receipt(&transaction, &payload, &receipt)?;
                        transaction.commit()?;
                        return Ok(receipt);
                    }
                    SourceStatus::Removed if input.reactivate_removed => {}
                    SourceStatus::Removed => return Err(StoreError::ControlBlocked),
                    SourceStatus::Active => return Err(StoreError::ControlBlocked),
                }
            }
            let head: i64 = transaction.query_row(
                "SELECT COALESCE(MAX(cursor),0) FROM events WHERE project_id=?1",
                [project.to_string()],
                |row| row.get(0),
            )?;
            let head = EventCursor::new(
                u64::try_from(head).map_err(|source| {
                    StoreError::caused(StoreError::MalformedRecord, source)
                })?,
            );
            let next_state = advance(state.get())?;
            let next_source_set = advance(source_set)?;
            let source_json = serde_json::to_string(&input.source)?;
            if stored.is_some() {
                transaction.execute(
                    "UPDATE user_model_sources SET source_json=?3,registered_revision=?4 WHERE model_id=?1 AND source_id=?2",
                    params![
                        input.model.to_string(),
                        input.source.id().to_string(),
                        source_json,
                        to_i64(next_source_set)?,
                    ],
                )?;
                transaction.execute(
                    "INSERT INTO user_behavior_cursors(project_id,model_id,source_id,checkpoint_cursor,enable_cursor,checkpoint_revision,control_revision) VALUES(?1,?2,?3,?4,?4,0,?5) ON CONFLICT(project_id,model_id,source_id) DO UPDATE SET checkpoint_cursor=excluded.checkpoint_cursor,enable_cursor=excluded.enable_cursor,checkpoint_revision=0,control_revision=MAX(user_behavior_cursors.control_revision+1,excluded.control_revision)",
                    params![
                        project.to_string(),
                        input.model.to_string(),
                        input.source.id().to_string(),
                        to_i64(head.get())?,
                        to_i64(next_source_set)?,
                    ],
                )?;
            } else {
                transaction.execute(
                    "INSERT INTO user_model_sources(model_id,source_id,registered_revision,source_json) VALUES(?1,?2,?3,?4)",
                    params![
                        input.model.to_string(),
                        input.source.id().to_string(),
                        to_i64(next_source_set)?,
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
                        to_i64(next_source_set)?,
                    ],
                )?;
            }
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
            save_receipt(&transaction, &payload, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Reads the durable cursor for one active project-scoped source.
    ///
    /// # Errors
    /// Returns a recoverable missing-cursor error rather than inferring cursor zero.
    pub fn user_behavior_cursor(
        &self,
        project: hull_core::ProjectId,
        model: hull_core::UserModelId,
        source: hull_core::ModelSourceId,
    ) -> Result<UserBehaviorCursor, StoreError> {
        self.with_connection(|connection| {
            let stored_scope: Option<String> = connection
                .query_row(
                    "SELECT scope_json FROM user_model_aggregates WHERE model_id=?1",
                    [model.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(stored_scope) = stored_scope else {
                return Err(StoreError::UserModelNotFound);
            };
            let stored_scope: ModelScope = serde_json::from_str(&stored_scope)?;
            if stored_scope != ModelScope::Project(project) {
                return Err(StoreError::UserModelScopeConflict);
            }
            let row: Option<(i64, i64, i64, i64)> = connection
                .query_row(
                    "SELECT checkpoint_cursor,enable_cursor,checkpoint_revision,control_revision FROM user_behavior_cursors WHERE project_id=?1 AND model_id=?2 AND source_id=?3",
                    params![project.to_string(), model.to_string(), source.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((checkpoint, enable, checkpoint_revision, control_revision)) = row else {
                return Err(StoreError::UserBehaviorCursorMissing);
            };
            let stored_source: String = connection.query_row(
                "SELECT source_json FROM user_model_sources WHERE model_id=?1 AND source_id=?2",
                params![model.to_string(), source.to_string()],
                |row| row.get(0),
            )?;
            let source_record: ModelSource = serde_json::from_str(&stored_source)?;
            if source_record.status() != SourceStatus::Active
                || source_record.scope() != &ModelScope::Project(project)
            {
                return Err(StoreError::ControlBlocked);
            }
            Ok(UserBehaviorCursor {
                project,
                model,
                source,
                checkpoint_cursor: EventCursor::new(u64::try_from(checkpoint).map_err(|error| {
                    StoreError::caused(StoreError::MalformedRecord, error)
                })?),
                enable_cursor: EventCursor::new(u64::try_from(enable).map_err(|error| {
                    StoreError::caused(StoreError::MalformedRecord, error)
                })?),
                checkpoint_revision: u64::try_from(checkpoint_revision).map_err(|error| {
                    StoreError::caused(StoreError::MalformedRecord, error)
                })?,
                control_revision: u64::try_from(control_revision).map_err(|error| {
                    StoreError::caused(StoreError::MalformedRecord, error)
                })?,
            })
        })
    }

    /// Advances a completed project-journal scan if neither its checkpoint nor eligibility changed.
    ///
    /// # Errors
    /// Returns a revision conflict for stale or backward progress and a missing-cursor error if
    /// registration/removal raced the worker.
    pub fn advance_user_behavior_cursor(
        &self,
        input: AdvanceUserBehaviorCursorInput,
    ) -> Result<UserBehaviorCursor, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            super::require_model(
                &transaction,
                input.model,
                &ModelScope::Project(input.project),
            )?;
            let row: Option<(i64, i64, i64, i64)> = transaction
                .query_row(
                    "SELECT checkpoint_cursor,enable_cursor,checkpoint_revision,control_revision FROM user_behavior_cursors WHERE project_id=?1 AND model_id=?2 AND source_id=?3",
                    params![input.project.to_string(), input.model.to_string(), input.source.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((checkpoint, enable, checkpoint_revision, control_revision)) = row else {
                return Err(StoreError::UserBehaviorCursorMissing);
            };
            let checkpoint = u64::try_from(checkpoint)
                .map_err(|error| StoreError::caused(StoreError::MalformedRecord, error))?;
            let enable = u64::try_from(enable)
                .map_err(|error| StoreError::caused(StoreError::MalformedRecord, error))?;
            let checkpoint_revision = u64::try_from(checkpoint_revision)
                .map_err(|error| StoreError::caused(StoreError::MalformedRecord, error))?;
            let control_revision = u64::try_from(control_revision)
                .map_err(|error| StoreError::caused(StoreError::MalformedRecord, error))?;
            if checkpoint_revision != input.expected_checkpoint_revision
                || control_revision != input.expected_control_revision
                || input.checkpoint_cursor.get() < checkpoint
                || input.checkpoint_cursor.get() < enable
            {
                return Err(StoreError::RevisionConflict);
            }
            let source_json: String = transaction.query_row(
                "SELECT source_json FROM user_model_sources WHERE model_id=?1 AND source_id=?2",
                params![input.model.to_string(), input.source.to_string()],
                |row| row.get(0),
            )?;
            let source: ModelSource = serde_json::from_str(&source_json)?;
            if source.status() != SourceStatus::Active
                || source.scope() != &ModelScope::Project(input.project)
                || !source.permissions().learn()
            {
                return Err(StoreError::ControlBlocked);
            }
            let (_, _, _, controls, _) = super::read_state_controls(&transaction, input.model)?;
            if !controls.learn_enabled() {
                return Err(StoreError::ControlBlocked);
            }
            let project_head: i64 = transaction.query_row(
                "SELECT COALESCE(MAX(cursor),0) FROM events WHERE project_id=?1",
                [input.project.to_string()],
                |row| row.get(0),
            )?;
            let project_head = u64::try_from(project_head)
                .map_err(|error| StoreError::caused(StoreError::MalformedRecord, error))?;
            if input.checkpoint_cursor.get() > project_head {
                return Err(StoreError::RevisionConflict);
            }
            let next_checkpoint_revision = if input.checkpoint_cursor.get() > checkpoint {
                let next_revision = advance(checkpoint_revision)?;
                let changed = transaction.execute(
                    "UPDATE user_behavior_cursors SET checkpoint_cursor=?4,checkpoint_revision=?5 WHERE project_id=?1 AND model_id=?2 AND source_id=?3 AND checkpoint_revision=?6 AND control_revision=?7",
                    params![
                        input.project.to_string(),
                        input.model.to_string(),
                        input.source.to_string(),
                        to_i64(input.checkpoint_cursor.get())?,
                        to_i64(next_revision)?,
                        to_i64(input.expected_checkpoint_revision)?,
                        to_i64(input.expected_control_revision)?,
                    ],
                )?;
                if changed != 1 {
                    return Err(StoreError::RevisionConflict);
                }
                Some(next_revision)
            } else {
                None
            };
            transaction.commit()?;
            Ok(UserBehaviorCursor {
                project: input.project,
                model: input.model,
                source: input.source,
                checkpoint_cursor: input.checkpoint_cursor,
                enable_cursor: EventCursor::new(enable),
                checkpoint_revision: next_checkpoint_revision.unwrap_or(checkpoint_revision),
                control_revision,
            })
        })
    }
}

fn same_registration(stored: &ModelSource, requested: &ModelSource) -> bool {
    stored.id() == requested.id()
        && stored.scope() == requested.scope()
        && stored.revision() == requested.revision()
        && stored.parser_version() == requested.parser_version()
        && stored.permissions() == requested.permissions()
        && stored.status() == requested.status()
}
