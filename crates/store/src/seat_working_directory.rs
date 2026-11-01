use super::{
    Actor, AggregateId, CommandId, CommitReceipt, DomainEvent, ProjectId, ProjectOperationRef,
    ProjectRelativePath, Scope, SeatId, SeatWorkingDirectory, Store, StoreError,
    TransactionBehavior, append_event, next_aggregate_version, payload_hash, replay_receipt,
    save_receipt,
};
use rusqlite::{Connection, OptionalExtension, params};

/// Original result of a seat working-directory command, stable under command replay.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SeatWorkingDirectoryReceipt {
    pub receipt: CommitReceipt,
    pub working_directory: SeatWorkingDirectory,
}

impl Store {
    /// Reads the durable working-directory preference for a project seat.
    ///
    /// An absent path selects the registered project root. Store does not resolve the path or
    /// inspect the project filesystem.
    ///
    /// # Errors
    /// Returns `SeatNotFound` when the exact project/seat pair does not exist, or a storage or
    /// malformed-record error when the persisted value cannot be read.
    pub fn seat_working_directory(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<SeatWorkingDirectory, StoreError> {
        self.with_connection(|connection| load_working_directory(connection, project, seat))
    }

    /// Replays an earlier working-directory request without inspecting the project filesystem.
    ///
    /// # Errors
    /// Returns an error when the operation does not authorize this project, the command ID was
    /// reused with another payload, or the persisted receipt/event cannot be decoded.
    pub fn replay_seat_working_directory_change(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_revision: u64,
        path: Option<&ProjectRelativePath>,
        operation: &ProjectOperationRef,
    ) -> Result<Option<SeatWorkingDirectoryReceipt>, StoreError> {
        if operation.project() != project {
            return Err(StoreError::InvalidOperationPermit);
        }
        let _operation_use = operation.enter(self, project)?;
        let command_hash = working_directory_command_hash(project, seat, expected_revision, path)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let Some(receipt) =
                replay_receipt::<CommitReceipt>(&transaction, command_id, &command_hash)?
            else {
                transaction.commit()?;
                return Ok(None);
            };
            let working_directory =
                working_directory_from_command(&transaction, command_id, project, seat)?;
            transaction.commit()?;
            Ok(Some(SeatWorkingDirectoryReceipt {
                receipt,
                working_directory,
            }))
        })
    }

    /// Saves or clears a seat's project-relative working-directory preference with CAS semantics.
    ///
    /// Runtime owns filesystem resolution and authorization. This method persists only the typed
    /// relative path and its revision.
    ///
    /// # Errors
    /// Returns an error when the operation does not authorize this project, the seat is outside
    /// the project, the expected revision is stale, the command ID conflicts, or persistence fails.
    pub fn set_seat_working_directory(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_revision: u64,
        path: Option<ProjectRelativePath>,
        operation: &ProjectOperationRef,
    ) -> Result<SeatWorkingDirectoryReceipt, StoreError> {
        if operation.project() != project {
            return Err(StoreError::InvalidOperationPermit);
        }
        let _operation_use = operation.enter(self, project)?;
        let command_hash =
            working_directory_command_hash(project, seat, expected_revision, path.as_ref())?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) =
                replay_receipt::<CommitReceipt>(&transaction, command_id, &command_hash)?
            {
                let working_directory =
                    working_directory_from_command(&transaction, command_id, project, seat)?;
                transaction.commit()?;
                return Ok(SeatWorkingDirectoryReceipt {
                    receipt,
                    working_directory,
                });
            }

            let current = load_working_directory(&transaction, project, seat)?;
            if current.revision != expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            let revision = current
                .revision
                .checked_add(1)
                .ok_or(StoreError::MalformedRecord)?;
            let revision_sql = i64::try_from(revision)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let path_text = path.as_ref().map(ProjectRelativePath::as_str);
            let changed = transaction.execute(
                "UPDATE seats SET working_directory_revision=?3,working_directory_path=?4
                 WHERE project_id=?1 AND id=?2",
                params![
                    project.to_string(),
                    seat.to_string(),
                    revision_sql,
                    path_text
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::SeatNotFound);
            }

            let working_directory = SeatWorkingDirectory {
                project,
                seat,
                revision,
                path,
            };
            let scope = Scope::new(project, None, None)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let aggregate_version =
                next_aggregate_version(&transaction, "seat", &seat.to_string())?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Seat(seat),
                aggregate_version,
                command_id,
                Actor::User,
                DomainEvent::SeatWorkingDirectoryChanged {
                    seat,
                    revision,
                    path: working_directory.path.clone(),
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: None,
                queue_item: None,
            };
            save_receipt(&transaction, &command_hash, &receipt)?;
            transaction.commit()?;
            Ok(SeatWorkingDirectoryReceipt {
                receipt,
                working_directory,
            })
        })
    }
}

fn working_directory_command_hash(
    project: ProjectId,
    seat: SeatId,
    expected_revision: u64,
    path: Option<&ProjectRelativePath>,
) -> Result<hull_core::ContentHash, StoreError> {
    payload_hash(
        "seat.working_directory.change.v1",
        &(project, seat, expected_revision, path),
    )
}

fn load_working_directory(
    connection: &Connection,
    project: ProjectId,
    seat: SeatId,
) -> Result<SeatWorkingDirectory, StoreError> {
    let row: Option<(i64, Option<String>)> = connection
        .query_row(
            "SELECT working_directory_revision,working_directory_path
             FROM seats WHERE project_id=?1 AND id=?2",
            params![project.to_string(), seat.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((revision, path)) = row else {
        return Err(StoreError::SeatNotFound);
    };
    let revision = u64::try_from(revision)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let path = path
        .map(ProjectRelativePath::new)
        .transpose()
        .map_err(|_| StoreError::MalformedRecord)?;
    Ok(SeatWorkingDirectory {
        project,
        seat,
        revision,
        path,
    })
}

fn working_directory_from_command(
    connection: &Connection,
    command_id: CommandId,
    project: ProjectId,
    seat: SeatId,
) -> Result<SeatWorkingDirectory, StoreError> {
    let event_json: Option<String> = connection
        .query_row(
            "SELECT payload FROM events
             WHERE project_id=?1 AND json_extract(payload,'$.correlation')=?2
               AND json_extract(payload,'$.aggregate.kind')='seat'
               AND json_extract(payload,'$.aggregate.id')=?3
               AND json_extract(payload,'$.event.kind')='seat_working_directory_changed'
             ORDER BY cursor DESC LIMIT 1",
            params![
                project.to_string(),
                command_id.to_string(),
                seat.to_string()
            ],
            |row| row.get(0),
        )
        .optional()?;
    let Some(event_json) = event_json else {
        return Err(StoreError::MalformedRecord);
    };
    let envelope: hull_core::EventEnvelope = serde_json::from_str(&event_json)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let DomainEvent::SeatWorkingDirectoryChanged {
        seat: event_seat,
        revision,
        path,
    } = envelope.event
    else {
        return Err(StoreError::MalformedRecord);
    };
    if event_seat != seat
        || envelope.scope.project() != Some(project)
        || envelope.aggregate != AggregateId::Seat(seat)
        || envelope.correlation != command_id
    {
        return Err(StoreError::MalformedRecord);
    }
    Ok(SeatWorkingDirectory {
        project,
        seat,
        revision,
        path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn working_directory_change_replays_original_result_and_survives_clear_and_reopen() {
        let directory = TempDir::new().unwrap();
        let database = directory.path().join("hull.sqlite3");
        let project = ProjectId::new();
        let seat = SeatId::new();
        let first_command = CommandId::new();
        let first_path = ProjectRelativePath::new("apps/api").unwrap();
        let store = Store::open(&database).unwrap();
        store
            .create_project(CommandId::new(), project, "Working directory")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Worker", "worker")
            .unwrap();

        let initial = store.seat_working_directory(project, seat).unwrap();
        assert_eq!(initial.revision, 0);
        assert_eq!(initial.path, None);
        let operation = store.begin_project_operation(project).unwrap();
        let first = store
            .set_seat_working_directory(
                first_command,
                project,
                seat,
                initial.revision,
                Some(first_path.clone()),
                &operation.as_ref(),
            )
            .unwrap();
        assert_eq!(first.working_directory.revision, 1);
        assert_eq!(first.working_directory.path, Some(first_path));
        operation.complete_without_generation(&store).unwrap();

        let operation = store.begin_project_operation(project).unwrap();
        let second = store
            .set_seat_working_directory(
                CommandId::new(),
                project,
                seat,
                first.working_directory.revision,
                Some(ProjectRelativePath::new("apps/web").unwrap()),
                &operation.as_ref(),
            )
            .unwrap();
        operation.complete_without_generation(&store).unwrap();

        let operation = store.begin_project_operation(project).unwrap();
        let setter_replay = store
            .set_seat_working_directory(
                first_command,
                project,
                seat,
                initial.revision,
                first.working_directory.path.clone(),
                &operation.as_ref(),
            )
            .unwrap();
        assert_eq!(setter_replay, first);
        let replay = store
            .replay_seat_working_directory_change(
                first_command,
                project,
                seat,
                initial.revision,
                first.working_directory.path.as_ref(),
                &operation.as_ref(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(replay, first);
        operation.complete_without_generation(&store).unwrap();

        let operation = store.begin_project_operation(project).unwrap();
        let cleared = store
            .set_seat_working_directory(
                CommandId::new(),
                project,
                seat,
                second.working_directory.revision,
                None,
                &operation.as_ref(),
            )
            .unwrap();
        assert_eq!(cleared.working_directory.revision, 3);
        assert_eq!(cleared.working_directory.path, None);
        operation.complete_without_generation(&store).unwrap();
        drop(store);

        let reopened = Store::open(&database).unwrap();
        assert_eq!(
            reopened.seat_working_directory(project, seat).unwrap(),
            cleared.working_directory
        );
    }

    #[test]
    fn working_directory_rejects_wrong_scope_stale_revision_and_malformed_path() {
        let directory = TempDir::new().unwrap();
        let database = directory.path().join("hull.sqlite3");
        let store = Store::open(&database).unwrap();
        let project = ProjectId::new();
        let other_project = ProjectId::new();
        let seat = SeatId::new();
        store
            .create_project(CommandId::new(), project, "Scoped")
            .unwrap();
        store
            .create_project(CommandId::new(), other_project, "Other")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Worker", "worker")
            .unwrap();
        assert!(matches!(
            store.seat_working_directory(other_project, seat),
            Err(StoreError::SeatNotFound)
        ));

        let wrong_scope_operation = store.begin_project_operation(other_project).unwrap();
        assert!(matches!(
            store.set_seat_working_directory(
                CommandId::new(),
                project,
                seat,
                0,
                None,
                &wrong_scope_operation.as_ref(),
            ),
            Err(StoreError::InvalidOperationPermit)
        ));
        wrong_scope_operation
            .complete_without_generation(&store)
            .unwrap();

        let wrong_membership_operation = store.begin_project_operation(other_project).unwrap();
        assert!(matches!(
            store.set_seat_working_directory(
                CommandId::new(),
                other_project,
                seat,
                0,
                None,
                &wrong_membership_operation.as_ref(),
            ),
            Err(StoreError::SeatNotFound)
        ));
        wrong_membership_operation
            .complete_without_generation(&store)
            .unwrap();

        let operation = store.begin_project_operation(project).unwrap();
        let path = ProjectRelativePath::new("src").unwrap();
        let changed = store
            .set_seat_working_directory(
                CommandId::new(),
                project,
                seat,
                0,
                Some(path),
                &operation.as_ref(),
            )
            .unwrap();
        assert!(matches!(
            store.set_seat_working_directory(
                CommandId::new(),
                project,
                seat,
                0,
                None,
                &operation.as_ref(),
            ),
            Err(StoreError::RevisionConflict)
        ));
        operation.complete_without_generation(&store).unwrap();

        store
            .with_connection(|connection| {
                connection.execute(
                    "UPDATE seats SET working_directory_path='../outside'
                 WHERE project_id=?1 AND id=?2",
                    params![project.to_string(), seat.to_string()],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(matches!(
            store.seat_working_directory(project, seat),
            Err(StoreError::MalformedRecord)
        ));
        assert_eq!(changed.working_directory.revision, 1);
    }

    #[test]
    fn schema_48_seats_migrate_with_no_saved_working_directory() {
        let directory = TempDir::new().unwrap();
        let database = directory.path().join("hull.sqlite3");
        let project = ProjectId::new();
        let seat = SeatId::new();
        {
            let store = Store::open(&database).unwrap();
            store
                .create_project(CommandId::new(), project, "Migration")
                .unwrap();
            store
                .create_seat(CommandId::new(), project, seat, "Worker", "worker")
                .unwrap();
        }

        let connection = Connection::open(&database).unwrap();
        connection
            .execute_batch(
                "ALTER TABLE seats DROP COLUMN working_directory_path;
                 ALTER TABLE seats DROP COLUMN working_directory_revision;
                 PRAGMA user_version=48;",
            )
            .unwrap();
        drop(connection);

        let migrated = Store::open(&database).unwrap();
        assert_eq!(
            migrated.seat_working_directory(project, seat).unwrap(),
            SeatWorkingDirectory {
                project,
                seat,
                revision: 0,
                path: None,
            }
        );
        let version: i64 = migrated
            .with_connection(|connection| {
                Ok(connection.pragma_query_value(None, "user_version", |row| row.get(0))?)
            })
            .unwrap();
        assert_eq!(version, super::super::CURRENT_SCHEMA_VERSION);
    }
}
