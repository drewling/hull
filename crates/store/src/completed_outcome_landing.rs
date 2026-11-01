use super::{
    Actor, AggregateId, AttemptId, CommandId, CommitReceipt, ContentHash, DomainEvent, EventCursor,
    EventEnvelope, Generation, OwnerFence, ProjectId, ProjectOperationRef, QueueItemId, RunId,
    SeatId, Store, StoreError, TaskId, append_event, next_aggregate_version, parse_id,
    payload_hash, replay_receipt, save_receipt,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

mod no_dispatch;

/// The exact Store evidence Runtime observed when whole-work completion succeeded.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CompletedOutcomeLandingInput {
    pub command_id: CommandId,
    pub completion_command_id: CommandId,
    pub run: RunId,
    pub attempt: AttemptId,
    pub fence: OwnerFence,
    pub outcome_revision: u64,
}

/// Result of admitting one post-completion landing dispatch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompletedOutcomeLandingAdmission {
    pub receipt: CommitReceipt,
    pub newly_admitted: bool,
}

#[derive(Serialize, Deserialize)]
struct LandingReceipt {
    command_id: CommandId,
    run: RunId,
    attempt: AttemptId,
    fence: OwnerFence,
    completion_command_id: CommandId,
    outcome_revision: u64,
    receipt: CommitReceipt,
}

type RunRow = (String, String, String, Option<String>, Option<String>);

impl Store {
    /// Durably admits exactly one landing dispatch for the current completed outcome.
    ///
    /// The completion command must have a persisted receipt and matching outcome and queue-close
    /// events. Replays return the original receipt with `newly_admitted` false, so they cannot
    /// authorize another external dispatch.
    ///
    /// # Errors
    ///
    /// Returns an error when the operation is invalid, completion evidence is stale or mismatched,
    /// the admission was already consumed by another command, or persistence fails.
    pub fn admit_completed_outcome_landing(
        &self,
        input: &CompletedOutcomeLandingInput,
        operation: &ProjectOperationRef,
    ) -> Result<CompletedOutcomeLandingAdmission, StoreError> {
        let _operation_use = operation.enter_run(self, input.run)?;
        let payload_hash = payload_hash(
            "completed_outcome_landing_v1",
            &(
                input.run,
                input.attempt,
                input.fence,
                input.completion_command_id,
                input.outcome_revision,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let admission = admit_landing_in_transaction(
                &transaction,
                input,
                operation.project(),
                &payload_hash,
            )?;
            transaction.commit()?;
            Ok(admission)
        })
    }
}

fn admit_landing_in_transaction(
    transaction: &Transaction<'_>,
    input: &CompletedOutcomeLandingInput,
    project: ProjectId,
    payload_hash: &ContentHash,
) -> Result<CompletedOutcomeLandingAdmission, StoreError> {
    let context = super::load_run_context(transaction, input.run)?;
    if context.scope.project() != project {
        return Err(StoreError::InvalidOperationPermit);
    }
    if let Some(stored) =
        replay_receipt::<LandingReceipt>(transaction, input.command_id, payload_hash)?
    {
        if stored.run != input.run
            || stored.attempt != input.attempt
            || stored.fence != input.fence
            || stored.completion_command_id != input.completion_command_id
            || stored.outcome_revision != input.outcome_revision
        {
            return Err(StoreError::CommandPayloadConflict);
        }
        return Ok(CompletedOutcomeLandingAdmission {
            receipt: stored.receipt,
            newly_admitted: false,
        });
    }
    let already_admitted: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM receipts WHERE payload_hash=?1)",
        [payload_hash.as_str()],
        |row| row.get(0),
    )?;
    if already_admitted {
        return Err(StoreError::InvalidTransition);
    }

    validate_landing_binding(transaction, input, project)?;
    let version = next_aggregate_version(transaction, "attempt", &input.attempt.to_string())?;
    let cursor = append_event(
        transaction,
        &context.scope,
        AggregateId::Attempt(input.attempt),
        version,
        input.command_id,
        Actor::Seat(input.fence.seat),
        DomainEvent::ProviderInvocationMayHaveDispatched {
            run: input.run,
            attempt: input.attempt,
        },
    )?;
    let changed = transaction.execute(
        "UPDATE attempts SET provider_dispatch_certainty='may_have_dispatched' WHERE run_id=?1 AND attempt_id=?2 AND state='running' AND owner_seat=?3 AND owner_generation=?4",
        params![
            input.run.to_string(),
            input.attempt.to_string(),
            input.fence.seat.to_string(),
            i64::try_from(input.fence.generation.get())
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        ],
    )?;
    if changed != 1 {
        return Err(StoreError::WrongOwner);
    }
    let receipt = CommitReceipt {
        command_id: input.command_id,
        first_cursor: Some(cursor),
        last_cursor: Some(cursor),
        task: Some(context.task),
        queue_item: None,
    };
    save_receipt(
        transaction,
        payload_hash,
        &LandingReceipt {
            command_id: input.command_id,
            run: input.run,
            attempt: input.attempt,
            fence: input.fence,
            completion_command_id: input.completion_command_id,
            outcome_revision: input.outcome_revision,
            receipt: receipt.clone(),
        },
    )?;
    Ok(CompletedOutcomeLandingAdmission {
        receipt,
        newly_admitted: true,
    })
}

fn validate_landing_binding(
    transaction: &Transaction<'_>,
    input: &CompletedOutcomeLandingInput,
    project: ProjectId,
) -> Result<(), StoreError> {
    super::validate_fence(transaction, input.fence)?;
    let run_row: Option<RunRow> = transaction
        .query_row(
            "SELECT project_id,state,task_id,source_queue_item_id,current_attempt_id FROM runs WHERE id=?1",
            [input.run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .optional()?;
    let Some((run_project, state, task_text, source_text, current_attempt)) = run_row else {
        return Err(StoreError::RunNotFound);
    };
    if parse_id::<ProjectId>(&run_project)? != project {
        return Err(StoreError::ProjectNotFound);
    }
    if state != "running" || current_attempt.as_deref() != Some(&input.attempt.to_string()) {
        return Err(StoreError::WrongOwner);
    }
    let task = parse_id::<TaskId>(&task_text)?;
    let source = source_text.ok_or(StoreError::WrongOwner)?;
    let item = parse_id::<QueueItemId>(&source)?;
    let attempt_row: Option<(String, String, i64)> = transaction
        .query_row(
            "SELECT state,owner_seat,owner_generation FROM attempts WHERE run_id=?1 AND attempt_id=?2",
            params![input.run.to_string(), input.attempt.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((attempt_state, owner_text, generation)) = attempt_row else {
        return Err(StoreError::AttemptNotFound);
    };
    let stored_fence = OwnerFence::new(
        parse_id::<SeatId>(&owner_text)?,
        Generation::new(
            u64::try_from(generation)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        )
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
    );
    if attempt_state != "running" || stored_fence != input.fence {
        return Err(StoreError::WrongOwner);
    }

    let source_valid: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM queue_items WHERE id=?1 AND task_id=?2 AND owner=?3 AND state='completed' AND successor IS NULL)",
        params![item.to_string(), task.to_string(), input.fence.seat.to_string()],
        |row| row.get(0),
    )?;
    if !source_valid {
        return Err(StoreError::WrongOwner);
    }

    let revision = i64::try_from(input.outcome_revision)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let outcome: Option<(i64, String, String, String, String)> = transaction
        .query_row(
            "SELECT o.revision,o.source_item_id,o.source_run_id,o.source_attempt_id,o.actor_json FROM work_outcomes o WHERE o.task_id=?1",
            [task.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .optional()?;
    let Some((stored_revision, outcome_item, outcome_run, outcome_attempt, actor_json)) = outcome
    else {
        return Err(StoreError::WrongOwner);
    };
    if stored_revision != revision
        || outcome_item != item.to_string()
        || outcome_run != input.run.to_string()
        || outcome_attempt != input.attempt.to_string()
        || serde_json::from_str::<Actor>(&actor_json)? != Actor::Seat(input.fence.seat)
    {
        return Err(StoreError::WrongOwner);
    }

    let current_revision: i64 = transaction.query_row(
        "SELECT revision FROM work_intents WHERE task_id=?1",
        [task.to_string()],
        |row| row.get(0),
    )?;
    let accepted_revision: Option<Option<i64>> = transaction
        .query_row(
            "SELECT outcome_revision FROM work_acceptances WHERE task_id=?1",
            [task.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    if current_revision != revision && accepted_revision.flatten() != Some(revision) {
        return Err(StoreError::WrongOwner);
    }

    validate_completion_receipt(transaction, input, project, task, item)?;
    Ok(())
}

fn validate_completion_receipt(
    transaction: &Transaction<'_>,
    input: &CompletedOutcomeLandingInput,
    project: ProjectId,
    task: TaskId,
    item: QueueItemId,
) -> Result<(), StoreError> {
    let stored_json: Option<Option<String>> = transaction
        .query_row(
            "SELECT CASE WHEN length(CAST(receipt_json AS BLOB))<=65536 THEN receipt_json END FROM receipts WHERE command_id=?1",
            [input.completion_command_id.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    let json = stored_json
        .ok_or(StoreError::WrongOwner)?
        .ok_or(StoreError::MalformedRecord)?;
    let receipt: CommitReceipt = serde_json::from_str(&json)?;
    let first = receipt.first_cursor.ok_or(StoreError::WrongOwner)?;
    let last = receipt.last_cursor.ok_or(StoreError::WrongOwner)?;
    if receipt.command_id != input.completion_command_id
        || receipt.task != Some(task)
        || receipt.queue_item != Some(item)
        || first.get() > last.get()
    {
        return Err(StoreError::WrongOwner);
    }
    let first_event = load_event(transaction, first)?;
    let last_event = load_event(transaction, last)?;
    let DomainEvent::WorkOutcomeDeclared {
        task: event_task,
        item: event_item,
        run,
        attempt,
        revision,
        ..
    } = first_event.event
    else {
        return Err(StoreError::WrongOwner);
    };
    if first_event.correlation != input.completion_command_id
        || first_event.scope.project() != Some(project)
        || first_event.aggregate != AggregateId::Task(task)
        || first_event.actor != Actor::Seat(input.fence.seat)
        || event_task != task
        || event_item != item
        || run != input.run
        || attempt != input.attempt
        || revision != input.outcome_revision
    {
        return Err(StoreError::WrongOwner);
    }
    let DomainEvent::QueueItemClosed {
        task: closed_task,
        item: closed_item,
        reason: super::QueueItemCloseReason::Completed,
        successor: None,
    } = last_event.event
    else {
        return Err(StoreError::WrongOwner);
    };
    if last_event.correlation != input.completion_command_id
        || last_event.scope.project() != Some(project)
        || last_event.aggregate != AggregateId::QueueItem(item)
        || last_event.actor != Actor::Seat(input.fence.seat)
        || closed_task != task
        || closed_item != item
    {
        return Err(StoreError::WrongOwner);
    }
    Ok(())
}

fn load_event(
    transaction: &Transaction<'_>,
    cursor: EventCursor,
) -> Result<EventEnvelope, StoreError> {
    let cursor = i64::try_from(cursor.get())
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let payload: Option<(Option<String>, Option<String>)> = transaction
        .query_row(
            "SELECT project_id,CASE WHEN length(CAST(payload AS BLOB))<=131072 THEN payload END FROM events WHERE cursor=?1",
            [cursor],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let (project, payload) = payload.ok_or(StoreError::MalformedRecord)?;
    let event: EventEnvelope = serde_json::from_str(&payload.ok_or(StoreError::MalformedRecord)?)?;
    let cursor = u64::try_from(cursor)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    if event.cursor.get() != cursor || event.scope.project().map(|id| id.to_string()) != project {
        return Err(StoreError::MalformedRecord);
    }
    Ok(event)
}

#[cfg(test)]
mod tests {
    use super::{CompletedOutcomeLandingInput, Store};
    use crate::{CreateWorkInput, ProjectOperationPermit, RecordToolCallNotDispatchedInput};
    use hull_core::{
        AttemptId, AttemptRouteSnapshot, CommandId, ContentHash, Generation, OwnerFence, ProjectId,
        ProjectRelativePath, QueueItemId, RunContext, RunId, Scope, SeatId, SourceRevision, TaskId,
        Timestamp, ToolActivityCategory, ToolCallId, ToolCallNoDispatchOutcome,
    };
    use tempfile::TempDir;

    struct Fixture {
        _directory: TempDir,
        store: Store,
        operation: ProjectOperationPermit,
        task: TaskId,
        seat: SeatId,
        run: RunId,
        attempt: AttemptId,
        fence: OwnerFence,
        outcome_revision: u64,
        completion_command_id: CommandId,
    }

    fn completed_fixture() -> Fixture {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let item = QueueItemId::new();
        let scope = Scope::new(project, None, None).unwrap();
        store
            .create_project(CommandId::new(), project, "Landing test")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Worker", "worker")
            .unwrap();
        let source_revision = SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"instructions"),
        );
        store
            .create_work(CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope,
                title: "Complete work".into(),
                outcome: "A durable outcome".into(),
                done_condition: "The result is recorded".into(),
                first_obligation: item,
                owner: seat,
                source_revision: Some(source_revision.clone()),
            })
            .unwrap();
        let operation = store.begin_project_operation(project).unwrap();
        let operation_ref = operation.as_ref();
        let fence = store
            .acquire_owner(
                seat,
                "completed-outcome-landing-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
                &operation_ref,
            )
            .unwrap()
            .fence;
        let run = RunId::new();
        store
            .begin_run(
                CommandId::new(),
                RunContext::new(run, task, scope, fence, vec![source_revision.clone()]),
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
                    source_revision,
                    credential_ref: None,
                },
                fence,
                &operation_ref,
            )
            .unwrap();
        let completion_command_id = CommandId::new();
        let completion = store
            .declare_work_completed_with_permit(
                completion_command_id,
                task,
                item,
                run,
                attempt,
                1,
                fence,
                "Done".into(),
                Vec::new(),
                &operation_ref,
            )
            .unwrap();
        assert_eq!(completion.command_id, completion_command_id);
        Fixture {
            _directory: directory,
            store,
            operation,
            task,
            seat,
            run,
            attempt,
            fence,
            outcome_revision: 2,
            completion_command_id,
        }
    }

    fn input(fixture: &Fixture, command_id: CommandId) -> CompletedOutcomeLandingInput {
        CompletedOutcomeLandingInput {
            command_id,
            completion_command_id: fixture.completion_command_id,
            run: fixture.run,
            attempt: fixture.attempt,
            fence: fixture.fence,
            outcome_revision: fixture.outcome_revision,
        }
    }

    fn no_dispatch_input(
        fixture: &Fixture,
        command_id: CommandId,
        call: ToolCallId,
        outcome: ToolCallNoDispatchOutcome,
    ) -> RecordToolCallNotDispatchedInput {
        RecordToolCallNotDispatchedInput {
            command_id,
            run: fixture.run,
            attempt: fixture.attempt,
            call,
            category: ToolActivityCategory::ProjectFile,
            outcome,
            fence: fixture.fence,
        }
    }

    #[test]
    fn landing_admission_is_durable_and_exact_replay_is_not_new() {
        let fixture = completed_fixture();
        let operation = fixture.operation.as_ref();
        let command_id = CommandId::new();
        let first = fixture
            .store
            .admit_completed_outcome_landing(&input(&fixture, command_id), &operation)
            .unwrap();
        assert!(first.newly_admitted);
        let replay = fixture
            .store
            .admit_completed_outcome_landing(&input(&fixture, command_id), &operation)
            .unwrap();
        assert!(!replay.newly_admitted);
        assert_eq!(replay.receipt, first.receipt);
        assert!(
            fixture
                .store
                .admit_completed_outcome_landing(&input(&fixture, CommandId::new()), &operation,)
                .is_err()
        );
    }

    #[test]
    fn landing_admission_rejects_stale_revision_and_wrong_attempt_fence() {
        let fixture = completed_fixture();
        let operation = fixture.operation.as_ref();
        let mut stale = input(&fixture, CommandId::new());
        stale.outcome_revision -= 1;
        assert!(
            fixture
                .store
                .admit_completed_outcome_landing(&stale, &operation)
                .is_err()
        );

        let mut wrong_fence = input(&fixture, CommandId::new());
        wrong_fence.fence = OwnerFence::new(
            fixture.seat,
            Generation::new(fixture.fence.generation.get() + 1).unwrap(),
        );
        assert!(
            fixture
                .store
                .admit_completed_outcome_landing(&wrong_fence, &operation)
                .is_err()
        );

        let mut wrong_completion = input(&fixture, CommandId::new());
        wrong_completion.completion_command_id = CommandId::new();
        assert!(
            fixture
                .store
                .admit_completed_outcome_landing(&wrong_completion, &operation)
                .is_err()
        );

        fixture
            .store
            .with_connection(|connection| {
                connection.execute(
                    "UPDATE work_intents SET revision=revision+1 WHERE task_id=?1",
                    [fixture.task.to_string()],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(
            fixture
                .store
                .admit_completed_outcome_landing(&input(&fixture, CommandId::new()), &operation)
                .is_err()
        );
    }

    #[test]
    fn completed_work_no_dispatch_is_receipt_bound_and_never_admits_an_effect() {
        let fixture = completed_fixture();
        let operation = fixture.operation.as_ref();
        let call = ToolCallId::new();
        let command_id = CommandId::new();
        let record = |command_id| {
            fixture
                .store
                .record_completed_work_tool_call_not_dispatched(
                    no_dispatch_input(
                        &fixture,
                        command_id,
                        call,
                        ToolCallNoDispatchOutcome::Denied,
                    ),
                    fixture.completion_command_id,
                    fixture.outcome_revision,
                    &operation,
                )
        };

        let first = record(command_id).unwrap();
        let replay = record(command_id).unwrap();
        assert_eq!(replay, first);
        let duplicate_call = record(CommandId::new()).unwrap();
        assert_eq!(duplicate_call.first_cursor, first.first_cursor);

        let changed_call = fixture
            .store
            .record_completed_work_tool_call_not_dispatched(
                no_dispatch_input(
                    &fixture,
                    command_id,
                    ToolCallId::new(),
                    ToolCallNoDispatchOutcome::Denied,
                ),
                fixture.completion_command_id,
                fixture.outcome_revision,
                &operation,
            );
        assert!(changed_call.is_err());

        let conflicting_outcome = fixture
            .store
            .record_completed_work_tool_call_not_dispatched(
                no_dispatch_input(
                    &fixture,
                    CommandId::new(),
                    call,
                    ToolCallNoDispatchOutcome::Error,
                ),
                fixture.completion_command_id,
                fixture.outcome_revision,
                &operation,
            );
        assert!(conflicting_outcome.is_err());

        let (activity_rows, effect_rows, certainty) = fixture
            .store
            .with_connection(|connection| {
                connection
                    .query_row(
                        "SELECT (SELECT COUNT(*) FROM tool_call_no_dispatch WHERE run_id=?1 AND attempt_id=?2 AND call_id=?3), (SELECT COUNT(*) FROM effects WHERE run_id=?1 AND attempt_id=?2 AND call_id=?3), (SELECT provider_dispatch_certainty FROM attempts WHERE run_id=?1 AND attempt_id=?2)",
                        rusqlite::params![
                            fixture.run.to_string(),
                            fixture.attempt.to_string(),
                            call.to_string()
                        ],
                        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, String>(2)?)),
                    )
                    .map_err(Into::into)
            })
            .unwrap();
        assert_eq!(activity_rows, 1);
        assert_eq!(effect_rows, 0);
        assert_eq!(certainty, "not_dispatched");

        let columns = fixture
            .store
            .with_connection(|connection| {
                let mut statement =
                    connection.prepare("PRAGMA table_info(tool_call_no_dispatch)")?;
                let columns = statement
                    .query_map([], |row| row.get::<_, String>(1))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(columns)
            })
            .unwrap();
        assert!(!columns.iter().any(|column| {
            matches!(
                column.as_str(),
                "arguments" | "result" | "reason" | "raw_payload"
            )
        }));
    }

    #[test]
    fn completed_work_no_dispatch_rejects_stale_or_unrelated_receipts() {
        let fixture = completed_fixture();
        let operation = fixture.operation.as_ref();
        let call = ToolCallId::new();
        let record = |command_id, fence| RecordToolCallNotDispatchedInput {
            fence,
            ..no_dispatch_input(
                &fixture,
                command_id,
                call,
                ToolCallNoDispatchOutcome::Denied,
            )
        };

        let stale = record(CommandId::new(), fixture.fence);
        assert!(
            fixture
                .store
                .record_completed_work_tool_call_not_dispatched(
                    stale,
                    fixture.completion_command_id,
                    fixture.outcome_revision - 1,
                    &operation,
                )
                .is_err()
        );

        let unrelated = record(CommandId::new(), fixture.fence);
        assert!(
            fixture
                .store
                .record_completed_work_tool_call_not_dispatched(
                    unrelated,
                    CommandId::new(),
                    fixture.outcome_revision,
                    &operation,
                )
                .is_err()
        );

        let wrong_fence = OwnerFence::new(
            fixture.seat,
            Generation::new(fixture.fence.generation.get() + 1).unwrap(),
        );
        let wrong_owner = record(CommandId::new(), wrong_fence);
        assert!(
            fixture
                .store
                .record_completed_work_tool_call_not_dispatched(
                    wrong_owner,
                    fixture.completion_command_id,
                    fixture.outcome_revision,
                    &operation,
                )
                .is_err()
        );

        let row_count: i64 = fixture
            .store
            .with_connection(|connection| {
                connection
                    .query_row(
                        "SELECT COUNT(*) FROM tool_call_no_dispatch WHERE run_id=?1 AND attempt_id=?2 AND call_id=?3",
                        rusqlite::params![
                            fixture.run.to_string(),
                            fixture.attempt.to_string(),
                            call.to_string()
                        ],
                        |row| row.get(0),
                    )
                    .map_err(Into::into)
            })
            .unwrap();
        assert_eq!(row_count, 0);
    }
}
