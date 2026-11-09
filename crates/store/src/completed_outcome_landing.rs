use super::{
    Actor, AttemptId, ProjectId, QueueItemId, RunId, SeatId, Store, StoreError, TaskId, parse_id,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

mod no_dispatch;

/// Request context for validating a follow-up after Runtime observes whole-work completion.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CompletedOutcomeLandingInput {
    pub run: RunId,
    pub attempt: AttemptId,
    pub owner: SeatId,
    pub outcome_revision: u64,
}

type RunRow = (String, String, String, Option<String>, Option<String>);

impl Store {
    /// Validates a landing dispatch against the current completed outcome.
    ///
    /// The completion must match the current work outcome and completed work item.
    ///
    /// # Errors
    ///
    /// Returns an error when completion is stale or mismatched, or database access fails.
    pub fn validate_completed_outcome_landing(
        &self,
        input: &CompletedOutcomeLandingInput,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let context = super::load_run_context(&transaction, input.run)?;
            validate_landing_binding(&transaction, input, context.scope.project())?;
            transaction.commit()?;
            Ok(())
        })
    }
}

fn validate_landing_binding(
    transaction: &Transaction<'_>,
    input: &CompletedOutcomeLandingInput,
    project: ProjectId,
) -> Result<(TaskId, QueueItemId), StoreError> {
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
    let attempt_row: Option<(String, String)> = transaction
        .query_row(
            "SELECT state,owner_seat FROM attempts WHERE run_id=?1 AND attempt_id=?2",
            params![input.run.to_string(), input.attempt.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((attempt_state, owner_text)) = attempt_row else {
        return Err(StoreError::AttemptNotFound);
    };
    if attempt_state != "running" || parse_id::<SeatId>(&owner_text)? != input.owner {
        return Err(StoreError::WrongOwner);
    }

    let source_valid: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM queue_items WHERE id=?1 AND task_id=?2 AND owner=?3 AND state='completed' AND successor IS NULL)",
        params![item.to_string(), task.to_string(), input.owner.to_string()],
        |row| row.get(0),
    )?;
    if !source_valid {
        return Err(StoreError::WrongOwner);
    }

    let revision = i64::try_from(input.outcome_revision)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let outcome: Option<(i64, String, String)> = transaction
        .query_row(
            "SELECT o.revision,o.source_item_id,o.actor_json FROM work_outcomes o WHERE o.task_id=?1",
            [task.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((stored_revision, outcome_item, actor_json)) = outcome else {
        return Err(StoreError::WrongOwner);
    };
    if stored_revision != revision
        || outcome_item != item.to_string()
        || serde_json::from_str::<Actor>(&actor_json)? != Actor::Seat(input.owner)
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

    Ok((task, item))
}

#[cfg(test)]
mod tests {
    use super::{CompletedOutcomeLandingInput, Store};
    use crate::{CreateWorkInput, RecordToolCallNotDispatchedInput};
    use hull_core::{
        AttemptId, AttemptRouteSnapshot, CommandId, ContentHash, ProjectId, ProjectRelativePath,
        QueueItemId, RunContext, RunId, Scope, SeatId, SourceRevision, TaskId,
        ToolActivityCategory, ToolCallId, ToolCallNoDispatchOutcome,
    };
    use tempfile::TempDir;

    struct Fixture {
        _directory: TempDir,
        store: Store,
        task: TaskId,
        run: RunId,
        attempt: AttemptId,
        sibling_run: RunId,
        sibling_attempt: AttemptId,
        owner: SeatId,
        outcome_revision: u64,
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
        let run = RunId::new();
        store
            .begin_run(RunContext::new(
                run,
                task,
                scope,
                seat,
                vec![source_revision.clone()],
            ))
            .unwrap();
        let sibling_run = RunId::new();
        store
            .begin_run(RunContext::new(
                sibling_run,
                task,
                scope,
                seat,
                vec![source_revision.clone()],
            ))
            .unwrap();
        let attempt = AttemptId::new();
        store
            .start_attempt(
                run,
                attempt,
                AttemptRouteSnapshot {
                    provider: "fixture".into(),
                    route: "fixture-route".into(),
                    model: "fixture-model".into(),
                    source_revision: source_revision.clone(),
                    credential_ref: None,
                },
                None,
            )
            .unwrap();
        let sibling_attempt = AttemptId::new();
        store
            .start_attempt(
                sibling_run,
                sibling_attempt,
                AttemptRouteSnapshot {
                    provider: "fixture".into(),
                    route: "fixture-route".into(),
                    model: "fixture-model".into(),
                    source_revision,
                    credential_ref: None,
                },
                None,
            )
            .unwrap();
        store
            .declare_work_completed(
                CommandId::new(),
                task,
                item,
                run,
                attempt,
                1,
                seat,
                "Done".into(),
                Vec::new(),
            )
            .unwrap();
        Fixture {
            _directory: directory,
            store,
            task,
            run,
            attempt,
            sibling_run,
            sibling_attempt,
            owner: seat,
            outcome_revision: 2,
        }
    }

    fn input(fixture: &Fixture) -> CompletedOutcomeLandingInput {
        CompletedOutcomeLandingInput {
            run: fixture.run,
            attempt: fixture.attempt,
            owner: fixture.owner,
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
            owner: fixture.owner,
        }
    }

    #[test]
    fn completed_outcome_validation_rejects_stale_revision_and_wrong_owner() {
        let fixture = completed_fixture();
        let rejects = |input: &CompletedOutcomeLandingInput| {
            fixture
                .store
                .validate_completed_outcome_landing(input)
                .is_err()
        };
        let mut stale = input(&fixture);
        stale.outcome_revision -= 1;
        assert!(rejects(&stale));

        let mut wrong_owner = input(&fixture);
        wrong_owner.owner = SeatId::new();
        assert!(rejects(&wrong_owner));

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
        assert!(rejects(&input(&fixture)));
    }

    #[test]
    fn latest_outcome_can_be_landed_by_a_sibling_run_attempt() {
        let fixture = completed_fixture();
        let sibling = CompletedOutcomeLandingInput {
            run: fixture.sibling_run,
            attempt: fixture.sibling_attempt,
            owner: fixture.owner,
            outcome_revision: fixture.outcome_revision,
        };

        assert!(
            fixture
                .store
                .validate_completed_outcome_landing(&sibling)
                .is_ok()
        );
    }

    #[test]
    fn completed_outcome_landing_requires_the_current_attempt() {
        let fixture = completed_fixture();
        let mut input = input(&fixture);
        input.attempt = AttemptId::new();

        assert!(
            fixture
                .store
                .validate_completed_outcome_landing(&input)
                .is_err()
        );
    }

    #[test]
    fn completed_work_no_dispatch_never_admits_an_effect() {
        let fixture = completed_fixture();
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
                    fixture.outcome_revision,
                )
        };

        record(command_id).unwrap();
        record(command_id).unwrap();
        record(CommandId::new()).unwrap();

        let conflicting_outcome = fixture
            .store
            .record_completed_work_tool_call_not_dispatched(
                no_dispatch_input(
                    &fixture,
                    CommandId::new(),
                    call,
                    ToolCallNoDispatchOutcome::Error,
                ),
                fixture.outcome_revision,
            );
        assert!(conflicting_outcome.is_err());

        let (activity_rows, effect_rows) = fixture
            .store
            .with_connection(|connection| {
                connection
                    .query_row(
                        "SELECT (SELECT COUNT(*) FROM tool_call_no_dispatch WHERE run_id=?1 AND attempt_id=?2 AND call_id=?3), (SELECT COUNT(*) FROM effects WHERE run_id=?1 AND attempt_id=?2 AND call_id=?3)",
                        rusqlite::params![
                            fixture.run.to_string(),
                            fixture.attempt.to_string(),
                            call.to_string()
                        ],
                        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
                    )
                    .map_err(Into::into)
            })
            .unwrap();
        assert_eq!(activity_rows, 1);
        assert_eq!(effect_rows, 0);
    }

    #[test]
    fn completed_work_no_dispatch_rejects_stale_or_wrong_owner() {
        let fixture = completed_fixture();
        let call = ToolCallId::new();
        let record = |command_id, owner| RecordToolCallNotDispatchedInput {
            owner,
            ..no_dispatch_input(
                &fixture,
                command_id,
                call,
                ToolCallNoDispatchOutcome::Denied,
            )
        };

        let stale = record(CommandId::new(), fixture.owner);
        assert!(
            fixture
                .store
                .record_completed_work_tool_call_not_dispatched(
                    stale,
                    fixture.outcome_revision - 1,
                )
                .is_err()
        );

        let wrong_owner = record(CommandId::new(), SeatId::new());
        assert!(
            fixture
                .store
                .record_completed_work_tool_call_not_dispatched(
                    wrong_owner,
                    fixture.outcome_revision,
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
