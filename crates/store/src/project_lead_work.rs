use super::{
    AggregateId, CommitReceipt, CreateWorkInput, DomainEvent, OwnerFence, ProjectId, RunId, Store,
    StoreError, append_event, load_run_context, payload_hash, project_lead, replay_receipt,
    save_receipt, validate_run_owner_fence, validate_scope_parents, validate_seat_membership,
};
use hull_core::{ArtifactRef, WakeId};
use rusqlite::{Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

/// A lead-authored work assignment whose intent and initial queue item are committed together.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateProjectLeadWorkInput {
    pub work: CreateWorkInput,
    pub execution_input: ArtifactRef,
    pub run: RunId,
    pub fence: OwnerFence,
    pub wake: WakeId,
}

impl Store {
    /// Resolves an exact lead-work receipt before Runtime writes its immutable input artifact.
    ///
    /// The mutation method repeats this receipt check inside its write transaction.
    ///
    /// # Errors
    /// Returns a payload conflict or persistence error when the command ID was used differently.
    pub fn project_lead_work_receipt(
        &self,
        input: &CreateProjectLeadWorkInput,
    ) -> Result<Option<CommitReceipt>, StoreError> {
        let hash = project_lead_work_payload_hash(input)?;
        self.with_connection(|connection| replay_receipt(connection, input.work.command_id, &hash))
    }

    /// Creates lead-delegated work and pins its authored input in one receipt-backed transaction.
    ///
    /// The active run fence and project lead designation are checked again in the write transaction,
    /// so a transfer or revocation between tool admission and this mutation cannot authorize stale work.
    ///
    /// # Errors
    /// Returns an error if the run is not the designated project's active lead, the scope or target
    /// seat is invalid, a replay conflicts, or persistence fails.
    pub fn create_project_lead_work(
        &self,
        input: &CreateProjectLeadWorkInput,
    ) -> Result<CommitReceipt, StoreError> {
        let work = &input.work;
        let artifact = &input.execution_input;
        let hash = project_lead_work_payload_hash(input)?;
        if work.scope.project().to_string()
            != artifact.path.as_str().split('/').next().unwrap_or("")
            || artifact
                .media_type
                .as_deref()
                .is_some_and(|media_type| media_type != "application/json")
        {
            return Err(StoreError::InvalidWorkExecutionInput);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, work.command_id, &hash)? {
                return Ok(receipt);
            }
            validate_project_lead_run(&transaction, work.scope.project(), input.run, input.fence)?;
            validate_scope_parents(&transaction, &work.scope)?;
            validate_seat_membership(&transaction, work.scope.project(), work.owner)?;
            insert_lead_work_rows(&transaction, work, artifact, input.wake)?;
            let (first, input_cursor) = append_lead_work_events(
                &transaction,
                work,
                artifact,
                hull_core::Actor::Seat(input.fence.seat),
            )?;
            let receipt = CommitReceipt {
                command_id: work.command_id,
                first_cursor: Some(first),
                last_cursor: Some(input_cursor),
                task: Some(work.task),
                queue_item: Some(work.first_obligation),
            };
            save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }
}

fn project_lead_work_payload_hash(
    input: &CreateProjectLeadWorkInput,
) -> Result<hull_core::ContentHash, StoreError> {
    let work = &input.work;
    payload_hash(
        "create_project_lead_work.v1",
        &(
            work.task,
            &work.scope,
            &work.title,
            &work.outcome,
            &work.done_condition,
            work.first_obligation,
            work.owner,
            &work.source_revision,
            &input.execution_input,
            input.run,
            input.fence,
            input.wake,
        ),
    )
}

fn insert_lead_work_rows(
    transaction: &Transaction<'_>,
    work: &CreateWorkInput,
    artifact: &ArtifactRef,
    wake: WakeId,
) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT INTO tasks(id,project_id,title) VALUES(?1,?2,?3)",
        params![
            work.task.to_string(),
            work.scope.project().to_string(),
            work.title
        ],
    )?;
    transaction.execute(
        "INSERT INTO queue_items(id,task_id,owner,state) VALUES(?1,?2,?3,'pending')",
        params![
            work.first_obligation.to_string(),
            work.task.to_string(),
            work.owner.to_string()
        ],
    )?;
    transaction.execute(
        "INSERT INTO work_intents(task_id,project_id,mission_id,slice_id,outcome,done_condition,source_revision_json,revision) VALUES(?1,?2,?3,?4,?5,?6,?7,1)",
        params![
            work.task.to_string(),
            work.scope.project().to_string(),
            work.scope.mission().map(|id| id.to_string()),
            work.scope.slice().map(|id| id.to_string()),
            work.outcome,
            work.done_condition,
            serde_json::to_string(&work.source_revision)?
        ],
    )?;
    transaction.execute(
        "INSERT INTO work_execution_inputs(task_id,project_id,revision,artifact_json) VALUES(?1,?2,1,?3)",
        params![
            work.task.to_string(),
            work.scope.project().to_string(),
            serde_json::to_string(artifact)?
        ],
    )?;
    transaction.execute(
        "INSERT INTO wake_intents(id,project_id,task_id,target_seat,state) VALUES(?1,?2,?3,?4,'pending')",
        params![
            wake.to_string(),
            work.scope.project().to_string(),
            work.task.to_string(),
            work.owner.to_string()
        ],
    )?;
    Ok(())
}

fn append_lead_work_events(
    transaction: &Transaction<'_>,
    work: &CreateWorkInput,
    artifact: &ArtifactRef,
    actor: hull_core::Actor,
) -> Result<(hull_core::EventCursor, hull_core::EventCursor), StoreError> {
    let first = append_event(
        transaction,
        &work.scope,
        AggregateId::Task(work.task),
        1,
        work.command_id,
        actor,
        DomainEvent::TaskCreated {
            task: work.task,
            title: work.title.clone(),
        },
    )?;
    append_event(
        transaction,
        &work.scope,
        AggregateId::QueueItem(work.first_obligation),
        1,
        work.command_id,
        actor,
        DomainEvent::QueueItemCreated {
            task: work.task,
            item: work.first_obligation,
            owner: work.owner,
            predecessor: None,
        },
    )?;
    append_event(
        transaction,
        &work.scope,
        AggregateId::Task(work.task),
        2,
        work.command_id,
        actor,
        DomainEvent::WorkIntentRecorded {
            task: work.task,
            outcome: work.outcome.clone(),
            done_condition: work.done_condition.clone(),
            source_revision: work.source_revision.clone(),
        },
    )?;
    let input_cursor = append_event(
        transaction,
        &work.scope,
        AggregateId::Task(work.task),
        3,
        work.command_id,
        actor,
        DomainEvent::WorkExecutionInputPinned {
            task: work.task,
            revision: 1,
            artifact: artifact.clone(),
        },
    )?;
    Ok((first, input_cursor))
}

fn validate_project_lead_run(
    transaction: &Transaction<'_>,
    project: ProjectId,
    run: RunId,
    fence: OwnerFence,
) -> Result<(), StoreError> {
    validate_run_owner_fence(transaction, run, fence)?;
    let context = load_run_context(transaction, run)?;
    if context.scope.project() != project
        || !project_lead::lead_matches(transaction, project, fence.seat)?
    {
        return Err(StoreError::ProjectLeadUnavailable);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ProjectOperationPermit, ProjectOperationRef};
    use hull_core::{
        CommandId, ContentHash, ProjectRelativePath, RunContext, Scope, SeatId, SourceRevision,
        TaskId, Timestamp,
    };

    #[test]
    fn lead_delegation_pins_authored_input_and_rechecks_revocation_at_mutation() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("lead-work.sqlite3");
        let store = Store::open(&database).unwrap();
        let project = ProjectId::new();
        let lead = SeatId::new();
        let worker = SeatId::new();
        let lead_task = TaskId::new();
        store
            .create_project(CommandId::new(), project, "Lead work")
            .unwrap();
        store
            .ensure_project_lead(CommandId::new(), project, lead)
            .unwrap();
        store
            .create_seat(CommandId::new(), project, worker, "Worker", "worker")
            .unwrap();
        store
            .create_task(
                CommandId::new(),
                project,
                lead_task,
                "Lead task",
                hull_core::QueueItemId::new(),
                lead,
            )
            .unwrap();

        let (run, fence, operation, operation_ref) =
            start_lead_run(&store, project, lead, lead_task);

        let task = TaskId::new();
        let first_obligation = hull_core::QueueItemId::new();
        let command_id = CommandId::new();
        let artifact = ArtifactRef {
            path: ProjectRelativePath::new(format!(
                "{project}/work-execution-inputs/{task}/input.json"
            ))
            .unwrap(),
            content_hash: ContentHash::sha256(b"authored instruction"),
            media_type: Some("application/json".into()),
        };
        let input = CreateProjectLeadWorkInput {
            work: CreateWorkInput {
                command_id,
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Review the change".into(),
                outcome: "A reviewed result".into(),
                done_condition: "Findings are recorded".into(),
                first_obligation,
                owner: worker,
                source_revision: None,
            },
            execution_input: artifact,
            run,
            fence,
            wake: hull_core::WakeId::new(),
        };
        let receipt = store.create_project_lead_work(&input).unwrap();
        assert_eq!(receipt.task, Some(task));
        assert_eq!(receipt.queue_item, Some(first_obligation));
        let wakes = store.pending_wakes(project).unwrap();
        assert_eq!(wakes.len(), 1);
        assert_eq!(wakes[0].id, input.wake);
        assert_eq!(wakes[0].task, task);
        assert_eq!(wakes[0].target, worker);
        let snapshot = store.work_snapshot(project, task, 8).unwrap();
        assert_eq!(snapshot.obligations[0].owner, worker);
        assert_eq!(snapshot.execution_input.as_ref().unwrap().revision, 1);
        let mut conflicting_replay = input.clone();
        conflicting_replay.work.title = "Different assignment".into();
        assert!(matches!(
            store.create_project_lead_work(&conflicting_replay),
            Err(StoreError::CommandPayloadConflict)
        ));

        store
            .revoke_project_lead(CommandId::new(), project, lead)
            .unwrap();
        assert_eq!(store.create_project_lead_work(&input).unwrap(), receipt);
        let mut stale_input = input.clone();
        stale_input.work.task = TaskId::new();
        stale_input.work.first_obligation = hull_core::QueueItemId::new();
        stale_input.work.command_id = CommandId::new();
        assert!(matches!(
            store.create_project_lead_work(&stale_input),
            Err(StoreError::ProjectLeadUnavailable)
        ));

        drop(operation_ref);
        drop(operation);
        drop(store);
        let reopened = Store::open(&database).unwrap();
        let reopened_snapshot = reopened.work_snapshot(project, task, 8).unwrap();
        assert_eq!(reopened_snapshot.title, snapshot.title);
        assert_eq!(reopened_snapshot.execution_input, snapshot.execution_input);
        assert_eq!(reopened_snapshot.obligations, snapshot.obligations);
        assert!(reopened_snapshot.cursor > snapshot.cursor);
        assert_eq!(reopened.pending_wakes(project).unwrap(), wakes);
        assert_eq!(reopened.create_project_lead_work(&input).unwrap(), receipt);
    }

    fn start_lead_run(
        store: &Store,
        project: ProjectId,
        lead: SeatId,
        task: TaskId,
    ) -> (
        RunId,
        OwnerFence,
        ProjectOperationPermit,
        ProjectOperationRef,
    ) {
        let operation = store.begin_project_operation(project).unwrap();
        let operation_ref = operation.as_ref();
        let fence = store
            .acquire_owner(
                lead,
                "lead-delegation-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
                &operation_ref,
            )
            .unwrap()
            .fence;
        let run = RunId::new();
        let source_revision = SourceRevision::new(
            ProjectRelativePath::new("lead-task.md").unwrap(),
            ContentHash::sha256(b"lead task"),
        );
        store
            .begin_run(
                CommandId::new(),
                RunContext::new(
                    run,
                    task,
                    Scope::new(project, None, None).unwrap(),
                    fence,
                    vec![source_revision],
                ),
                &operation_ref,
            )
            .unwrap();
        (run, fence, operation, operation_ref)
    }
}
