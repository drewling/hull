use super::{
    Actor, AggregateId, AttemptId, CommandId, CommitReceipt, DomainEvent, OwnerFence, ProjectId,
    ProjectOperationRef, ProjectRelativePath, RunId, Scope, SeatId, SeatWorkingDirectory, Store,
    StoreError, TransactionBehavior, append_event, next_aggregate_version, payload_hash,
    replay_receipt, save_receipt,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

struct WorkingDirectoryChange<'a> {
    command_id: CommandId,
    command_hash: &'a hull_core::ContentHash,
    project: ProjectId,
    seat: SeatId,
    expected_revision: u64,
    path: Option<ProjectRelativePath>,
    actor: Actor,
}

/// Original result of a seat working-directory command, stable under command replay.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SeatWorkingDirectoryReceipt {
    pub receipt: CommitReceipt,
    pub working_directory: SeatWorkingDirectory,
}

/// Changes a seat's working directory on behalf of one active, owner-fenced run attempt.
///
/// The project is derived from the operation permit and the target seat from `fence`, so callers
/// cannot redirect an agent mutation to another project or seat.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SetSeatWorkingDirectoryForRunInput {
    pub command_id: CommandId,
    pub run: RunId,
    pub attempt: AttemptId,
    pub fence: OwnerFence,
    pub expected_revision: u64,
    pub path: Option<ProjectRelativePath>,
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
    /// Runtime owns filesystem resolution and user authorization. This method enforces the
    /// operation's project scope and persists only the typed relative path and its revision.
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
            set_working_directory_in_transaction(
                transaction,
                WorkingDirectoryChange {
                    command_id,
                    command_hash: &command_hash,
                    project,
                    seat,
                    expected_revision,
                    path,
                    actor: Actor::User,
                },
            )
        })
    }

    /// Looks up a prior run-bound working-directory command without changing state.
    ///
    /// Call this before Runtime validates the path against the filesystem. It validates the
    /// operation, active run attempt, owner fence, and source handoff before inspecting the
    /// receipt, so an old owner cannot use replay to bypass current authorization.
    ///
    /// # Errors
    /// Returns an error when the operation/run/fence is invalid, the attempt has been handed off,
    /// the command ID conflicts, or the persisted receipt/event cannot be decoded.
    pub fn replay_seat_working_directory_for_run(
        &self,
        input: &SetSeatWorkingDirectoryForRunInput,
        operation: &ProjectOperationRef,
    ) -> Result<Option<SeatWorkingDirectoryReceipt>, StoreError> {
        let _operation_use = operation.enter_run(self, input.run)?;
        let project = operation.project();
        let command_hash = working_directory_run_command_hash(project, input)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_working_directory_run(&transaction, input, project)?;
            let Some(receipt) =
                replay_receipt::<CommitReceipt>(&transaction, input.command_id, &command_hash)?
            else {
                transaction.commit()?;
                return Ok(None);
            };
            let working_directory = working_directory_from_command(
                &transaction,
                input.command_id,
                project,
                input.fence.seat,
            )?;
            transaction.commit()?;
            Ok(Some(SeatWorkingDirectoryReceipt {
                receipt,
                working_directory,
            }))
        })
    }

    /// Saves or clears the calling seat's project-relative working directory for its active run.
    ///
    /// The operation project, active run attempt, and owner fence are checked in the same
    /// immediate transaction as replay and persistence. Runtime remains responsible for resolving
    /// and validating the path against the project filesystem.
    ///
    /// # Errors
    /// Returns an error when the operation/run/fence is invalid, the attempt has been handed off,
    /// the expected revision is stale, the command ID conflicts, or persistence fails.
    pub fn set_seat_working_directory_for_run(
        &self,
        input: SetSeatWorkingDirectoryForRunInput,
        operation: &ProjectOperationRef,
    ) -> Result<SeatWorkingDirectoryReceipt, StoreError> {
        let _operation_use = operation.enter_run(self, input.run)?;
        let project = operation.project();
        let seat = input.fence.seat;
        let command_hash = working_directory_run_command_hash(project, &input)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_working_directory_run(&transaction, &input, project)?;

            set_working_directory_in_transaction(
                transaction,
                WorkingDirectoryChange {
                    command_id: input.command_id,
                    command_hash: &command_hash,
                    project,
                    seat,
                    expected_revision: input.expected_revision,
                    path: input.path,
                    actor: Actor::Seat(seat),
                },
            )
        })
    }
}

fn validate_working_directory_run(
    transaction: &rusqlite::Transaction<'_>,
    input: &SetSeatWorkingDirectoryForRunInput,
    project: ProjectId,
) -> Result<(), StoreError> {
    // Authorization precedes receipt lookup as well as mutation. A stale owner must not be able
    // to replay a command after another generation has taken ownership or its source was handed
    // off.
    crate::execution::validate_operation_run(transaction, input.run, project)?;
    let (run_project, handed_off) =
        crate::validate_run_attempt_fence(transaction, input.run, input.attempt, input.fence)?;
    if run_project != project {
        return Err(StoreError::InvalidOperationPermit);
    }
    if handed_off {
        return Err(StoreError::WrongOwner);
    }
    Ok(())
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

fn working_directory_run_command_hash(
    project: ProjectId,
    input: &SetSeatWorkingDirectoryForRunInput,
) -> Result<hull_core::ContentHash, StoreError> {
    payload_hash(
        "seat.working_directory.change.for_run.v1",
        &(
            project,
            input.run,
            input.attempt,
            input.fence,
            input.expected_revision,
            &input.path,
        ),
    )
}

fn set_working_directory_in_transaction(
    transaction: rusqlite::Transaction<'_>,
    change: WorkingDirectoryChange<'_>,
) -> Result<SeatWorkingDirectoryReceipt, StoreError> {
    if let Some(receipt) =
        replay_receipt::<CommitReceipt>(&transaction, change.command_id, change.command_hash)?
    {
        let working_directory = working_directory_from_command(
            &transaction,
            change.command_id,
            change.project,
            change.seat,
        )?;
        transaction.commit()?;
        return Ok(SeatWorkingDirectoryReceipt {
            receipt,
            working_directory,
        });
    }

    let current = load_working_directory(&transaction, change.project, change.seat)?;
    if current.revision != change.expected_revision {
        return Err(StoreError::RevisionConflict);
    }
    let revision = current
        .revision
        .checked_add(1)
        .ok_or(StoreError::MalformedRecord)?;
    let revision_sql = i64::try_from(revision)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let path_text = change.path.as_ref().map(ProjectRelativePath::as_str);
    let changed = transaction.execute(
        "UPDATE seats SET working_directory_revision=?3,working_directory_path=?4
         WHERE project_id=?1 AND id=?2",
        params![
            change.project.to_string(),
            change.seat.to_string(),
            revision_sql,
            path_text
        ],
    )?;
    if changed != 1 {
        return Err(StoreError::SeatNotFound);
    }

    let working_directory = SeatWorkingDirectory {
        project: change.project,
        seat: change.seat,
        revision,
        path: change.path,
    };
    let scope = Scope::new(change.project, None, None)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let aggregate_version = next_aggregate_version(&transaction, "seat", &change.seat.to_string())?;
    let cursor = append_event(
        &transaction,
        &scope,
        AggregateId::Seat(change.seat),
        aggregate_version,
        change.command_id,
        change.actor,
        DomainEvent::SeatWorkingDirectoryChanged {
            seat: change.seat,
            revision,
            path: working_directory.path.clone(),
        },
    )?;
    let receipt = CommitReceipt {
        command_id: change.command_id,
        first_cursor: Some(cursor),
        last_cursor: Some(cursor),
        task: None,
        queue_item: None,
    };
    save_receipt(&transaction, change.command_hash, &receipt)?;
    transaction.commit()?;
    Ok(SeatWorkingDirectoryReceipt {
        receipt,
        working_directory,
    })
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
    use hull_core::{AttemptRouteSnapshot, ContentHash, RunContext, SourceRevision, Timestamp};
    use tempfile::TempDir;

    #[test]
    #[allow(clippy::too_many_lines)] // Keep the authorization, replay, conflict, and handoff proof together.
    fn run_bound_working_directory_change_authorizes_before_replay() {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let successor_seat = SeatId::new();
        let task = hull_core::TaskId::new();
        let source_item = hull_core::QueueItemId::new();
        store
            .create_project(CommandId::new(), project, "Run working directory")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Worker", "worker")
            .unwrap();
        store
            .create_seat(
                CommandId::new(),
                project,
                successor_seat,
                "Successor",
                "successor",
            )
            .unwrap();
        store
            .create_work(super::super::CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Set working directory".into(),
                outcome: "The active seat sets its working directory".into(),
                done_condition: "The preference is persisted".into(),
                first_obligation: source_item,
                owner: seat,
                source_revision: None,
            })
            .unwrap();

        let operation = store.begin_project_operation(project).unwrap();
        let fence = store
            .acquire_owner(
                seat,
                "working-directory-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(60)),
                &operation.as_ref(),
            )
            .unwrap()
            .fence;
        let run = RunId::new();
        let source = SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"pinned instructions"),
        );
        store
            .begin_run(
                CommandId::new(),
                RunContext::new(
                    run,
                    task,
                    Scope::new(project, None, None).unwrap(),
                    fence,
                    vec![source.clone()],
                ),
                &operation.as_ref(),
            )
            .unwrap();
        let attempt = AttemptId::new();
        store
            .start_attempt(
                CommandId::new(),
                run,
                attempt,
                AttemptRouteSnapshot {
                    provider: "fixture".into(),
                    route: "fixture-route".into(),
                    model: "fixture-model".into(),
                    source_revision: source,
                    credential_ref: None,
                },
                fence,
                &operation.as_ref(),
            )
            .unwrap();

        let input = SetSeatWorkingDirectoryForRunInput {
            command_id: CommandId::new(),
            run,
            attempt,
            fence,
            expected_revision: 0,
            path: Some(ProjectRelativePath::new("apps/worker").unwrap()),
        };
        assert_eq!(
            store
                .replay_seat_working_directory_for_run(&input, &operation.as_ref())
                .unwrap(),
            None
        );
        let changed = store
            .set_seat_working_directory_for_run(input.clone(), &operation.as_ref())
            .unwrap();
        assert_eq!(changed.working_directory.project, project);
        assert_eq!(changed.working_directory.seat, seat);
        assert_eq!(changed.working_directory.revision, 1);
        assert_eq!(changed.working_directory.path, input.path);
        assert_eq!(
            store
                .replay_seat_working_directory_for_run(&input, &operation.as_ref())
                .unwrap(),
            Some(changed.clone())
        );

        let wrong_owner_replay = SetSeatWorkingDirectoryForRunInput {
            fence: OwnerFence::new(SeatId::new(), fence.generation),
            ..input.clone()
        };
        assert!(matches!(
            store.replay_seat_working_directory_for_run(&wrong_owner_replay, &operation.as_ref()),
            Err(StoreError::StaleFence)
        ));
        assert!(matches!(
            store.set_seat_working_directory_for_run(wrong_owner_replay, &operation.as_ref()),
            Err(StoreError::StaleFence)
        ));
        let conflicting_replay = SetSeatWorkingDirectoryForRunInput {
            path: Some(ProjectRelativePath::new("apps/another-worker").unwrap()),
            ..input.clone()
        };
        assert!(matches!(
            store.replay_seat_working_directory_for_run(&conflicting_replay, &operation.as_ref()),
            Err(StoreError::CommandPayloadConflict)
        ));
        assert_eq!(
            store
                .set_seat_working_directory_for_run(input.clone(), &operation.as_ref())
                .unwrap(),
            changed
        );
        store
            .handoff(
                CommandId::new(),
                task,
                source_item,
                hull_core::QueueItemId::new(),
                seat,
                successor_seat,
                fence,
            )
            .unwrap();
        assert!(matches!(
            store.replay_seat_working_directory_for_run(&input, &operation.as_ref()),
            Err(StoreError::WrongOwner)
        ));
        let late_change = SetSeatWorkingDirectoryForRunInput {
            command_id: CommandId::new(),
            expected_revision: changed.working_directory.revision,
            path: Some(ProjectRelativePath::new("apps/after-handoff").unwrap()),
            ..input.clone()
        };
        assert!(matches!(
            store.set_seat_working_directory_for_run(late_change, &operation.as_ref()),
            Err(StoreError::WrongOwner)
        ));
        assert_eq!(
            store.seat_working_directory(project, seat).unwrap(),
            changed.working_directory
        );

        let event_json: String = store
            .with_connection(|connection| {
                Ok(connection.query_row(
                    "SELECT payload FROM events WHERE project_id=?1 AND json_extract(payload,'$.correlation')=?2",
                    params![project.to_string(), changed.receipt.command_id.to_string()],
                    |row| row.get(0),
                )?)
            })
            .unwrap();
        let event: hull_core::EventEnvelope = serde_json::from_str(&event_json).unwrap();
        assert_eq!(event.actor, Actor::Seat(seat));
    }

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
                "DROP INDEX IF EXISTS one_prepared_patch_mutation_round_per_project; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_new_snapshot; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_hash; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_after_exists; ALTER TABLE project_mutation_snapshots DROP COLUMN patch_before_bytes; ALTER TABLE project_mutation_rounds DROP COLUMN patch_member_count; ALTER TABLE project_mutation_rounds DROP COLUMN patch_state;
                 ALTER TABLE seats DROP COLUMN working_directory_path;
                 ALTER TABLE seats DROP COLUMN working_directory_revision;
                 ALTER TABLE wake_intents DROP COLUMN continuation_context;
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
