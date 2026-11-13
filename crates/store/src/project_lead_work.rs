use super::{
    CommitReceipt, CreateWorkInput, DomainEvent, Store, StoreError, append_event,
    validate_run_owner, validate_scope_parents, validate_seat_membership,
};
use hull_core::{ArtifactRef, CreateProjectLeadWorkInput, WakeId};
use rusqlite::{Transaction, TransactionBehavior, params};

impl Store {
    /// Creates delegated work and pins its authored input in one transaction.
    ///
    /// The live run owner and project membership are checked in the write transaction.
    ///
    /// # Errors
    /// Returns an error if run ownership, scope or target membership is invalid, or persistence fails.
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
            validate_run_owner(&transaction, input.run, work.scope.project(), input.owner)?;
            validate_seat_membership(&transaction, work.scope.project(), input.owner)?;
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
        "INSERT INTO tasks(id,project_id,title,owner,mission_id,slice_id,outcome,done_condition,source_revision_json,execution_input_revision,execution_input_json)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,1,?10)",
        params![
            work.task.to_string(), work.scope.project().to_string(), work.title,
            work.owner.to_string(),
            work.scope.mission().map(|id| id.to_string()),
            work.scope.slice().map(|id| id.to_string()), work.outcome, work.done_condition,
            serde_json::to_string(&work.source_revision)?, serde_json::to_string(artifact)?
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
        actor,
        DomainEvent::TaskCreated {
            task: work.task,
            title: work.title.clone(),
        },
    )?;
    let input_cursor = append_event(
        transaction,
        &work.scope,
        actor,
        DomainEvent::WorkExecutionInputPinned {
            task: work.task,
            revision: 1,
            artifact: artifact.clone(),
        },
    )?;
    Ok(input_cursor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{
        CommandId, ContentHash, ProjectId, ProjectRelativePath, RunId, Scope, SeatId, TaskId,
    };

    #[test]
    fn member_delegation_pins_input_and_rejects_wrong_run_owner() {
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
            .create_task(CommandId::new(), project, lead_task, "Worker task", worker)
            .unwrap();
        assert_eq!(
            store.task_execution_input(project, lead_task).unwrap(),
            None
        );

        let run = start_lead_run(&store, project, worker, lead_task);

        let task = TaskId::new();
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
                owner: worker,
                source_revision: None,
            },
            execution_input: artifact,
            run,
            owner: worker,
            wake: hull_core::WakeId::new(),
        };
        store.create_project_lead_work(&input).unwrap();
        let wakes = store.pending_wakes(project).unwrap();
        assert_eq!(wakes.len(), 1);
        assert_eq!(wakes[0].id, input.wake);
        assert_eq!(wakes[0].task, task);
        assert_eq!(wakes[0].target, worker);
        let snapshot = store.work_snapshot(project, task, 8).unwrap();
        assert_eq!(snapshot.owner, worker);
        assert_eq!(snapshot.state, crate::TaskState::Pending);
        assert_eq!(snapshot.execution_input.as_ref().unwrap().revision, 1);
        let mut wrong_owner = input.clone();
        wrong_owner.owner = lead;
        wrong_owner.work.task = TaskId::new();
        wrong_owner.work.command_id = CommandId::new();
        assert!(matches!(
            store.create_project_lead_work(&wrong_owner),
            Err(StoreError::WrongOwner)
        ));

        drop(store);
        let reopened = Store::open(&database).unwrap();
        let reopened_snapshot = reopened.work_snapshot(project, task, 8).unwrap();
        assert_eq!(reopened_snapshot.title, snapshot.title);
        assert_eq!(reopened_snapshot.execution_input, snapshot.execution_input);
        assert_eq!(reopened_snapshot.owner, snapshot.owner);
        assert_eq!(reopened_snapshot.state, snapshot.state);
        assert_eq!(reopened_snapshot.cursor, snapshot.cursor);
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
