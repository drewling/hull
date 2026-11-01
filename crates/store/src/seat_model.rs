use super::{
    Actor, AggregateId, CommandId, CommitReceipt, DomainEvent, ProjectId, ProjectOperationRef,
    Scope, SeatId, SeatModelRoute, SeatModelSelection, SeatModelSelectionOutcome, SeatModelTarget,
    SourceRevision, Store, StoreError, TransactionBehavior, append_event, next_aggregate_version,
    payload_hash, replay_receipt, save_receipt,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

type PersistedSelectionRow = (Option<String>, Option<String>, i64, Option<String>);

/// Route selection presented to a fresh Generate admission for transactional validation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatModelAdmission {
    pub expected_revision: u64,
    pub route: SeatModelRoute,
    /// Saved intent that resolved to `route` in the same Runtime registry snapshot.
    pub target: SeatModelTarget,
    /// False for a one-command route override. Overrides never consume a pending selection.
    pub apply_pending: bool,
}

/// Original result of a seat model selection command, stable under command replay.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SeatModelSelectionReceipt {
    pub receipt: CommitReceipt,
    pub selection: SeatModelSelection,
}

impl Store {
    /// Reads the durable model selection for a seat. An absent row means the host default is used.
    ///
    /// # Errors
    /// Returns `SeatNotFound` when the project does not contain the requested seat, or a database
    /// and decoding error when the persisted selection cannot be read.
    pub fn seat_model_selection(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<SeatModelSelection, StoreError> {
        self.with_connection(|connection| load_selection(connection, project, seat))
    }

    /// Replays an earlier seat model request without consulting current host route configuration.
    ///
    /// # Errors
    /// Returns an error when the command ID was used with a different payload, the operation is
    /// not authorized, or the persisted receipt cannot be decoded.
    pub fn replay_seat_model_change(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_revision: u64,
        target: &SeatModelTarget,
        operation: &ProjectOperationRef,
    ) -> Result<Option<SeatModelSelectionReceipt>, StoreError> {
        if operation.project() != project {
            return Err(StoreError::InvalidOperationPermit);
        }
        let _operation_use = operation.enter(self, project)?;
        let command_hash = payload_hash(
            "seat.model.selection.request.v1",
            &(project, seat, expected_revision, target),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let Some(receipt) =
                replay_receipt::<CommitReceipt>(&transaction, command_id, &command_hash)?
            else {
                transaction.commit()?;
                return Ok(None);
            };
            let selection = selection_from_command(&transaction, project, seat, command_id)?;
            transaction.commit()?;
            Ok(Some(SeatModelSelectionReceipt { receipt, selection }))
        })
    }

    /// Requests a route change with last-selection-wins semantics. A busy admitted turn stores
    /// the target as pending; an idle seat stores it as current for its next admission.
    ///
    /// # Errors
    /// Returns an error when the operation is not authorized, the expected revision is stale, the
    /// target is invalid, or the Store cannot persist the selection and its replay receipt.
    #[allow(clippy::too_many_lines)]
    pub fn request_seat_model_change(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_revision: u64,
        target: SeatModelTarget,
        operation: &ProjectOperationRef,
    ) -> Result<SeatModelSelectionReceipt, StoreError> {
        if operation.project() != project {
            return Err(StoreError::InvalidOperationPermit);
        }
        validate_target(&target)?;
        let _operation_use = operation.enter(self, project)?;
        let command_hash = payload_hash(
            "seat.model.selection.request.v1",
            &(project, seat, expected_revision, &target),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) =
                replay_receipt::<CommitReceipt>(&transaction, command_id, &command_hash)?
            {
                let selection = selection_from_command(&transaction, project, seat, command_id)?;
                transaction.commit()?;
                return Ok(SeatModelSelectionReceipt { receipt, selection });
            }
            validate_seat(&transaction, project, seat)?;
            let current = load_selection_from_connection(&transaction, project, seat)?;
            if current.revision != expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            let busy = seat_has_active_generation(&transaction, project, seat)?;
            let same_as_current = current.current == target;
            let (next_current, next_pending, outcome) = if same_as_current {
                (
                    current.current.clone(),
                    None,
                    SeatModelSelectionOutcome::Cleared,
                )
            } else if busy {
                (
                    current.current.clone(),
                    Some(target),
                    if current.pending.is_some() {
                        SeatModelSelectionOutcome::Superseded
                    } else {
                        SeatModelSelectionOutcome::Pending
                    },
                )
            } else {
                (target, None, SeatModelSelectionOutcome::Applied)
            };
            let revision = current
                .revision
                .checked_add(1)
                .ok_or(StoreError::MalformedRecord)?;
            persist_selection(
                &transaction,
                project,
                seat,
                revision,
                next_current.clone(),
                next_pending.clone(),
                outcome,
                command_id,
                Actor::User,
            )?;
            let selection = SeatModelSelection {
                project,
                seat,
                revision,
                current: next_current,
                pending: next_pending,
                outcome: Some(outcome),
            };
            let cursor = current_event_cursor(&transaction, project, seat)?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: None,
                queue_item: None,
            };
            save_receipt(&transaction, &command_hash, &receipt)?;
            transaction.commit()?;
            Ok(SeatModelSelectionReceipt { receipt, selection })
        })
    }

    /// Marks the matching pending model route failed without replacing the current route.
    ///
    /// The Runtime calls this after it observes that a pending target is unavailable. Revision
    /// and target are checked again inside the write transaction so a newer selection always
    /// wins. `Ok(None)` means the observation became stale or the seat is still active.
    ///
    /// # Errors
    ///
    /// Returns an error if the operation belongs to another project, the target is invalid, or
    /// the database transaction or receipt replay fails.
    pub fn fail_pending_seat_model_change(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_revision: u64,
        target: &SeatModelTarget,
        operation: &ProjectOperationRef,
    ) -> Result<Option<SeatModelSelectionReceipt>, StoreError> {
        if operation.project() != project {
            return Err(StoreError::InvalidOperationPermit);
        }
        validate_target(target)?;
        let _operation_use = operation.enter(self, project)?;
        let command_hash = payload_hash(
            "seat.model.selection.failed.v1",
            &(project, seat, expected_revision, target),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) =
                replay_receipt::<CommitReceipt>(&transaction, command_id, &command_hash)?
            {
                let selection = selection_from_command(&transaction, project, seat, command_id)?;
                transaction.commit()?;
                return Ok(Some(SeatModelSelectionReceipt { receipt, selection }));
            }
            validate_seat(&transaction, project, seat)?;
            let current = load_selection_from_connection(&transaction, project, seat)?;
            if current.revision != expected_revision
                || current.pending.as_ref() != Some(target)
                || current.outcome == Some(SeatModelSelectionOutcome::Failed)
                || seat_has_active_generation(&transaction, project, seat)?
            {
                transaction.commit()?;
                return Ok(None);
            }
            let revision = current
                .revision
                .checked_add(1)
                .ok_or(StoreError::MalformedRecord)?;
            persist_selection(
                &transaction,
                project,
                seat,
                revision,
                current.current.clone(),
                Some(target.clone()),
                SeatModelSelectionOutcome::Failed,
                command_id,
                Actor::System,
            )?;
            let failed = SeatModelSelection {
                project,
                seat,
                revision,
                current: current.current,
                pending: Some(target.clone()),
                outcome: Some(SeatModelSelectionOutcome::Failed),
            };
            let cursor = current_event_cursor(&transaction, project, seat)?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: None,
                queue_item: None,
            };
            save_receipt(&transaction, &command_hash, &receipt)?;
            transaction.commit()?;
            Ok(Some(SeatModelSelectionReceipt {
                receipt,
                selection: failed,
            }))
        })
    }
}

pub(super) fn migrate(connection: &mut Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > super::CURRENT_SCHEMA_VERSION {
        return Err(StoreError::MalformedRecord);
    }
    if version < 38 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        for (name, definition) in [
            ("model_route_current_json", "TEXT"),
            ("model_route_pending_json", "TEXT"),
            (
                "model_route_revision",
                "INTEGER NOT NULL DEFAULT 0 CHECK(model_route_revision >= 0)",
            ),
            (
                "model_route_outcome",
                "TEXT CHECK(model_route_outcome IS NULL OR model_route_outcome IN ('applied','pending','superseded','cleared','failed'))",
            ),
        ] {
            if !has_column(&transaction, "seats", name)? {
                transaction.execute_batch(&format!(
                    "ALTER TABLE seats ADD COLUMN {name} {definition};"
                ))?;
            }
        }
        transaction.execute_batch("PRAGMA user_version=38;")?;
        transaction.commit()?;
    }
    Ok(())
}

fn has_column(connection: &Connection, table: &str, column: &str) -> Result<bool, StoreError> {
    let mut statement = connection.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn load_selection(
    connection: &Connection,
    project: ProjectId,
    seat: SeatId,
) -> Result<SeatModelSelection, StoreError> {
    load_selection_from_connection(connection, project, seat)
}

fn load_selection_from_connection(
    connection: &Connection,
    project: ProjectId,
    seat: SeatId,
) -> Result<SeatModelSelection, StoreError> {
    let row: Option<PersistedSelectionRow> = connection
        .query_row(
            "SELECT model_route_current_json,model_route_pending_json,model_route_revision,model_route_outcome
             FROM seats WHERE project_id=?1 AND id=?2",
            params![project.to_string(), seat.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((current, pending, revision, outcome)) = row else {
        return Err(StoreError::SeatNotFound);
    };
    let current: SeatModelTarget = current
        .map(|json| serde_json::from_str(&json))
        .transpose()?
        .unwrap_or(SeatModelTarget::HostDefault);
    let pending: Option<SeatModelTarget> = pending
        .map(|json| serde_json::from_str(&json))
        .transpose()?;
    validate_target(&current)?;
    if let Some(target) = pending.as_ref() {
        validate_target(target)?;
    }
    Ok(SeatModelSelection {
        project,
        seat,
        revision: u64::try_from(revision)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        current,
        pending,
        outcome: outcome
            .map(|text| serde_json::from_value(serde_json::Value::String(text)))
            .transpose()?,
    })
}

fn selection_from_command(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    command_id: CommandId,
) -> Result<SeatModelSelection, StoreError> {
    let event_json: Option<String> = transaction
        .query_row(
            "SELECT payload FROM events
             WHERE project_id=?1 AND json_extract(payload,'$.correlation')=?2
               AND json_extract(payload,'$.aggregate.kind')='seat'
               AND json_extract(payload,'$.aggregate.id')=?3
               AND json_extract(payload,'$.event.kind')='seat_model_selection_changed'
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
    let envelope: hull_core::EventEnvelope = serde_json::from_str(&event_json)?;
    let DomainEvent::SeatModelSelectionChanged {
        seat: event_seat,
        revision,
        current,
        pending,
        outcome,
    } = envelope.event
    else {
        return Err(StoreError::MalformedRecord);
    };
    if event_seat != seat {
        return Err(StoreError::MalformedRecord);
    }
    Ok(SeatModelSelection {
        project,
        seat,
        revision,
        current,
        pending,
        outcome: Some(outcome),
    })
}

pub(super) fn validate_admission(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    admission: &SeatModelAdmission,
    sources: &[SourceRevision],
) -> Result<(), StoreError> {
    validate_route(&admission.route)?;
    if !sources.contains(&admission.route.source_revision) {
        return Err(StoreError::UnpinnedRouteRevision);
    }
    let selection = load_selection_from_connection(transaction, project, seat)?;
    if selection.revision != admission.expected_revision {
        return Err(StoreError::RevisionConflict);
    }
    if !admission.apply_pending {
        return Ok(());
    }
    if selection.outcome == Some(SeatModelSelectionOutcome::Failed) && selection.pending.is_some() {
        return Err(StoreError::RevisionConflict);
    }
    let selected = selection.pending.as_ref().unwrap_or(&selection.current);
    if selected != &admission.target {
        return Err(StoreError::RevisionConflict);
    }
    if let SeatModelTarget::Explicit(route) = selected
        && route != &admission.route
    {
        return Err(StoreError::RevisionConflict);
    }
    Ok(())
}

fn validate_route(route: &SeatModelRoute) -> Result<(), StoreError> {
    SeatModelRoute::new(route.route_id.clone(), route.source_revision.clone())
        .map(|_| ())
        .map_err(|_| StoreError::InvalidSeatModelRoute)
}

fn validate_target(target: &SeatModelTarget) -> Result<(), StoreError> {
    if let SeatModelTarget::Explicit(route) = target {
        validate_route(route)?;
    }
    Ok(())
}

pub(super) fn apply_pending_for_admission(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    admission: &SeatModelAdmission,
    command_id: CommandId,
) -> Result<(), StoreError> {
    if !admission.apply_pending {
        return Ok(());
    }
    let selection = load_selection_from_connection(transaction, project, seat)?;
    let Some(pending) = selection.pending else {
        return Ok(());
    };
    if selection.outcome == Some(SeatModelSelectionOutcome::Failed) {
        return Err(StoreError::RevisionConflict);
    }
    if pending != admission.target {
        return Err(StoreError::RevisionConflict);
    }
    if let SeatModelTarget::Explicit(route) = &pending
        && route != &admission.route
    {
        return Err(StoreError::RevisionConflict);
    }
    let revision = selection
        .revision
        .checked_add(1)
        .ok_or(StoreError::MalformedRecord)?;
    persist_selection(
        transaction,
        project,
        seat,
        revision,
        pending,
        None,
        SeatModelSelectionOutcome::Applied,
        command_id,
        Actor::System,
    )?;
    Ok(())
}

fn seat_has_active_generation(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<bool, StoreError> {
    transaction
        .query_row(
            "SELECT EXISTS(
                 SELECT 1 FROM runs WHERE project_id=?1 AND owner_seat=?2 AND state='running'
                 UNION ALL
                 SELECT 1 FROM attempts a JOIN runs r ON r.id=a.run_id
                   WHERE r.project_id=?1 AND r.owner_seat=?2 AND a.state='running'
                 UNION ALL
                 SELECT 1 FROM effects e JOIN runs r ON r.id=e.run_id
                   WHERE r.project_id=?1 AND r.owner_seat=?2 AND e.state IN ('intent','dispatched','unknown')
             )",
            params![project.to_string(), seat.to_string()],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
}

fn validate_seat(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<(), StoreError> {
    let exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM seats WHERE project_id=?1 AND id=?2)",
        params![project.to_string(), seat.to_string()],
        |row| row.get(0),
    )?;
    if exists {
        Ok(())
    } else {
        Err(StoreError::SeatNotFound)
    }
}

#[allow(clippy::too_many_arguments)]
fn persist_selection(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    revision: u64,
    current: SeatModelTarget,
    pending: Option<SeatModelTarget>,
    outcome: SeatModelSelectionOutcome,
    command_id: CommandId,
    actor: Actor,
) -> Result<(), StoreError> {
    let current_json = Some(serde_json::to_string(&current)?);
    let pending_json = pending.as_ref().map(serde_json::to_string).transpose()?;
    let outcome_text = serde_json::to_value(outcome)?
        .as_str()
        .ok_or(StoreError::MalformedRecord)?
        .to_owned();
    let changed = transaction.execute(
        "UPDATE seats SET model_route_current_json=?3,model_route_pending_json=?4,
         model_route_revision=?5,model_route_outcome=?6 WHERE project_id=?1 AND id=?2",
        params![
            project.to_string(),
            seat.to_string(),
            current_json,
            pending_json,
            i64::try_from(revision)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            outcome_text,
        ],
    )?;
    if changed != 1 {
        return Err(StoreError::SeatNotFound);
    }
    let scope = Scope::new(project, None, None)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let aggregate_version = next_aggregate_version(transaction, "seat", &seat.to_string())?;
    append_event(
        transaction,
        &scope,
        AggregateId::Seat(seat),
        aggregate_version,
        command_id,
        actor,
        DomainEvent::SeatModelSelectionChanged {
            seat,
            revision,
            current,
            pending,
            outcome,
        },
    )?;
    Ok(())
}

fn current_event_cursor(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<hull_core::EventCursor, StoreError> {
    let cursor: i64 = transaction.query_row(
        "SELECT MAX(cursor) FROM events WHERE project_id=?1
         AND json_extract(payload,'$.aggregate.kind')='seat'
         AND json_extract(payload,'$.aggregate.id')=?2
         AND json_extract(payload,'$.event.kind')='seat_model_selection_changed'",
        params![project.to_string(), seat.to_string()],
        |row| row.get(0),
    )?;
    Ok(hull_core::EventCursor::new(u64::try_from(cursor).map_err(
        |source| StoreError::caused(StoreError::MalformedRecord, source),
    )?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn route(name: &str) -> SeatModelRoute {
        let source = hull_core::SourceRevision::new(
            hull_core::ProjectRelativePath::new("hull-cli/provider-routes.json").unwrap(),
            hull_core::ContentHash::sha256(b"routes configuration v1"),
        );
        SeatModelRoute::new(name, source).unwrap()
    }

    #[test]
    fn route_identifier_rejects_empty_control_and_unbounded_values() {
        let source = hull_core::SourceRevision::new(
            hull_core::ProjectRelativePath::new("hull-cli/provider-routes.json").unwrap(),
            hull_core::ContentHash::sha256(b"routes"),
        );
        assert!(SeatModelRoute::new("  ", source.clone()).is_err());
        assert!(SeatModelRoute::new("route\nname", source.clone()).is_err());
        assert!(SeatModelRoute::new("x".repeat(129), source).is_err());
    }

    #[test]
    fn idle_selection_persists_and_command_replay_returns_original_result_after_reopen() {
        let directory = TempDir::new().unwrap();
        let database = directory.path().join("hull.sqlite3");
        let project = ProjectId::new();
        let seat = SeatId::new();
        let command = CommandId::new();
        let target = route("fast");
        let store = Store::open(&database).unwrap();
        store
            .create_project(CommandId::new(), project, "Selection test")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Worker", "worker")
            .unwrap();
        let initial = store.seat_model_selection(project, seat).unwrap();
        assert_eq!(initial.revision, 0);
        assert_eq!(initial.current, SeatModelTarget::HostDefault);
        assert_eq!(initial.pending, None);

        let operation = store.begin_project_operation(project).unwrap();
        let first = store
            .request_seat_model_change(
                command,
                project,
                seat,
                initial.revision,
                SeatModelTarget::Explicit(target.clone()),
                &operation.as_ref(),
            )
            .unwrap();
        assert_eq!(first.selection.revision, 1);
        assert_eq!(
            first.selection.current,
            SeatModelTarget::Explicit(target.clone())
        );
        assert_eq!(first.selection.pending, None);
        assert_eq!(
            first.selection.outcome,
            Some(SeatModelSelectionOutcome::Applied)
        );
        operation.complete_without_generation(&store).unwrap();
        drop(store);

        let reopened = Store::open(&database).unwrap();
        if let crate::RecoveryStart::Lease(lease) =
            reopened.begin_project_recovery(project).unwrap()
        {
            reopened.finish_project_recovery(lease).unwrap();
        }
        assert_eq!(
            reopened.seat_model_selection(project, seat).unwrap(),
            first.selection
        );
        let operation = reopened.begin_project_operation(project).unwrap();
        let replay = reopened
            .request_seat_model_change(
                command,
                project,
                seat,
                initial.revision,
                SeatModelTarget::Explicit(target),
                &operation.as_ref(),
            )
            .unwrap();
        assert_eq!(replay, first);
        operation.complete_without_generation(&reopened).unwrap();
        let conflict_operation = reopened.begin_project_operation(project).unwrap();
        assert!(matches!(
            reopened.request_seat_model_change(
                command,
                project,
                seat,
                initial.revision,
                SeatModelTarget::Explicit(route("slow")),
                &conflict_operation.as_ref(),
            ),
            Err(StoreError::CommandPayloadConflict)
        ));
        conflict_operation
            .complete_without_generation(&reopened)
            .unwrap();
    }

    #[test]
    fn pending_reset_to_host_default_is_applied_by_fresh_admission() {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("pending-reset.sqlite3")).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        store
            .create_project(CommandId::new(), project, "Pending reset")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Worker", "worker")
            .unwrap();

        let selected = SeatModelTarget::Explicit(route("fast"));
        store
            .with_connection(|connection| {
                let transaction =
                    connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
                persist_selection(
                    &transaction,
                    project,
                    seat,
                    1,
                    selected,
                    Some(SeatModelTarget::HostDefault),
                    SeatModelSelectionOutcome::Pending,
                    CommandId::new(),
                    Actor::System,
                )?;
                transaction.commit()?;
                Ok(())
            })
            .unwrap();

        let pending = store.seat_model_selection(project, seat).unwrap();
        assert_eq!(pending.current, SeatModelTarget::Explicit(route("fast")));
        assert_eq!(pending.pending, Some(SeatModelTarget::HostDefault));

        store
            .with_connection(|connection| {
                let transaction =
                    connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
                apply_pending_for_admission(
                    &transaction,
                    project,
                    seat,
                    &SeatModelAdmission {
                        expected_revision: pending.revision,
                        route: route("default"),
                        target: SeatModelTarget::HostDefault,
                        apply_pending: true,
                    },
                    CommandId::new(),
                )?;
                transaction.commit()?;
                Ok(())
            })
            .unwrap();

        let applied = store.seat_model_selection(project, seat).unwrap();
        assert_eq!(applied.revision, pending.revision + 1);
        assert_eq!(applied.current, SeatModelTarget::HostDefault);
        assert_eq!(applied.pending, None);
        assert_eq!(applied.outcome, Some(SeatModelSelectionOutcome::Applied));
    }

    fn create_running_test_run(
        store: &Store,
        project: ProjectId,
        seat: SeatId,
    ) -> (hull_core::RunId, crate::OwnerLease, &'static str) {
        let task = hull_core::TaskId::new();
        let queue_item = hull_core::QueueItemId::new();
        let run = hull_core::RunId::new();
        store
            .create_task(
                CommandId::new(),
                project,
                task,
                "Boundary route fixture",
                queue_item,
                seat,
            )
            .unwrap();
        let holder = "pending-route-boundary-test";
        let operation = store.begin_project_operation(project).unwrap();
        let owner = store
            .acquire_owner(
                seat,
                holder,
                hull_core::Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
                &operation.as_ref(),
            )
            .unwrap();
        operation.complete_without_generation(store).unwrap();
        store
            .with_connection(|connection| {
                connection.execute(
                    "INSERT INTO runs(id,project_id,task_id,context_json,state,owner_seat,owner_generation,source_queue_item_id,human_control_revision)
                     VALUES(?1,?2,?3,'{}','running',?4,?5,?6,0)",
                    params![
                        run.to_string(),
                        project.to_string(),
                        task.to_string(),
                        seat.to_string(),
                        i64::try_from(owner.fence.generation.get())
                            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                        queue_item.to_string(),
                    ],
                )?;
                Ok(())
            })
            .unwrap();
        (run, owner, holder)
    }

    #[test]
    fn terminal_owner_release_keeps_pending_route_for_validated_admission() {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("release-pending.sqlite3")).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        store
            .create_project(CommandId::new(), project, "Release pending route")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Worker", "worker")
            .unwrap();
        let current_target = SeatModelTarget::Explicit(route("valid"));
        let pending_target = SeatModelTarget::Explicit(route("unavailable"));
        let setup = store.begin_project_operation(project).unwrap();
        store
            .request_seat_model_change(
                CommandId::new(),
                project,
                seat,
                0,
                current_target.clone(),
                &setup.as_ref(),
            )
            .unwrap();
        setup.complete_without_generation(&store).unwrap();
        let (run, owner, holder) = create_running_test_run(&store, project, seat);

        let pending_operation = store.begin_project_operation(project).unwrap();
        let pending = store
            .request_seat_model_change(
                CommandId::new(),
                project,
                seat,
                1,
                pending_target.clone(),
                &pending_operation.as_ref(),
            )
            .unwrap()
            .selection;
        pending_operation
            .complete_without_generation(&store)
            .unwrap();
        store
            .with_connection(|connection| {
                connection.execute(
                    "UPDATE runs SET state='completed' WHERE id=?1",
                    [run.to_string()],
                )?;
                Ok(())
            })
            .unwrap();
        let release_operation = store.begin_project_operation(project).unwrap();
        store
            .release_owner(owner.fence, holder, &release_operation.as_ref())
            .unwrap();
        release_operation
            .complete_without_generation(&store)
            .unwrap();

        assert_eq!(store.seat_model_selection(project, seat).unwrap(), pending);
        let failure_operation = store.begin_project_operation(project).unwrap();
        let failed = store
            .fail_pending_seat_model_change(
                CommandId::new(),
                project,
                seat,
                pending.revision,
                &pending_target,
                &failure_operation.as_ref(),
            )
            .unwrap()
            .unwrap();
        failure_operation
            .complete_without_generation(&store)
            .unwrap();
        assert_eq!(failed.selection.current, current_target);
        assert_eq!(failed.selection.pending, Some(pending_target));
        assert_eq!(
            failed.selection.outcome,
            Some(SeatModelSelectionOutcome::Failed)
        );
    }

    fn pending_failure_fixture(
        directory: &TempDir,
    ) -> (Store, ProjectId, SeatId, SeatModelTarget, SeatModelTarget) {
        let database = directory.path().join("pending-failure.sqlite3");
        let store = Store::open(&database).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let current_target = SeatModelTarget::Explicit(route("current"));
        let pending_target = SeatModelTarget::Explicit(route("removed"));
        store
            .create_project(CommandId::new(), project, "Pending failure")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Worker", "worker")
            .unwrap();
        store
            .with_connection(|connection| {
                let transaction =
                    connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
                persist_selection(
                    &transaction,
                    project,
                    seat,
                    4,
                    current_target.clone(),
                    Some(pending_target.clone()),
                    SeatModelSelectionOutcome::Pending,
                    CommandId::new(),
                    Actor::System,
                )?;
                transaction.commit()?;
                Ok(())
            })
            .unwrap();
        (store, project, seat, current_target, pending_target)
    }

    fn fail_pending(
        store: &Store,
        project: ProjectId,
        seat: SeatId,
        expected_revision: u64,
        pending_target: &SeatModelTarget,
        command_id: CommandId,
    ) -> Option<SeatModelSelectionReceipt> {
        let operation = store.begin_project_operation(project).unwrap();
        let result = store
            .fail_pending_seat_model_change(
                command_id,
                project,
                seat,
                expected_revision,
                pending_target,
                &operation.as_ref(),
            )
            .unwrap();
        operation.complete_without_generation(store).unwrap();
        result
    }

    #[test]
    fn unavailable_pending_route_persists_and_replays_failed_outcome() {
        let directory = TempDir::new().unwrap();
        let (store, project, seat, current_target, pending_target) =
            pending_failure_fixture(&directory);
        let failure_command = CommandId::new();
        let failed =
            fail_pending(&store, project, seat, 4, &pending_target, failure_command).unwrap();
        assert_eq!(failed.selection.revision, 5);
        assert_eq!(failed.selection.current, current_target);
        assert_eq!(failed.selection.pending, Some(pending_target.clone()));
        assert_eq!(
            failed.selection.outcome,
            Some(SeatModelSelectionOutcome::Failed)
        );
        assert_eq!(failed.receipt.command_id, failure_command);
        drop(store);
        let reopened = Store::open(directory.path().join("pending-failure.sqlite3")).unwrap();
        if let crate::RecoveryStart::Lease(lease) =
            reopened.begin_project_recovery(project).unwrap()
        {
            reopened.finish_project_recovery(lease).unwrap();
        }
        assert_eq!(
            reopened.seat_model_selection(project, seat).unwrap(),
            failed.selection
        );
        assert_eq!(
            fail_pending(
                &reopened,
                project,
                seat,
                4,
                &pending_target,
                failure_command
            ),
            Some(failed)
        );
    }

    #[test]
    fn failed_pending_route_cannot_be_applied_during_admission() {
        let directory = TempDir::new().unwrap();
        let (store, project, seat, _, pending_target) = pending_failure_fixture(&directory);
        let failed =
            fail_pending(&store, project, seat, 4, &pending_target, CommandId::new()).unwrap();
        let pending_admission = SeatModelAdmission {
            expected_revision: failed.selection.revision,
            route: route("removed"),
            target: pending_target.clone(),
            apply_pending: true,
        };
        let admission_result = store
            .with_connection(|connection| {
                let transaction =
                    connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let result = apply_pending_for_admission(
                    &transaction,
                    project,
                    seat,
                    &pending_admission,
                    CommandId::new(),
                );
                transaction.commit()?;
                Ok(result)
            })
            .unwrap();
        assert!(matches!(
            admission_result,
            Err(StoreError::RevisionConflict)
        ));
    }

    #[test]
    fn stale_failure_cannot_overwrite_a_newer_pending_selection() {
        let directory = TempDir::new().unwrap();
        let (store, project, seat, _, pending_target) = pending_failure_fixture(&directory);
        let failed =
            fail_pending(&store, project, seat, 4, &pending_target, CommandId::new()).unwrap();
        let newer_target = SeatModelTarget::Explicit(route("newer"));
        store
            .with_connection(|connection| {
                let transaction =
                    connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
                persist_selection(
                    &transaction,
                    project,
                    seat,
                    6,
                    failed.selection.current.clone(),
                    Some(newer_target.clone()),
                    SeatModelSelectionOutcome::Pending,
                    CommandId::new(),
                    Actor::System,
                )?;
                transaction.commit()?;
                Ok(())
            })
            .unwrap();
        let newer = store.seat_model_selection(project, seat).unwrap();
        let stale = fail_pending(&store, project, seat, 4, &pending_target, CommandId::new());
        assert_eq!(stale, None);
        assert_eq!(store.seat_model_selection(project, seat).unwrap(), newer);
    }

    #[test]
    fn failed_pending_route_does_not_emit_a_second_failure_at_its_new_revision() {
        let directory = TempDir::new().unwrap();
        let (store, project, seat, _, pending_target) = pending_failure_fixture(&directory);
        let failed =
            fail_pending(&store, project, seat, 4, &pending_target, CommandId::new()).unwrap();
        let cursor = store.snapshot(project).unwrap().cursor;

        assert_eq!(
            fail_pending(
                &store,
                project,
                seat,
                failed.selection.revision,
                &pending_target,
                CommandId::new(),
            ),
            None
        );
        assert_eq!(store.snapshot(project).unwrap().cursor, cursor);
        assert_eq!(
            store.seat_model_selection(project, seat).unwrap(),
            failed.selection
        );
    }
}
