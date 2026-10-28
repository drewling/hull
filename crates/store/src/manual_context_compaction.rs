#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{
        ArtifactRef, AttemptRouteSnapshot, AttemptState, ProjectRelativePath, QueueItemId,
        RunContext, RunState, SourceRevision, TaskId,
    };
    use tempfile::TempDir;

    struct CompletedSource {
        _directory: TempDir,
        store: Store,
        project: ProjectId,
        seat: SeatId,
        task: TaskId,
        run: RunId,
        attempt: AttemptId,
        owner: OwnerFence,
    }

    #[allow(clippy::too_many_lines)]
    fn completed_source() -> CompletedSource {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("store.sqlite3")).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        store
            .create_project(CommandId::new(), project, "Manual compaction")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Worker", "worker")
            .unwrap();
        store
            .create_task(
                CommandId::new(),
                project,
                task,
                "Source work",
                QueueItemId::new(),
                seat,
            )
            .unwrap();
        let operation = store.begin_project_operation(project).unwrap();
        let operation_ref = operation.as_ref();
        let owner = store
            .acquire_owner(
                seat,
                "manual-compaction-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
                &operation_ref,
            )
            .unwrap()
            .fence;
        let revision = SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"instructions"),
        );
        let run = RunId::new();
        store
            .begin_run(
                CommandId::new(),
                RunContext::new(
                    run,
                    task,
                    Scope::new(project, None, None).unwrap(),
                    owner,
                    vec![revision.clone()],
                ),
                &operation_ref,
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
                    source_revision: revision,
                    credential_ref: None,
                },
                owner,
                &operation_ref,
            )
            .unwrap();
        store
            .commit_transcript(
                CommandId::new(),
                run,
                ArtifactRef {
                    path: ProjectRelativePath::new("transcript/one.json").unwrap(),
                    content_hash: ContentHash::sha256(b"transcript one"),
                    media_type: Some("application/json".to_owned()),
                },
                0,
                owner,
                &operation_ref,
            )
            .unwrap();
        store
            .transition_attempt(
                CommandId::new(),
                run,
                attempt,
                AttemptState::Completed,
                owner,
                &operation_ref,
            )
            .unwrap();
        store
            .transition_run(
                CommandId::new(),
                run,
                RunState::Completed,
                owner,
                &operation_ref,
            )
            .unwrap();
        operation.bind_generation(run, attempt).unwrap();
        operation.complete_generation(&store).unwrap();
        CompletedSource {
            _directory: directory,
            store,
            project,
            seat,
            task,
            run,
            attempt,
            owner,
        }
    }

    fn manual_request(source: &CompletedSource) -> ManualContextCheckpointRequest {
        let snapshot = source
            .store
            .context_transcript_snapshot(source.run)
            .unwrap();
        let source_event_cursor = source
            .store
            .seat_view_snapshot(source.project, 1)
            .unwrap()
            .cursor;
        ManualContextCheckpointRequest {
            command_id: CommandId::new(),
            project: source.project,
            seat: source.seat,
            owner: source.owner,
            source_run: source.run,
            source_attempt: source.attempt,
            expected_revision: 0,
            expected_parent: None,
            source_high_water: snapshot.high_water,
            source_transcript_fingerprint: snapshot.fingerprint,
            source_event_cursor,
            covered_message_count: 1,
            covered_through: Some(MessageId::new()),
            source_prefix_hash: ContentHash::sha256(b"covered transcript prefix"),
            stable_request_fingerprint: ContentHash::sha256(b"user summary instruction"),
            format_version: 1,
            summary_version: 1,
            now: Timestamp::from_utc(chrono::Utc::now()),
        }
    }

    #[test]
    fn manual_checkpoint_preflights_then_replays_receipt_before_rechecking_owner() {
        let source = completed_source();
        let operation = source
            .store
            .begin_project_operation(source.project)
            .unwrap();
        let mut request = manual_request(&source);
        assert_eq!(
            source
                .store
                .lookup_manual_context_checkpoint_receipt(&request, &operation.as_ref())
                .unwrap(),
            None
        );
        let receipt = source
            .store
            .admit_manual_context_checkpoint(
                AdmitManualContextCheckpointInput {
                    request: request.clone(),
                    checkpoint_hash: ContentHash::sha256(b"summary artifact"),
                },
                &operation.as_ref(),
            )
            .unwrap();
        assert_eq!(receipt.revision, 1);
        assert_eq!(receipt.source_run, source.run);
        assert_eq!(receipt.source_attempt, source.attempt);
        assert_eq!(
            source
                .store
                .with_connection(|connection| {
                    connection
                        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                            row.get::<_, i64>(0)
                        })
                        .map_err(StoreError::from)
                })
                .unwrap(),
            0
        );
        assert_eq!(
            source
                .store
                .manual_context_checkpoint_admissions(source.project, source.seat)
                .unwrap(),
            vec![receipt.clone()]
        );

        request.owner.generation = Generation::new(99).unwrap();
        assert_eq!(
            source
                .store
                .lookup_manual_context_checkpoint_receipt(&request, &operation.as_ref())
                .unwrap(),
            Some(receipt.clone()),
            "same command replays before validating a later owner fence"
        );
        request.stable_request_fingerprint = ContentHash::sha256(b"different user instruction");
        assert!(matches!(
            source
                .store
                .lookup_manual_context_checkpoint_receipt(&request, &operation.as_ref()),
            Err(StoreError::CommandPayloadConflict)
        ));
        let events = source
            .store
            .events_after(source.project, EventCursor::new(0), 100)
            .unwrap();
        assert_eq!(
            events
                .events
                .iter()
                .filter(|event| matches!(
                    event.event,
                    DomainEvent::ContextCheckpointManuallyAdmitted { .. }
                ))
                .count(),
            1
        );
    }

    #[test]
    fn manual_checkpoint_rechecks_source_snapshot_after_preflight() {
        let source = completed_source();
        let operation = source
            .store
            .begin_project_operation(source.project)
            .unwrap();
        let request = manual_request(&source);
        assert_eq!(
            source
                .store
                .lookup_manual_context_checkpoint_receipt(&request, &operation.as_ref())
                .unwrap(),
            None
        );

        let transcript_operation = source
            .store
            .begin_project_operation(source.project)
            .unwrap();
        source
            .store
            .commit_transcript(
                CommandId::new(),
                source.run,
                ArtifactRef {
                    path: ProjectRelativePath::new("transcript/two.json").unwrap(),
                    content_hash: ContentHash::sha256(b"transcript two"),
                    media_type: Some("application/json".to_owned()),
                },
                1,
                source.owner,
                &transcript_operation.as_ref(),
            )
            .unwrap();
        transcript_operation
            .bind_generation(source.run, source.attempt)
            .unwrap();
        transcript_operation
            .complete_generation(&source.store)
            .unwrap();

        assert!(matches!(
            source.store.admit_manual_context_checkpoint(
                AdmitManualContextCheckpointInput {
                    request,
                    checkpoint_hash: ContentHash::sha256(b"stale summary"),
                },
                &operation.as_ref(),
            ),
            Err(StoreError::RevisionConflict)
        ));
        assert_eq!(
            source
                .store
                .manual_context_checkpoint_admissions(source.project, source.seat)
                .unwrap(),
            Vec::<ManualContextCheckpointAdmission>::new()
        );
    }

    #[test]
    fn completed_intervening_run_invalidates_manual_checkpoint_preflight() {
        let source = completed_source();
        let operation = source
            .store
            .begin_project_operation(source.project)
            .unwrap();
        let request = manual_request(&source);
        assert_eq!(
            source
                .store
                .lookup_manual_context_checkpoint_receipt(&request, &operation.as_ref())
                .unwrap(),
            None
        );

        let intervening = source
            .store
            .begin_project_operation(source.project)
            .unwrap();
        let revision = SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"instructions"),
        );
        let run = RunId::new();
        source
            .store
            .begin_run(
                CommandId::new(),
                RunContext::new(
                    run,
                    source.task,
                    Scope::new(source.project, None, None).unwrap(),
                    source.owner,
                    vec![revision.clone()],
                ),
                &intervening.as_ref(),
            )
            .unwrap();
        let attempt = AttemptId::new();
        source
            .store
            .start_attempt(
                CommandId::new(),
                run,
                attempt,
                AttemptRouteSnapshot {
                    provider: "fixture".into(),
                    route: "fixture-route".into(),
                    model: "fixture-model".into(),
                    source_revision: revision,
                    credential_ref: None,
                },
                source.owner,
                &intervening.as_ref(),
            )
            .unwrap();
        source
            .store
            .transition_attempt(
                CommandId::new(),
                run,
                attempt,
                AttemptState::Completed,
                source.owner,
                &intervening.as_ref(),
            )
            .unwrap();
        source
            .store
            .transition_run(
                CommandId::new(),
                run,
                RunState::Completed,
                source.owner,
                &intervening.as_ref(),
            )
            .unwrap();
        intervening.bind_generation(run, attempt).unwrap();
        intervening.complete_generation(&source.store).unwrap();

        assert!(matches!(
            source.store.admit_manual_context_checkpoint(
                AdmitManualContextCheckpointInput {
                    request,
                    checkpoint_hash: ContentHash::sha256(b"stale summary"),
                },
                &operation.as_ref(),
            ),
            Err(StoreError::RevisionConflict)
        ));
    }

    #[test]
    fn manual_checkpoint_scope_is_validated_before_receipt_replay() {
        let source = completed_source();
        let operation = source
            .store
            .begin_project_operation(source.project)
            .unwrap();
        let request = manual_request(&source);
        let receipt = source
            .store
            .admit_manual_context_checkpoint(
                AdmitManualContextCheckpointInput {
                    request: request.clone(),
                    checkpoint_hash: ContentHash::sha256(b"summary artifact"),
                },
                &operation.as_ref(),
            )
            .unwrap();
        let other_project = ProjectId::new();
        let other_seat = SeatId::new();
        source
            .store
            .create_project(CommandId::new(), other_project, "Other project")
            .unwrap();
        source
            .store
            .create_seat(
                CommandId::new(),
                other_project,
                other_seat,
                "Other",
                "worker",
            )
            .unwrap();
        let mut foreign_scope = request;
        foreign_scope.seat = other_seat;
        foreign_scope.owner.seat = other_seat;
        let replay = source
            .store
            .lookup_manual_context_checkpoint_receipt(&foreign_scope, &operation.as_ref());
        assert!(
            matches!(replay, Err(StoreError::SeatNotFound)),
            "{replay:?}"
        );
        assert_eq!(
            source
                .store
                .lookup_manual_context_checkpoint_receipt(
                    &receipt_request(&receipt, &source),
                    &operation.as_ref(),
                )
                .unwrap(),
            Some(receipt)
        );
    }

    fn receipt_request(
        receipt: &ManualContextCheckpointReceipt,
        source: &CompletedSource,
    ) -> ManualContextCheckpointRequest {
        let mut request = manual_request(source);
        request.command_id = receipt.command_id;
        request.expected_revision = receipt.revision - 1;
        request.expected_parent = receipt.parent_hash.clone();
        request.source_high_water = receipt.source_high_water;
        request.source_transcript_fingerprint = receipt.source_transcript_fingerprint.clone();
        request.source_event_cursor = receipt.source_event_cursor;
        request.covered_message_count = receipt.covered_message_count;
        request.covered_through = receipt.covered_through;
        request.source_prefix_hash = receipt.source_prefix_hash.clone();
        request.owner.generation = receipt.owner_generation;
        request.format_version = receipt.format_version;
        request.summary_version = receipt.summary_version;
        request
    }
}
use super::{
    Actor, AggregateId, AttemptId, CommandId, ContentHash, DomainEvent, EventCursor, Generation,
    OwnerFence, ProjectId, RunId, Scope, SeatId, Store, StoreError, Timestamp, append_event,
    next_aggregate_version, parse_id, payload_hash, replay_receipt, save_receipt, validate_fence,
};
use hull_core::MessageId;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

/// Stable request to admit a summary of a completed, same-seat source transcript.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ManualContextCheckpointRequest {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub owner: OwnerFence,
    pub source_run: RunId,
    pub source_attempt: AttemptId,
    pub expected_revision: u64,
    pub expected_parent: Option<ContentHash>,
    pub source_high_water: Option<u64>,
    pub source_transcript_fingerprint: ContentHash,
    /// Project event cursor captured with the source snapshot, preventing intervening run churn.
    pub source_event_cursor: EventCursor,
    pub covered_message_count: u64,
    pub covered_through: Option<MessageId>,
    pub source_prefix_hash: ContentHash,
    pub stable_request_fingerprint: ContentHash,
    pub format_version: u32,
    pub summary_version: u32,
    pub now: Timestamp,
}

/// Result-only artifact content supplied after the summary has been written and verified.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdmitManualContextCheckpointInput {
    pub request: ManualContextCheckpointRequest,
    pub checkpoint_hash: ContentHash,
}

/// Durable command receipt for a manually requested checkpoint.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ManualContextCheckpointReceipt {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub revision: u64,
    pub checkpoint_hash: ContentHash,
    pub parent_hash: Option<ContentHash>,
    pub source_run: RunId,
    pub source_attempt: AttemptId,
    pub source_high_water: Option<u64>,
    pub source_transcript_fingerprint: ContentHash,
    pub source_event_cursor: EventCursor,
    pub covered_message_count: u64,
    pub covered_through: Option<MessageId>,
    pub source_prefix_hash: ContentHash,
    pub owner_generation: Generation,
    pub format_version: u32,
    pub summary_version: u32,
    pub cursor: EventCursor,
}

/// Alias used by startup consumers when merging manual and run-based admissions.
pub type ManualContextCheckpointAdmission = ManualContextCheckpointReceipt;

pub(super) fn migrate(connection: &mut Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > super::CURRENT_SCHEMA_VERSION {
        return Err(StoreError::MalformedRecord);
    }
    if version < 31 {
        connection.pragma_update(None, "foreign_keys", "OFF")?;
        let result = (|| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
            transaction.execute_batch(
                "CREATE TABLE context_compaction_checkpoints_v31(
                    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                    seat_id TEXT NOT NULL,
                    revision INTEGER NOT NULL CHECK(revision > 0),
                    checkpoint_hash TEXT NOT NULL,
                    parent_hash TEXT,
                    authority_run TEXT,
                    authority_attempt TEXT,
                    manual_command_id TEXT UNIQUE REFERENCES receipts(command_id),
                    source_run TEXT NOT NULL,
                    source_attempt TEXT NOT NULL,
                    source_high_water INTEGER CHECK(source_high_water IS NULL OR source_high_water >= 0),
                    source_transcript_fingerprint TEXT NOT NULL,
                    covered_message_count INTEGER NOT NULL CHECK(covered_message_count >= 0),
                    covered_through TEXT,
                    source_prefix_hash TEXT NOT NULL,
                    owner_generation INTEGER NOT NULL CHECK(owner_generation > 0),
                    format_version INTEGER NOT NULL CHECK(format_version > 0),
                    summary_version INTEGER NOT NULL CHECK(summary_version > 0),
                    PRIMARY KEY(project_id,seat_id,revision),
                    UNIQUE(project_id,seat_id,checkpoint_hash),
                    CHECK((manual_command_id IS NULL AND authority_run IS NOT NULL AND authority_attempt IS NOT NULL)
                       OR (manual_command_id IS NOT NULL AND authority_run IS NULL AND authority_attempt IS NULL)),
                    FOREIGN KEY(authority_run,authority_attempt) REFERENCES attempts(run_id,attempt_id),
                    FOREIGN KEY(source_run,source_attempt) REFERENCES attempts(run_id,attempt_id),
                    FOREIGN KEY(project_id,seat_id,parent_hash)
                        REFERENCES context_compaction_checkpoints_v31(project_id,seat_id,checkpoint_hash)
                );
                INSERT INTO context_compaction_checkpoints_v31(
                    project_id,seat_id,revision,checkpoint_hash,parent_hash,authority_run,authority_attempt,
                    manual_command_id,source_run,source_attempt,source_high_water,
                    source_transcript_fingerprint,covered_message_count,covered_through,
                    source_prefix_hash,owner_generation,format_version,summary_version)
                SELECT project_id,seat_id,revision,checkpoint_hash,parent_hash,authority_run,authority_attempt,
                    NULL,source_run,source_attempt,source_high_water,source_transcript_fingerprint,
                    covered_message_count,covered_through,source_prefix_hash,owner_generation,format_version,summary_version
                FROM context_compaction_checkpoints ORDER BY project_id,seat_id,revision;
                DROP TABLE context_compaction_checkpoints;
                ALTER TABLE context_compaction_checkpoints_v31 RENAME TO context_compaction_checkpoints;
                PRAGMA user_version=31;",
            )?;
            transaction.commit()?;
            Ok::<(), StoreError>(())
        })();
        connection.pragma_update(None, "foreign_keys", "ON")?;
        result?;
        let violations: i64 =
            connection.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })?;
        if violations != 0 {
            return Err(StoreError::MalformedRecord);
        }
    }
    Ok(())
}

impl Store {
    /// Returns a prior receipt before provider work, or validates the request against current Store state.
    ///
    /// # Errors
    /// Returns an error for invalid project/seat scope, a conflicting command payload, stale owner
    /// or transcript state, human-control restrictions, or malformed persisted records.
    pub fn lookup_manual_context_checkpoint_receipt(
        &self,
        request: &ManualContextCheckpointRequest,
        operation: &super::ProjectOperationRef,
    ) -> Result<Option<ManualContextCheckpointReceipt>, StoreError> {
        let _operation_use = operation.enter(self, request.project)?;
        validate_shape(request)?;
        let hash = request_hash(request)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_seat(&transaction, request.project, request.seat)?;
            if let Some(receipt) = replay_receipt(&transaction, request.command_id, &hash)? {
                return Ok(Some(receipt));
            }
            validate_admission(&transaction, request)?;
            Ok(None)
        })
    }

    /// Atomically admits a manually requested checkpoint and its event and command receipt.
    ///
    /// # Errors
    /// Returns an error for an invalid permit, conflicting receipt, stale owner/source/lineage,
    /// restricted human-control state, or failed persistence.
    #[allow(clippy::needless_pass_by_value)]
    pub fn admit_manual_context_checkpoint(
        &self,
        input: AdmitManualContextCheckpointInput,
        operation: &super::ProjectOperationRef,
    ) -> Result<ManualContextCheckpointReceipt, StoreError> {
        let request = &input.request;
        let _operation_use = operation.enter(self, request.project)?;
        validate_shape(request)?;
        let hash = request_hash(request)?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_project_seat(&transaction, request.project, request.seat)?;
            if let Some(receipt) = replay_receipt(&transaction, request.command_id, &hash)? {
                return Ok(receipt);
            }
            validate_admission(&transaction, request)?;
            let current: Option<i64> = transaction.query_row(
                "SELECT MAX(revision) FROM context_compaction_checkpoints WHERE project_id=?1 AND seat_id=?2",
                params![request.project.to_string(), request.seat.to_string()], |row| row.get(0))?;
            let revision = current.unwrap_or(0).checked_add(1).ok_or(StoreError::MalformedRecord)?;
            let scope = Scope::new(request.project, None, None).map_err(|_| StoreError::MalformedRecord)?;
            let aggregate_version = next_aggregate_version(&transaction, "seat", &request.seat.to_string())?;
            let cursor = append_event(
                &transaction, &scope, AggregateId::Seat(request.seat), aggregate_version,
                request.command_id, Actor::User,
                DomainEvent::ContextCheckpointManuallyAdmitted {
                    revision: u64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    checkpoint_hash: input.checkpoint_hash.clone(),
                    parent_hash: request.expected_parent.clone(),
                    source_run: request.source_run,
                    source_attempt: request.source_attempt,
                },
            )?;
            let receipt = ManualContextCheckpointReceipt {
                command_id: request.command_id, project: request.project, seat: request.seat,
                revision: u64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                checkpoint_hash: input.checkpoint_hash.clone(), parent_hash: request.expected_parent.clone(),
                source_run: request.source_run, source_attempt: request.source_attempt,
                source_high_water: request.source_high_water,
                source_transcript_fingerprint: request.source_transcript_fingerprint.clone(),
                source_event_cursor: request.source_event_cursor,
                covered_message_count: request.covered_message_count, covered_through: request.covered_through,
                source_prefix_hash: request.source_prefix_hash.clone(), owner_generation: request.owner.generation,
                format_version: request.format_version, summary_version: request.summary_version, cursor,
            };
            save_receipt(&transaction, &hash, &receipt)?;
            transaction.execute(
                "INSERT INTO context_compaction_checkpoints(
                    project_id,seat_id,revision,checkpoint_hash,parent_hash,authority_run,authority_attempt,
                    manual_command_id,source_run,source_attempt,source_high_water,source_transcript_fingerprint,
                    covered_message_count,covered_through,source_prefix_hash,owner_generation,format_version,summary_version)
                 VALUES(?1,?2,?3,?4,?5,NULL,NULL,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
                params![request.project.to_string(), request.seat.to_string(), revision,
                    input.checkpoint_hash.to_string(), request.expected_parent.as_ref().map(ToString::to_string),
                    request.command_id.to_string(), request.source_run.to_string(), request.source_attempt.to_string(),
                    request.source_high_water.map(i64::try_from).transpose().map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    request.source_transcript_fingerprint.to_string(), i64::try_from(request.covered_message_count).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    request.covered_through.map(|id| id.to_string()), request.source_prefix_hash.to_string(),
                    i64::try_from(request.owner.generation.get()).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    i64::from(request.format_version), i64::from(request.summary_version)])?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Lists persisted, currently valid manual checkpoint receipts for a project seat.
    ///
    /// # Errors
    /// Returns `SeatNotFound` when the seat does not belong to the project and a database or
    /// malformed-receipt error if persisted admission data cannot be read.
    pub fn manual_context_checkpoint_admissions(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Vec<ManualContextCheckpointAdmission>, StoreError> {
        self.with_connection(|connection| {
            validate_project_seat(connection, project, seat)?;
            let mut statement = connection.prepare(
                "SELECT r.receipt_json FROM context_compaction_checkpoints c
                 JOIN receipts r ON r.command_id=c.manual_command_id
                 WHERE c.project_id=?1 AND c.seat_id=?2
                   AND NOT EXISTS (
                       SELECT 1 FROM context_compaction_checkpoint_invalidations i
                        WHERE i.project_id=c.project_id AND i.seat_id=c.seat_id
                          AND i.checkpoint_revision=c.revision)
                 ORDER BY c.revision",
            )?;
            let rows = statement
                .query_map(params![project.to_string(), seat.to_string()], |row| {
                    row.get::<_, String>(0)
                })?;
            rows.map(|row| {
                serde_json::from_str(&row?)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
            })
            .collect()
        })
    }
}

fn validate_shape(request: &ManualContextCheckpointRequest) -> Result<(), StoreError> {
    if request.owner.seat != request.seat
        || request.covered_message_count == 0
        || request.covered_message_count > i64::MAX as u64
        || request.covered_through.is_none()
        || request.expected_revision > i64::MAX as u64
        || request.format_version == 0
        || request.summary_version == 0
    {
        return Err(StoreError::InvalidTransition);
    }
    Ok(())
}

fn request_hash(request: &ManualContextCheckpointRequest) -> Result<ContentHash, StoreError> {
    payload_hash(
        "manual_context_checkpoint",
        &(
            request.project,
            request.seat,
            request.source_run,
            request.source_attempt,
            request.expected_revision,
            request.expected_parent.as_ref(),
            request.source_high_water,
            &request.source_transcript_fingerprint,
            request.source_event_cursor,
            request.covered_message_count,
            request.covered_through,
            &request.source_prefix_hash,
            &request.stable_request_fingerprint,
            request.format_version,
            request.summary_version,
        ),
    )
}

fn validate_project_seat(
    connection: &Connection,
    project: ProjectId,
    seat: SeatId,
) -> Result<(), StoreError> {
    let exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1 AND project_id=?2)",
        params![seat.to_string(), project.to_string()],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(StoreError::SeatNotFound);
    }
    Ok(())
}

fn validate_admission(
    transaction: &Transaction<'_>,
    request: &ManualContextCheckpointRequest,
) -> Result<(), StoreError> {
    validate_fence(transaction, request.owner)?;
    super::seat_view::ensure_automatic_admission(
        transaction,
        request.project,
        request.seat,
        request.now,
    )?;
    let active: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE project_id=?1 AND owner_seat=?2 AND state IN ('running','uncertain'))
         OR EXISTS(SELECT 1 FROM attempts a JOIN runs r ON r.id=a.run_id WHERE r.project_id=?1 AND a.owner_seat=?2 AND a.state='running')",
        params![request.project.to_string(), request.seat.to_string()], |row| row.get(0))?;
    if active {
        return Err(StoreError::InvalidTransition);
    }
    let source: Option<(String,String,String,String)> = transaction.query_row(
        "SELECT r.project_id,r.state,a.owner_seat,a.state FROM runs r JOIN attempts a ON a.run_id=r.id WHERE r.id=?1 AND a.attempt_id=?2",
        params![request.source_run.to_string(),request.source_attempt.to_string()],
        |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?))).optional()?;
    let Some((project, run_state, seat, attempt_state)) = source else {
        return Err(StoreError::AttemptNotFound);
    };
    if parse_id::<ProjectId>(&project)? != request.project
        || parse_id::<SeatId>(&seat)? != request.seat
        || run_state != "completed"
        || attempt_state != "completed"
    {
        return Err(StoreError::InvalidTransition);
    }
    let (_, snapshot) =
        super::context_compaction::load_transcript_source(transaction, request.source_run)?;
    if snapshot.high_water != request.source_high_water
        || snapshot.fingerprint != request.source_transcript_fingerprint
    {
        return Err(StoreError::RevisionConflict);
    }
    let project_cursor: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(cursor),0) FROM events WHERE project_id=?1",
        [request.project.to_string()],
        |row| row.get(0),
    )?;
    if u64::try_from(project_cursor)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?
        != request.source_event_cursor.get()
    {
        return Err(StoreError::RevisionConflict);
    }
    let (max_revision, tip): (Option<i64>, Option<String>) = transaction.query_row(
        "SELECT MAX(revision),(SELECT checkpoint_hash FROM context_compaction_checkpoints c
          WHERE c.project_id=?1 AND c.seat_id=?2 AND NOT EXISTS (
            SELECT 1 FROM context_compaction_checkpoint_invalidations i WHERE i.project_id=c.project_id AND i.seat_id=c.seat_id AND i.checkpoint_revision=c.revision)
          ORDER BY revision DESC LIMIT 1)
         FROM context_compaction_checkpoints WHERE project_id=?1 AND seat_id=?2",
        params![request.project.to_string(),request.seat.to_string()], |row| Ok((row.get(0)?,row.get(1)?)))?;
    if u64::try_from(max_revision.unwrap_or(0))
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?
        != request.expected_revision
        || tip != request.expected_parent.as_ref().map(ToString::to_string)
    {
        return Err(StoreError::RevisionConflict);
    }
    if let Some(parent) = &request.expected_parent {
        let parent: Option<(i64, i64)> = transaction
            .query_row(
                "SELECT covered_message_count,owner_generation FROM context_compaction_checkpoints
                 WHERE project_id=?1 AND seat_id=?2 AND checkpoint_hash=?3",
                params![
                    request.project.to_string(),
                    request.seat.to_string(),
                    parent.to_string()
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((parent_coverage, parent_generation)) = parent else {
            return Err(StoreError::RevisionConflict);
        };
        let parent_coverage = u64::try_from(parent_coverage)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
        let parent_generation = u64::try_from(parent_generation)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
        let generation = request.owner.generation.get();
        if request.covered_message_count < parent_coverage
            || generation < parent_generation
            || (request.covered_message_count == parent_coverage && generation == parent_generation)
        {
            return Err(StoreError::RevisionConflict);
        }
    }
    Ok(())
}
