use super::{
    Actor, AggregateId, CommandId, CommitReceipt, CreateMissionInput, CreateSliceInput,
    CreateWorkInput, DomainEvent, ProjectId, QueueItemId, Scope, SeatId, Store, StoreError, TaskId,
    append_event, payload_hash, replay_receipt, save_receipt, validate_project_exists,
    validate_scope_parents, validate_seat_membership,
};
use rusqlite::{TransactionBehavior, params};

impl Store {
    /// Creates a mission in a project and records its event and receipt atomically.
    ///
    /// # Errors
    ///
    /// Returns an error if the replay payload conflicts, the project is missing, or persistence
    /// fails.
    pub fn create_mission(&self, input: CreateMissionInput) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash(
            "create_mission",
            &(input.project, input.mission, &input.name),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_project_exists(&transaction, input.project)?;
            transaction.execute(
                "INSERT INTO missions(id,project_id,name) VALUES(?1,?2,?3)",
                params![
                    input.mission.to_string(),
                    input.project.to_string(),
                    input.name
                ],
            )?;
            let scope = Scope::new(input.project, None, None)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Mission(input.mission),
                1,
                input.command_id,
                Actor::User,
                DomainEvent::MissionCreated {
                    mission: input.mission,
                    name: input.name,
                },
            )?;
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: None,
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Creates a slice under an existing project mission.
    ///
    /// # Errors
    ///
    /// Returns an error if the replay payload conflicts, the parent mission is invalid, or
    /// persistence fails.
    pub fn create_slice(&self, input: CreateSliceInput) -> Result<CommitReceipt, StoreError> {
        let payload_hash =
            payload_hash("create_slice", &(&input.parent, input.slice, &input.name))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &payload_hash)? {
                return Ok(receipt);
            }
            if input.parent.mission().is_none() || input.parent.slice().is_some() {
                return Err(StoreError::MissionNotFound);
            }
            validate_scope_parents(&transaction, &input.parent)?;
            let mission = input.parent.mission().ok_or(StoreError::MissionNotFound)?;
            transaction.execute(
                "INSERT INTO slices(id,project_id,mission_id,name) VALUES(?1,?2,?3,?4)",
                params![
                    input.slice.to_string(),
                    input.parent.project().to_string(),
                    mission.to_string(),
                    input.name
                ],
            )?;
            let cursor = append_event(
                &transaction,
                &input.parent,
                AggregateId::Slice(input.slice),
                1,
                input.command_id,
                Actor::User,
                DomainEvent::SliceCreated {
                    mission,
                    slice: input.slice,
                    name: input.name,
                },
            )?;
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: None,
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Creates a task with immutable W2a intent and its first queue obligation atomically.
    ///
    /// # Errors
    ///
    /// Returns an error if the replay payload conflicts, scope ancestry or seat membership is
    /// invalid, or any database or serialization operation fails.
    pub fn create_work(&self, input: CreateWorkInput) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash(
            "create_work",
            &(
                input.task,
                &input.scope,
                &input.title,
                &input.outcome,
                &input.done_condition,
                input.first_obligation,
                input.owner,
                &input.source_revision,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_scope_parents(&transaction, &input.scope)?;
            validate_seat_membership(&transaction, input.scope.project(), input.owner)?;
            transaction.execute(
                "INSERT INTO tasks(id,project_id,title) VALUES(?1,?2,?3)",
                params![input.task.to_string(), input.scope.project().to_string(), input.title],
            )?;
            transaction.execute(
                "INSERT INTO queue_items(id,task_id,owner,state) VALUES(?1,?2,?3,'pending')",
                params![
                    input.first_obligation.to_string(),
                    input.task.to_string(),
                    input.owner.to_string()
                ],
            )?;
            transaction.execute(
                "INSERT INTO work_intents(task_id,project_id,mission_id,slice_id,outcome,done_condition,source_revision_json,revision) VALUES(?1,?2,?3,?4,?5,?6,?7,1)",
                params![
                    input.task.to_string(),
                    input.scope.project().to_string(),
                    input.scope.mission().map(|id| id.to_string()),
                    input.scope.slice().map(|id| id.to_string()),
                    input.outcome,
                    input.done_condition,
                    serde_json::to_string(&input.source_revision)?
                ],
            )?;
            let first = append_event(
                &transaction,
                &input.scope,
                AggregateId::Task(input.task),
                1,
                input.command_id,
                Actor::User,
                DomainEvent::TaskCreated {
                    task: input.task,
                    title: input.title,
                },
            )?;
            append_event(
                &transaction,
                &input.scope,
                AggregateId::QueueItem(input.first_obligation),
                1,
                input.command_id,
                Actor::User,
                DomainEvent::QueueItemCreated {
                    task: input.task,
                    item: input.first_obligation,
                    owner: input.owner,
                    predecessor: None,
                },
            )?;
            let last = append_event(
                &transaction,
                &input.scope,
                AggregateId::Task(input.task),
                2,
                input.command_id,
                Actor::User,
                DomainEvent::WorkIntentRecorded {
                    task: input.task,
                    outcome: input.outcome,
                    done_condition: input.done_condition,
                    source_revision: input.source_revision,
                },
            )?;
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(first),
                last_cursor: Some(last),
                task: Some(input.task),
                queue_item: Some(input.first_obligation),
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Creates a project-scoped task and its initial queue obligation atomically.
    ///
    /// # Errors
    ///
    /// Returns an error if the command conflicts with an earlier receipt, the project is missing,
    /// or any database or serialization operation fails.
    pub fn create_task(
        &self,
        command_id: CommandId,
        project: ProjectId,
        task: TaskId,
        title: &str,
        queue_item: QueueItemId,
        owner: SeatId,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("create_task", &(project, task, title, queue_item, owner))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
                [project.to_string()],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(StoreError::ProjectNotFound);
            }
            transaction.execute(
                "INSERT INTO tasks(id, project_id, title) VALUES (?1, ?2, ?3)",
                params![task.to_string(), project.to_string(), title],
            )?;
            transaction.execute(
                "INSERT INTO queue_items(id, task_id, owner, state) VALUES (?1, ?2, ?3, 'pending')",
                params![queue_item.to_string(), task.to_string(), owner.to_string()],
            )?;
            let scope = Scope::new(project, None, None)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let start = append_event(
                &transaction,
                &scope,
                AggregateId::Task(task),
                1,
                command_id,
                Actor::User,
                DomainEvent::TaskCreated {
                    task,
                    title: title.to_owned(),
                },
            )?;
            let last = append_event(
                &transaction,
                &scope,
                AggregateId::QueueItem(queue_item),
                1,
                command_id,
                Actor::User,
                DomainEvent::QueueItemCreated {
                    task,
                    item: queue_item,
                    owner,
                    predecessor: None,
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(start),
                last_cursor: Some(last),
                task: Some(task),
                queue_item: Some(queue_item),
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }
}
