mod registration;

use super::{AdvanceUserBehaviorCursorInput, UserBehaviorCursor, advance, to_i64};
use crate::{Store, StoreError};
use hull_core::{EventCursor, ModelScope, ModelSource, SourceStatus};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

impl Store {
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
                return Err(StoreError::UserModelNotAuthorized);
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
                checkpoint_revision: u64::try_from(checkpoint_revision)
                    .map_err(|error| StoreError::caused(StoreError::MalformedRecord, error))?,
                control_revision: u64::try_from(control_revision)
                    .map_err(|error| StoreError::caused(StoreError::MalformedRecord, error))?,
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
                return Err(StoreError::UserModelNotAuthorized);
            }
            let (_, _, _, controls, _) = super::read_state_controls(&transaction, input.model)?;
            if !controls.learn_enabled() {
                return Err(StoreError::UserModelNotAuthorized);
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
