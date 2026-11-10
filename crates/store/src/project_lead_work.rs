use super::{
    AggregateId, CommitReceipt, CreateWorkInput, DomainEvent, ProjectId, RunId, Store, StoreError,
    append_event, project_lead, validate_run_owner, validate_scope_parents,
    validate_seat_membership,
};
use hull_core::{ArtifactRef, SeatId, WakeId};
use rusqlite::{Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

/// A lead-authored work assignment whose intent and initial queue item are committed together.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateProjectLeadWorkInput {
    pub work: CreateWorkInput,
    pub execution_input: ArtifactRef,
    pub run: RunId,
    pub owner: SeatId,
    pub wake: WakeId,
}

impl Store {
    /// Creates lead-delegated work and pins its authored input in one transaction.
    ///
    /// The active run owner and project lead designation are checked again in the write transaction,
    /// so a transfer or revocation between tool admission and this mutation cannot authorize stale work.
    ///
    /// # Errors
    /// Returns an error if the run is not the designated project's active lead, the scope or target
    /// seat is invalid, or persistence fails.
    pub fn create_project_lead_work(
        &self,
        input: &CreateProjectLeadWorkInput,
    ) -> Result<CommitReceipt, StoreError> {
        let work = &input.work;
        let artifact = &input.execution_input;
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
            validate_project_lead_run(&transaction, work.scope.project(), input.run, input.owner)?;
            validate_scope_parents(&transaction, &work.scope)?;
            validate_seat_membership(&transaction, work.scope.project(), work.owner)?;
            insert_lead_work_rows(&transaction, work, artifact, input.wake)?;
            let input_cursor = append_lead_work_events(
                &transaction,
                work,
                artifact,
                hull_core::Actor::Seat(input.owner),
            )?;
            let receipt = CommitReceipt {
                last_cursor: Some(input_cursor),
            };
            transaction.commit()?;
            Ok(receipt)
        })
    }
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
) -> Result<hull_core::EventCursor, StoreError> {
    append_event(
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
    Ok(input_cursor)
}

fn validate_project_lead_run(
    transaction: &Transaction<'_>,
    project: ProjectId,
    run: RunId,
    owner: SeatId,
) -> Result<(), StoreError> {
    validate_run_owner(transaction, run, project, owner)?;
    if !project_lead::lead_matches(transaction, project, owner)? {
        return Err(StoreError::ProjectLeadUnavailable);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{CommandId, ContentHash, ProjectRelativePath, Scope, SeatId, TaskId};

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
            .create_project(
                CommandId::new(),
                project,
                "Lead work",
                std::path::Path::new("/project"),
            )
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

        let run = start_lead_run(&store, project, lead, lead_task);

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
            owner: lead,
            wake: hull_core::WakeId::new(),
        };
        store.create_project_lead_work(&input).unwrap();
        let wakes = store.pending_wakes(project).unwrap();
        assert_eq!(wakes.len(), 1);
        assert_eq!(wakes[0].id, input.wake);
        assert_eq!(wakes[0].task, task);
        assert_eq!(wakes[0].target, worker);
        let snapshot = store.work_snapshot(project, task, 8).unwrap();
        assert_eq!(snapshot.obligations[0].id, first_obligation);
        assert_eq!(snapshot.obligations[0].owner, worker);
        assert_eq!(snapshot.execution_input.as_ref().unwrap().revision, 1);
        store
            .revoke_project_lead(CommandId::new(), project, lead)
            .unwrap();
        let mut stale_input = input.clone();
        stale_input.work.task = TaskId::new();
        stale_input.work.first_obligation = hull_core::QueueItemId::new();
        stale_input.work.command_id = CommandId::new();
        assert!(matches!(
            store.create_project_lead_work(&stale_input),
            Err(StoreError::ProjectLeadUnavailable)
        ));

        drop(store);
        let reopened = Store::open(&database).unwrap();
        let reopened_snapshot = reopened.work_snapshot(project, task, 8).unwrap();
        assert_eq!(reopened_snapshot.title, snapshot.title);
        assert_eq!(reopened_snapshot.execution_input, snapshot.execution_input);
        assert_eq!(reopened_snapshot.obligations, snapshot.obligations);
        assert!(reopened_snapshot.cursor > snapshot.cursor);
        assert_eq!(reopened.pending_wakes(project).unwrap(), wakes);
    }

    fn start_lead_run(store: &Store, project: ProjectId, lead: SeatId, task: TaskId) -> RunId {
        let run = RunId::new();
        store
            .begin_run(&crate::NewRun {
                id: run,
                target: hull_core::RunTarget::Project { project, task },
                seat: lead,
                route_id: "route".to_owned(),
                model: "model".to_owned(),
            })
            .unwrap();
        run
    }
}
